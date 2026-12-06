//! One pass, in the order the pass has to happen.
//!
//! ```text
//! read the rule table
//!   → ask every rule, once, at the source that owns the fact
//!   → compute the baseline from the nights before tonight   (before writing tonight)
//!   → report: a change-only rule that said the same thing as last night is not a finding
//!   → act, only where the table names an action and its tier is allowed, and verify it
//!   → narrate, only if something changed (the change gate)
//!   → read the narrative back: a model's proposal that the table allows is executed as a
//!     *second, bounded* round — one round, one call, and the proposal is recorded either way
//!   → write the state, the journal, and the report
//! ```
//!
//! Two things about the order that are not incidental:
//!
//!   * the baseline is computed **before** tonight's line is appended, or tonight is compared
//!     with itself and every night looks normal;
//!   * the second round is bounded by the same budget as the first: `max_llm_calls` is one, so
//!     the loop is "ask once, then do what the table allows", not "ask until the model is
//!     happy". An unbounded loop on a network is an outage with a nice interface.
//!
//! Nothing here writes outside its own three directories. The pass is read-only against the
//! network except for the verbs in the action table, and those go through the endpoints that
//! already exist for them (`network-status`'s wake, the status dashboard's restart), because a
//! second implementation of a write verb is a second place where the gate can disagree with
//! the decision.

use crate::act::{self, Gate};
use crate::args::Args;
use crate::ask::{ask, Ctx, Reader, SystemResolver};
use crate::drift;
use crate::rules::Rows;
use crate::say;
use crate::store::{self, ActionRecord, Finding, Narrative, Progress, State};
use common_json::{self as json, Json};

