//! One pass, in the order the pass has to happen.
//!
//! ```text
//! read the config document
//!   → gather every question, once, at the source that owns the fact (exporter metrics on localhost,
//!     file facts this box renders, front-door *.int names via curl)
//!   → compute the baseline from the nights before tonight (before writing tonight's line)
//!   → report: a question whose answer said the same thing as last night is not a finding
//!   → narrate, only if something changed (the change gate) — plain text, not JSON, bounded by one call
//!   → write the state, the journal, the report and the progress file
//! ```
//!
//! Two things about the order that are not incidental:
//!
//!   * the baseline is computed **before** tonight's line is appended, or tonight is compared with
//!     itself and every night looks normal;
//!   * the second round is bounded by the same budget as the first: `max_llm_calls` is one, so the
//!     loop is "gather once, then say what the evidence says", not "ask until the model is happy".
//!     An unbounded loop on a network is an outage with a nice interface.
//!
//! Nothing here writes outside its own directories. The pass is read-only against the network: there
//! is no action half in this crate, so a sentence that reads like a command is a proposal recorded
//! rather than obeyed, and the proposal is on the page whether or not anyone allowed it.

use crate::args::Args;
use crate::config::Config;
// The types come from `main.rs`'s mod list, imported here by name:
use crate::evidence::{Ctx, HttpResolver, Reader};
use crate::say::{self, LlmClient};
use crate::store::{self, Finding, Narrative, Pass, Progress, State};
use common_json as json;