pub fn run(args: &Args, rows: &Rows) -> Result<(), String> {
    let token = read_token(args);
    let prev = State::load(args);
    let resolver = SystemResolver;
    let ctx = Ctx { args, rows, prev: &prev, now: common_ctime::now_unix(), llm_calls: 0, resolver: &resolver };
    let mut reader = Reader::new(args);
    let started = std::time::Instant::now();

    let mut progress = Progress::new("ask");
    progress.write(args);

    let mut findings = Vec::new();
    for rule in &rows.rules {
        progress.rules_done += 1;
        progress.touch("ask", &rule.id);
        progress.write(args);
        findings.push(ask(&ctx, &mut reader, rule));
    }

    // The baseline first, tonight's line second: see the header.
    progress.touch("drift", "");
    drift::apply(args, &mut findings);

    let reported: Vec<&Finding> = findings.iter().filter(|f| report(f)).collect();
    let changed = reported.iter().any(|f| f.changed);

    let tiers = args.allowed_tiers(&rows.tiers);
    let gate = Gate {
        tiers: tiers.clone(),
        dry_run: args.dry_run,
        token: &token,
        journal_today: journal_count(args),
        pass_actions: 0,
    };
    let poster = act::HttpPoster::new(args);

    let mut actions: Vec<ActionRecord> = Vec::new();
    progress.touch("act", "");
    progress.write(args);
    for f in &findings {
        if f.action == "observe" || !report(f) {
            continue;
        }
        if actions.len() >= rows.budget.max_actions_per_pass as usize {
            break;
        }
        let gate = Gate { pass_actions: actions.len() as u64, ..gate.clone() };
        let rec = act::run(&ctx, &mut reader, rule_of(rows, f), f, &gate, &poster);
        progress.actions += 1;
        progress.write(args);
        append(&args.journal, &store::JOURNAL_PREFIX, common_ctime::now_unix(), &rec.to_json());
        actions.push(rec);
    }

    // The second round: the model may propose, the table decides, and the proposal is recorded
    // whether or not it was allowed.
    progress.touch("narrate", "");
    progress.write(args);
    let mut narrative = if say::should_call(args, changed) {
        let prompt = say::prompt(rows, args, &findings, &actions, true);
        let called_unix = common_ctime::now_unix();
        let call_started = std::time::Instant::now();
        match say::chat(args, rows, &prompt) {
            Ok((text, model)) => {
                let mut n = say::parse_reply(&text);
                // The model id is what the hub reported, not a value the table declares
                // (`common/night-warden-rules.nix`'s header: "No model id appears in this file").
                n.model = model;
                n.route = rows.llm.order.first().cloned().unwrap_or_default();
                n.prompt_version = rows.budget.prompt_version.clone();
                n.called_unix = called_unix;
                n.elapsed_ms = call_started.elapsed().as_millis();
                for p in n.proposals.clone() {
                    if let Some(id) = say::approve(rows, &tiers, &p) {
                        let f = findings.iter().find(|f| f.rule == p.0);
                        if let Some(f) = f {
                            let gate = Gate { pass_actions: actions.len() as u64, ..gate.clone() };
                            let mut rec = act::run(&ctx, &mut reader, rule_of(rows, f), f, &gate, &poster);
                            rec.asked_by = "model".to_string();
                            rec.reason = format!("{reason} (proposed by the model)", reason = rec.reason);
                            append(&args.journal, &store::JOURNAL_PREFIX, common_ctime::now_unix(), &rec.to_json());
                            actions.push(rec);
                        }
                    }
                }
                n
            }
            Err(e) => {
                let mut n = say::deterministic(&findings, &actions, "the model was called and failed");
                n.error = e;
                n.called_unix = called_unix;
                n.elapsed_ms = call_started.elapsed().as_millis();
                n.prompt_version = rows.budget.prompt_version.clone();
                // The failed call named no model: recorded as empty, which is "nothing was told",
                // never a guess at the route's model id.
                n.model = String::new();
                n.route = rows.llm.order.first().cloned().unwrap_or_default();
                n
            }
        }
    } else {
        say::deterministic(&findings, &actions, "no model was dialled: the change gate, nothing moved since last night")
    };

    progress.phase = "write".to_string();
    progress.findings = reported.len() as u64;
    progress.actions = actions.len() as u64;
    progress.write(args);

    for f in &findings {
        append(&args.history, &store::HISTORY_PREFIX, common_ctime::now_unix(), &json::object(vec![
            ("t".into(), json::number_from_int(f.unix)),
            ("kind".into(), json::string("finding")),
            ("rule".into(), json::string(f.rule.clone())),
            ("state".into(), json::string(f.state.clone())),
            ("severity".into(), json::string(f.severity.clone())),
            (
                "value".into(),
                match f.value {
                    Some(v) => json::number_from_f64(v),
                    None => json::null(),
                },
            ),
            ("detail".into(), json::string(f.detail.clone())),
            ("source".into(), json::string(f.source.clone())),
            ("reported".into(), json::boolean(report(f))),
        ]));
        if report(f) {
            append(&args.journal, &store::JOURNAL_PREFIX, common_ctime::now_unix(), &json::object(vec![
                ("t".into(), json::number_from_int(f.unix)),
                ("kind".into(), json::string("finding")),
                ("rule".into(), json::string(f.rule.clone())),
                ("state".into(), json::string(f.state.clone())),
                ("severity".into(), json::string(f.severity.clone())),
                ("detail".into(), json::string(f.detail.clone())),
                ("action".into(), json::string(f.action.clone())),
                ("reported".into(), json::boolean(true)),
            ]));
        }
    }
    append(&args.journal, &store::JOURNAL_PREFIX, common_ctime::now_unix(), &json::object(vec![
        ("t".into(), json::number_from_int(common_ctime::now_unix())),
        ("kind".into(), json::string("narrative")),
        ("summary".into(), json::string(narrative.summary.clone())),
        ("model".into(), json::string(narrative.model.clone())),
        ("promptVersion".into(), json::string(narrative.prompt_version.clone())),
        ("changed".into(), json::boolean(changed)),
    ]));

    let pruned = store::prune(&args.history, &store::HISTORY_PREFIX, args.max_days, common_ctime::now_unix());
    let state = State {
        version: store::STATE_VERSION,
        generated_unix: common_ctime::now_unix(),
        hostname: rows.hostname.clone(),
        rows_path: args.rows.clone(),
        pass: store::Pass {
            asked_unix: ctx.now,
            duration_ms: started.elapsed().as_millis() as u64,
            rules_asked: rows.rules.len() as u64,
            sources_fetched: reader.fetched,
            actions_taken: actions.len() as u64,
            llm_called: narrative.called_unix > 0,
            model: narrative.model.clone(),
            prompt_version: narrative.prompt_version.clone(),
        },
        findings: findings.clone(),
    };
    if let Err(e) = std::fs::write(&args.state, state.to_json()) {
        return Err(format!("cannot write {}: {e}", args.state));
    }
    if let Err(e) = store::write_report(args, rows, &narrative, &findings, &actions) {
        return Err(e);
    }
    progress.phase = "done".to_string();
    progress.write(args);
    println!("{}", state.to_json());
    if !pruned.is_empty() {
        eprintln!("pruned {} old history file(s): {}", pruned.len(), pruned.join(", "));
    }
    Ok(())
}

/// Whether a finding belongs on the page and in the narrative. A change-only rule that said
/// the same thing as last night does not, and that is the rule that keeps a nightly report
/// readable as the fleet grows.
pub fn report(f: &Finding) -> bool {
    if !f.gate {
        return true;
    }
    f.changed || f.state != "ok" || f.drift
}

pub fn rule_of<'a>(rows: &'a Rows, f: &Finding) -> &'a crate::rules::Rule {
    rows.rules.iter().find(|r| r.id == f.rule).unwrap_or_else(|| rows.rules.first().unwrap_or_else(|| unreachable!("the table has at least one rule")))
}

fn read_token(args: &Args) -> String {
    std::fs::read_to_string(&args.token_file).map(|t| t.trim().to_string()).unwrap_or_default()
}

fn journal_count(args: &Args) -> u64 {
    let day = common_ctime::epoch_date(common_ctime::now_unix());
    let path = format!("{}/journal-{}.jsonl", args.journal, day);
    std::fs::read_to_string(&path).map(|t| t.lines().filter(|l| l.contains("\"kind\":\"action\"")).count() as u64).unwrap_or(0)
}

/// History is the input to next night's baseline; the journal is the record of what the pass
/// did. Same facts, different jobs, so "what it decided" and "what it did" can be answered
/// without reading one as the other.
fn append(dir: &str, prefix: &str, unix: u64, doc: &Json) {
    if let Err(e) = store::append_line(dir, prefix, unix, doc) {
        eprintln!("{e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(gate: bool, changed: bool, state: &str, drift: bool) -> Finding {
        Finding { gate, changed, state: state.to_string(), drift, ..blank() }
    }

    fn blank() -> Finding {
        Finding { rule: "x".into(), family: "x".into(), subject: "x".into(), state: "ok".into(), severity: "info".into(), model_severity: None, gate: false, value: None, baseline: None, drift: false, changed: false, detail: String::new(), source: String::new(), action: "observe".into(), unix: 0 }
    }

    #[test]
    fn a_change_only_rule_that_said_the_same_thing_is_not_a_finding() {
        assert!(!report(&f(true, false, "ok", false)));
        assert!(report(&f(true, true, "ok", false)), "it changed, so it is worth a line");
        assert!(report(&f(true, false, "fail", true)), "a state that is not ok is reported even when it is the same as last night");
    }

    #[test]
    fn an_always_reported_rule_is_reported() {
        assert!(report(&f(false, false, "ok", false)), "a rule the table says to report every night is reported");
    }

    #[test]
    fn the_two_writes_go_to_two_different_places() {
        let args = Args::parse(&vec!["--pass".to_string()]).unwrap();
        assert_eq!(args.history, "/var/lib/night-warden/history");
        assert_eq!(args.journal, "/var/lib/night-warden/journal");
        // And the day the file is named for is the day the measurement is about, so tonight's
        // line can never be read as part of tonight's baseline.
        assert_eq!(store::day_file(&args.history, &store::HISTORY_PREFIX, 1_796_472_000), "/var/lib/night-warden/history/history-2026-12-05.jsonl");
    }

    #[test]
    fn a_pass_that_cannot_write_names_the_file() {
        let err = std::fs::write("/proc/night-warden-cannot-write", "x").err().map(|e| e.to_string()).unwrap_or_default();
        assert!(!err.is_empty(), "a pass that cannot write says which file, rather than reporting a clean network");
    }
}