/// The generic pass: resolver and client injected so the test suite runs without dialling anything
/// (`FakeHttp`/`FakeLlm` in `evidence.rs`/`say.rs`). Production passes `SystemHttp`/`SystemLlm`.
pub fn run<R: HttpResolver, C: LlmClient>(
    args: &Args,
    doc: &Config,
    resolver: &R,
    client: &C,
) -> Result<(), String> {
    let prev = State::load(args);
    let now = common_ctime::now_unix();
    let ctx = Ctx {
        args,
        doc,
        prev: &prev,
        now,
        resolver,
    };
    let reader = Reader::new(&ctx);
    let started = std::time::Instant::now();

    let mut progress = Progress::new("ask");
    progress.write(args)?;
    progress.questions_total = doc.questions.len() as u64;

    let mut findings = Vec::new();
    let mut changed = false;
    for q in &doc.questions {
        // `question` is the loop's element aliased once, not a second copy of it:
        let question = q;
        // The evidence module comes from `main.rs`'s mod list, imported here by name:
        let f = crate::evidence::ask(&ctx, &reader, question);
        // The baseline is computed before tonight's line is appended: `history_values` reads the
        // nights *before* this one, so tonight is not compared with itself.
        let baseline = crate::util::median(&store::history_values(args, &q.id, args.max_days));
        // A change is two things, and a gate that only looks at the first reports an outage as
        // "nothing moved": the number moved, or the state word moved. A source that was `ok` last
        // night and is `unknown` tonight has no number to compare, so the state word is the whole
        // of the evidence — and a gate that cannot see it is a gate that misses the incident.
        let number_changed = match (f.value, baseline) {
            (Some(v), Some(b)) => v != b,
            _ => false, // nothing to compare against is not a change
        };
        let state_changed = ctx
            .prev
            .finding(&q.id)
            .map(|p| p.state != f.state)
            .unwrap_or(false);
        let changed_this = number_changed || state_changed;
        if q.gate && !changed_this {
            continue; // a change-only question that said the same thing as last night is not a finding
        }
        findings.push(Finding {
            question: q.id.clone(),
            // `state` and `gate` both come from the reader once:
            state: f.state.clone(),
            // `gate` comes from the loop's element once, not twice:
            gate: question.gate,
            severity: question.severity.clone(),
            model_severity: None,
            value: f.value,
            baseline,
            changed: changed_this,
            detail: f.detail.clone(),
            source: f.source.clone(),
            unix: now,
        });
        if changed_this {
            changed = true;
        }
        progress.questions_done += 1;
        progress.question = q.id.clone();
        progress.write(args)?;
    }

    // Append tonight's lines *after* the baseline was computed, or tonight is compared with itself.
    for finding in &findings {
        store::append_line(
            &args.history,
            store::HISTORY_PREFIX,
            now,
            &finding.to_json(),
        )?;
        store::append_line(
            &args.journal,
            store::JOURNAL_PREFIX,
            now,
            &finding.to_json(),
        )?;
    }

    // The call counter is read *before* the call, not after it: the pass has one call because the
    // document says one, and the guard is what keeps any round added later inside the cap. A cap that
    // is never read is a cap that exists only in the document.
    let mut llm_calls = 0u64;
    let reason = if args.no_llm {
        "no model was dialled: --no-llm, so the deterministic half only".to_string()
    } else if llm_calls >= say::calls_allowed(args, doc) {
        format!(
            "no model was dialled: the budget is {} call(s) and {} were spent",
            say::calls_allowed(args, doc),
            llm_calls
        )
    } else {
        "no model was dialled: the change gate, nothing moved since last night".to_string()
    };

    let narrative = if say::should_call(args, doc, changed, llm_calls) {
        let prompt_str = say::prompt(doc, &prev, &findings, true);
        let called_unix = common_ctime::now_unix();
        let call_started = std::time::Instant::now();
        // The endpoint is asked whether it is up before the one call is spent, but the model the
        // narrative records is the key the *flake declared* — see `Config::model`. `discover()`'s
        // `first()` was the model on the old per-engine `agentOrder`, where each box answers one
        // pack; on the hub it is whichever row `/v1/models` happens to list first, so recording it
        // would credit a card nobody chose to the report the change gate compares night to night.
        let base = doc.bases.first().cloned().unwrap_or_default();
        // The key is checked here rather than at `load`: the deterministic half needs no model, so
        // an empty key must not kill the pass — and the hub 404s a name it cannot route, so
        // dialling with none would let *it* choose the card the report is attributed to.
        if doc.model.is_empty() {
            let mut no_model = say::deterministic(&findings, "no model key declared");
            no_model.error = "model: empty — the hub needs a qualified <box>/<pack> key from common/llm-plans.nix to route".to_string();
            no_model.prompt_version = doc.budget.prompt_version.clone();
            no_model.route = doc.agent_order.first().cloned().unwrap_or_default();
            no_model
        } else {
            match client.discover(args, &base) {
                Ok(_) => {
                    let body = json::emit(
                        &json::object(vec![
                            ("model".into(), json::string(doc.model.clone())),
                            (
                                "messages".into(),
                                json::array(vec![json::object(vec![
                                    ("role".into(), json::string("user")),
                                    ("content".into(), json::string(json::quoted(&prompt_str))),
                                ])]),
                            ),
                            (
                                "max_tokens".into(),
                                json::number_from_int(say::tokens_allowed(args, doc)),
                            ),
                        ]),
                        0,
                    );
                    match client.chat(args, &base, &body) {
                        Ok(text) => {
                            llm_calls += 1; // spent, and the guard above is what makes the second round impossible
                            let (fs, obs, props) = say::parse_reply(&text);
                            let narrative_record = Narrative {
                                summary: text.lines().next().unwrap_or("").to_string(),
                                findings: fs,
                                observations: obs,
                                proposals: props,
                                // The declared key, not `discover()`'s `first()`: this is the model the
                                // pass *asked for*, and provenance naming a card the hub happened to
                                // list first would attribute a narrative to a decision nobody made.
                                model: doc.model.clone(),
                                route: doc.agent_order.first().cloned().unwrap_or_default(),
                                prompt_version: doc.budget.prompt_version.clone(),
                                called_unix,
                                elapsed_ms: call_started.elapsed().as_millis(),
                                tokens: 0, // no token count here: plain text contract, not JSON usage fields
                                error: String::new(),
                            };
                            narrative_record
                        }
                        Err(e) => {
                            let mut fallback =
                                say::deterministic(&findings, "the model was called and failed");
                            fallback.error = e;
                            fallback.called_unix = called_unix;
                            fallback.elapsed_ms = call_started.elapsed().as_millis();
                            fallback.prompt_version = doc.budget.prompt_version.clone();
                            // The failed call named no model: recorded as empty, never a guess at the route's id.
                            fallback.model = String::new();
                            fallback.route = doc.agent_order.first().cloned().unwrap_or_default();
                            fallback
                        }
                    }
                }
                Err(e) => {
                    let mut discovery_fail = say::deterministic(&findings, "discovery failed");
                    discovery_fail.error = e;
                    discovery_fail.prompt_version = doc.budget.prompt_version.clone();
                    discovery_fail.model = String::new();
                    discovery_fail.route = doc.agent_order.first().cloned().unwrap_or_default();
                    discovery_fail
                }
            }
        }
    } else {
        say::deterministic(&findings, &reason)
    };

    // The narrative is a record, not only prose: the page reads the journal line, so the model's
    // findings, observations and proposals survive the night. A report alone would be the only place
    // they exist, and a report is the first line of a file a person chose to open.
    store::append_line(
        &args.journal,
        store::JOURNAL_PREFIX,
        now,
        &narrative.to_json(),
    )?;

    progress.phase = "write".to_string();
    progress.findings = findings.len() as u64;
    progress.write(args)?;

    store::write_report(args, doc, &narrative, &findings)?;

    let duration_ms = started.elapsed().as_millis() as u64;
    let state_record = State {
        version: store::STATE_VERSION,
        generated_unix: now,
        hostname: doc.hostname.clone(),
        config_path: args.config.clone(),
        pass: Pass {
            asked_unix: now,
            duration_ms,
            questions_gathered: findings.len() as u64,
            sources_fetched: doc.questions.len() as u64,
            llm_called: !narrative.model.is_empty(),
            llm_calls,
            model: narrative.model.clone(),
            prompt_version: narrative.prompt_version.clone(),
        },
        findings: findings.clone(),
    };
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&args.state)
        .map_err(|e| format!("{}: {}", args.state, e))?;
    writeln!(file, "{}", json::emit(&state_record.to_json(), 0))
        .map_err(|e| format!("{}: {}", args.state, e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::evidence::FakeHttp;
    use crate::say::FakeLlm;

    // Every fixture goes in its own temp directory, keyed by pid plus an atomic counter: cargo runs
    // the tests in parallel inside one binary, so a name keyed on pid alone gives every test the same
    // file and one pass writes inside another's read (`store.rs`'s tests have the same reasoning).
    fn run_dir(name: &str, force_llm: bool) -> Args {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = format!(
            "/tmp/audit-{}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed),
            name
        );
        for sub in ["", "/history", "/journal", "/reports"] {
            std::fs::create_dir_all(format!("{}{}", dir, sub)).unwrap();
        }
        Args {
            mode: crate::args::Mode::Pass,
            ask_question: String::new(),
            config: format!("{dir}/config.json"),
            state: format!("{dir}/state.json"),
            history: format!("{dir}/history"),
            journal: format!("{dir}/journal"),
            reports: format!("{dir}/reports"),
            progress: format!("{dir}/progress.json"),
            token_file: String::new(),
            bind: String::new(),
            port: 0,
            no_llm: false,
            force_llm,
            max_days: 14,
            max_llm_calls: 1,
            max_tokens: 3000,
            llm_timeout_s: 15,
            http_timeout_s: 3,
            curl: "curl".into(),
        }
    }

    #[test]
    fn fake_pass_gathers_writes_and_narrates_without_dialling() {
        // Nothing in this test reaches the network: `FakeHttp` answers a canned body and `FakeLlm`
        // a canned reply, so the pass's shape — gather once, write, narrate — is what is tested.
        let args = run_dir("pass", true);
        std::fs::write(
            &args.config,
            "{\"version\":1,\"hostname\":\"services1\",\"agentOrder\":[\"llm-hub\"],\"bases\":[\"https://llm.int.leighhack.org/v1\"],\"model\":\"services2/qwen4-35b-a3b-balanced\",\"questions\":[{\"id\":\"disk\",\"scheme\":\"http\",\"url\":\"http://localhost:9633/metrics\",\"severity\":\"warn\",\"gate\":false,\"cmp\":\"lt\",\"threshold\":24.0,\"note\":\"\"}],\"budget\":{\"maxLlmCalls\":1,\"maxTokens\":3000,\"promptVersion\":\"night-audit/1\",\"llmTimeoutS\":15,\"httpTimeoutS\":3}}",
        )
        .unwrap();
        // The gate would keep the model out on a first night (nothing to compare with), so the test
        // forces the call to exercise the narrative half as well.
        let doc = Config::load(&args).unwrap();
        let resolver = FakeHttp;
        let client = FakeLlm;
        let result = run::<FakeHttp, FakeLlm>(&args, &doc, &resolver, &client);
        assert!(
            result.is_ok(),
            "the deterministic half plus fake narrative wrote its files cleanly"
        );

        // Read the pass back through the same files the page reads, not through the return value.
        let state = State::load(&args);
        assert_eq!(state.findings.len(), 1, "the question was reported");
        assert_eq!(state.pass.llm_calls, 1);
        assert!(
            state.pass.llm_calls <= say::calls_allowed(&args, &doc),
            "the cap is one call and the pass spent one"
        );
        let narrative = Narrative::read(&args);
        // The declared key, not `FakeLlm::discover`'s "fake-model": the recorded model is the one
        // the pass asked the hub for, so provenance names a decision rather than a list position.
        assert_eq!(narrative.model, "services2/qwen4-35b-a3b-balanced");
        assert_eq!(
            narrative.observations.len(),
            1,
            "the journal line is what the page reads"
        );
        assert_eq!(
            narrative.proposals.len(),
            1,
            "a proposal is recorded, never obeyed"
        );
        assert!(std::fs::metadata(store::report_path(
            &args.reports,
            &common_ctime::epoch_date(common_ctime::now_unix())
        ))
        .is_ok());
    }

    #[test]
    fn change_gate_keeps_the_model_out_when_nothing_moved() {
        // A question with `gate = true` whose answer matched last night's baseline is not reported,
        // and no model is dialled — the change gate is the default (`say.rs` owns the rule).
        let args = run_dir("gate", false);
        std::fs::write(
            &args.config,
            "{\"version\":1,\"hostname\":\"services1\",\"agentOrder\":[],\"bases\":[],\"model\":\"\",\"questions\":[{\"id\":\"q\",\"scheme\":\"http\",\"url\":\"http://localhost:9100/metrics\",\"severity\":\"info\",\"gate\":true,\"cmp\":\"lt\",\"threshold\":24.0,\"note\":\"\"}],\"budget\":{\"maxLlmCalls\":1,\"maxTokens\":3000,\"promptVersion\":\"\",\"llmTimeoutS\":15,\"httpTimeoutS\":3}}",
        )
        .unwrap();
        let doc = Config::load(&args).unwrap();
        // FakeHttp answers 12.0 which is below threshold → ok; no history means no baseline and no
        // previous pass, so there is nothing to have changed and the model stays out.
        let resolver = FakeHttp;
        let client = FakeLlm;
        let result = run::<FakeHttp, FakeLlm>(&args, &doc, &resolver, &client);
        assert!(result.is_ok());
        let state = State::load(&args);
        assert!(
            state.findings.is_empty(),
            "an unchanged gate question is not a finding"
        );
        assert_eq!(
            state.pass.llm_calls, 0,
            "the gate, not the budget, kept the model out"
        );
    }

    #[test]
    fn a_source_that_went_unknown_counts_as_a_change_without_a_number() {
        // The rule the gate needs: a fact with no number can still have moved. Last night the
        // question answered `quiet`; tonight the same source answers `ok`, and that is a change the
        // number-only version of the gate would report as "nothing moved" — which is how an outage is
        // missed on the one night it matters.
        let args = run_dir("state-word", false);
        std::fs::write(
            &args.config,
            "{\"version\":1,\"hostname\":\"services1\",\"agentOrder\":[\"llm-hub\"],\"bases\":[\"https://llm.int.leighhack.org/v1\"],\"model\":\"services2/qwen4-35b-a3b-balanced\",\"questions\":[{\"id\":\"pin\",\"scheme\":\"file\",\"url\":\"file:///etc/ssh/night-audit-missing-pin\",\"severity\":\"error\",\"gate\":true,\"cmp\":\"eq\",\"threshold\":0.0,\"note\":\"\"}],\"budget\":{\"maxLlmCalls\":1,\"maxTokens\":3000,\"promptVersion\":\"night-audit/1\",\"llmTimeoutS\":15,\"httpTimeoutS\":3}}",
        )
        .unwrap();
        std::fs::write(
            &args.state,
            r#"{"version":1,"pass":{"askedUnix":1796472000,"durationMs":40,"questionsGathered":1,"sourcesFetched":1,"llmCalled":false,"llmCalls":0,"model":"","promptVersion":"night-audit/1"},"findings":[{"kind":"finding","question":"pin","state":"ok","severity":"error","value":null,"baseline":null,"changed":false,"detail":"the pin file was there","source":"file:///etc/ssh/night-audit-missing-pin","unix":1796472000}]}"#,
        )
        .unwrap();
        let doc = Config::load(&args).unwrap();
        let resolver = FakeHttp;
        let client = FakeLlm;
        let result = run::<FakeHttp, FakeLlm>(&args, &doc, &resolver, &client);
        assert!(result.is_ok());
        let state = State::load(&args);
        assert_eq!(
            state.findings.len(),
            1,
            "the state word moved, so it is a finding"
        );
        assert_eq!(
            state.findings[0].state, "unknown",
            "a missing file is `unknown`, not `quiet`"
        );
        assert!(
            state.findings[0].changed,
            "and the record says which kind of change it was"
        );
        assert_eq!(
            state.pass.llm_calls, 1,
            "a change the gate can see dials the model"
        );
    }
}
