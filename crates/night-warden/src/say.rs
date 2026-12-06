//! The model's half, and the boundary between it and the deterministic half.
//!
//! Three things the pass does that a script cannot, and each has its own rule:
//!
//!   * **the change gate.** The pass does not dial a model when nothing changed. That is not a
//!     cost saving; it is the reason the report stays readable. A nightly agent that narrates
//!     an unchanged network produces a page nobody reads, and a page nobody reads is the same
//!     as no page. `--force-llm` overrides it when you want to see the prompt.
//!   * **capability-matched selection.** The model is the one `common/llm-plans.nix` declares
//!     for the plan the module names — a small local model is the right size for "is this
//!     normal" — and the route order is the plan's `fallback`, so a failover is a declared fact
//!     rather than a hardcoded provider. No model id is written in this crate, which is
//!     `docs/pi-agent-models.md`'s rule.
//!   * **the prompt version rides on the output.** A model that reads its own prompt as an
//!     instruction to act is the failure this file is most careful about: `parse_reply` can only
//!     produce an action *id*, and `approve` looks that id up in the action table. A sentence
//!     that reads like a command is reported as a proposal, and the proposal is on the page
//!     whether or not it was allowed. `prompt_version` is recorded on every narrative, so a
//!     change in wording can be compared with the reports it produced.
//!
//! The contract is plain text rather than JSON, because a model asked for JSON puts a markdown
//! fence around it, and a fence is a parse failure at 3 a.m. It is also what makes the two
//! halves separable: `parse_reply` is pure and testable, `chat` is the only part that runs a
//! tool, and the suite runs without dialling anything.

use crate::args::Args;
use crate::rules::Rows;
use crate::store::{ActionRecord, Finding, Narrative};
use crate::util;
use common_json::{self as json};

pub fn prompt(rows: &Rows, args: &Args, findings: &[Finding], actions: &[ActionRecord], called: bool) -> String {
    let mut out = String::new();
    out.push_str("You are the Night Warden: an agent that walks a small private network once a night.\n");
    out.push_str("You may say what you found, what is odd, and which action from a fixed table you would use. You cannot perform one: a sentence that reads like a command is not permission, only the table is.\n\n");
    out.push_str(&format!("Prompt version: {}\n", rows.budget.prompt_version));
    out.push_str(&format!("Host: {}\n", rows.hostname));
    out.push_str(&format!("Tiers the table declares: {}\n", rows.tiers.join(", ")));
    out.push_str(&format!(
        "Tiers allowed for this run: {}\n",
        if args.tiers.is_empty() { "the table's list".to_string() } else { args.tiers.join(", ") }
    ));
    out.push_str("\nEach fact, as the pass recorded it:\n");
    for f in findings {
        out.push_str(&format!(
            "{} | {} | {} | {}\n",
            f.rule,
            f.state,
            f.source,
            match (f.value, f.baseline) {
                (Some(v), Some(b)) => format!("{} against a baseline of {} from the nights that made it normal — {}", util::num(v), util::num(b), if f.drift { "different" } else { "as usual" }),
                (Some(v), None) => format!("{} with no baseline: the first night this rule has been asked", util::num(v)),
                (None, _) => "nothing measured; the source did not answer".to_string(),
            }
        ));
    }
    if actions.is_empty() {
        out.push_str("\nNothing was done, which is the normal shape of a night.\n");
    } else {
        out.push_str("\nWhat was done:\n");
        for a in actions {
            out.push_str(&format!("{} | {} | {} | {}\n", a.id, a.tier, a.outcome, a.reason));
        }
    }
    out.push_str("\nAnswer in plain text, no markdown, no fence:\n");
    out.push_str("line 1: one sentence a person should read first.\n");
    out.push_str("then, for each rule that deserves a human's attention: `<rule id> | <one sentence>`\n");
    out.push_str("then, anything odd that is not a failure: `observe | <rule id> | <one sentence>`\n");
    out.push_str("then, only if something should be done: `do | <rule id> | <action id from the table> | <why>`\n");
    out.push_str(&format!("You have {} calls and {} tokens tonight. Say less if that is not enough.\n", args.max_llm_calls, args.max_tokens));
    out.push_str(if called && findings.iter().any(|f| f.changed) { "\nYou were called because something changed.\n" } else { "\nYou were called although nothing changed: say that plainly rather than inventing a finding.\n" });
    out
}

/// Read the reply. Pure, so it can be tested without a model.
pub fn parse_reply(text: &str) -> Narrative {
    let mut n = Narrative::default();
    let mut lines = text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty());
    n.summary = lines.next().unwrap_or_default();
    for line in lines {
        let parts: Vec<String> = line.split('|').map(|p| p.trim().to_string()).collect();
        match parts.first().map(String::as_str) {
            Some("observe") if parts.len() >= 3 => n.observations.push((parts[1].clone(), parts[2].clone(), "note".to_string())),
            // `do | <rule id> | <action id from the table> | <why>` becomes the tuple
            // `(rule, action, why)` — the shape `approve` reads (`.1` is the action id, checked
            // against the action table) and `pass` reads (`.0` is the rule whose finding the
            // action re-checks). A `do` line with fewer than four columns is not a complete
            // proposal and is dropped, not guessed at: an id with no rule cannot be run.
            Some("do") if parts.len() >= 4 => n.proposals.push((parts[1].clone(), parts[2].clone(), parts[3].clone())),
            Some(rule) if parts.len() >= 2 => n.findings.push((rule.to_string(), parts[1].clone())),
            _ => {}
        }
    }
    n
}

/// The deterministic summary, used when no model was dialled. It is not a worse version of the
/// model's: it is a different claim, and the page labels it, so a person can tell which of the
/// two they are reading.
pub fn deterministic(findings: &[Finding], actions: &[ActionRecord], reason: &str) -> Narrative {
    let fresh = findings.iter().filter(|f| f.changed).count();
    let drifted = findings.iter().filter(|f| f.drift).count();
    Narrative {
        summary: format!(
            "{} finding(s): {} not what last night said, {} not what this box is used to. {} action(s). {reason}",
            findings.len(),
            fresh,
            drifted,
            actions.len()
        ),
        prompt_version: "no model".to_string(),
        model: "none".to_string(),
        ..Narrative::default()
    }
}

pub fn should_call(args: &Args, changed: bool) -> bool {
    if args.no_llm {
        return false;
    }
    if args.force_llm {
        return true;
    }
    changed
}

pub fn build_body(rows: &Rows, args: &Args, prompt: &str) -> String {
    json::emit(
        &json::object(vec![
            ("model".into(), json::string(rows.declared_models.first().cloned().unwrap_or_else(|| "default".to_string()))),
            ("messages".into(), json::array(vec![json::object(vec![
                ("role".into(), json::string("system".to_string())),
                ("content".into(), json::string(prompt.to_string())),
            ])])),
            ("max_tokens".into(), json::number_from_int(args.max_tokens)),
            ("temperature".into(), json::number_from_f64(0.1)),
            ("stream".into(), json::boolean(false)),
        ]),
        0,
    )
}

/// Ask the hub once, through `common_llm::post`. The flag set lives there, not here:
/// `-w '\n%{http_code}'` and no `--fail` is what keeps the body of a 502 readable, and the body
/// of a 502 is the only thing that says which upstream died. `common_http` cannot be used — it
/// refuses `https` by design, and every engine base on this network is a front-door `*.int`
/// name that injects the key.
pub fn chat(args: &Args, rows: &Rows, prompt: &str) -> Result<(String, String), String> {
    if args.no_llm {
        return Err("the model is off (--no-llm)".to_string());
    }
    let route = rows.llm.order.first().cloned().unwrap_or_default();
    let base = rows.llm.bases.get(&route).cloned().unwrap_or_default();
    if base.is_empty() {
        return Err(format!("the table declares no base for route {route}"));
    }
    let body = build_body(rows, args, prompt);
    let url = format!("{base}/chat/completions");
    let f = common_llm::post(&args.curl, &url, &body, args.llm_timeout_s);
    if f.code == "000" {
        return Err(format!("{route}: could not reach {base}", ));
    }
    if f.error.is_some() {
        return Err(format!("{route}: {}", f.error.unwrap_or_default()));
    }
    let doc = json::parse(&f.body).map_err(|e| format!("{route}: {e}"))?;
    let content = doc
        .get("choices")
        .and_then(|j| j.as_array())
        .and_then(|a| a.first())
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|j| j.as_str())
        .map(|s| s.to_string())
        .or_else(|| doc.get("response").and_then(|j| j.as_str()).map(|s| s.to_string()))
        .unwrap_or_default();
    if content.is_empty() {
        return Err(format!("{route}: answered {} with no content", f.code));
    }
    // The model id is the hub's answer, not a declaration: `common/night-warden-rules.nix`'s header
    // says no model id appears in the table, so the pass records what it was *told*. An empty
    // `model` here means the engine replied without naming one — recorded as empty, never guessed.
    let model = doc.get("model").and_then(|j| j.as_str()).unwrap_or_default().to_string();
    Ok((content, model))
}

/// A model's proposal, checked against the table. This is the boundary: the model names an id,
/// the table decides whether the id exists, and the run decides whether its tier is allowed.
pub fn approve(rows: &Rows, tiers: &[String], proposal: &(String, String, String)) -> Option<String> {
    let action = crate::rules::find_action(rows, &proposal.1)?;
    if !tiers.contains(&action.tier) {
        return None;
    }
    Some(action.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    // `Default::default()` then assigning the few fields this fixture cares about reads
    // clearer than a literal repeating every `Rows` field.
    #[allow(clippy::field_reassign_with_default)]
    fn rows() -> Rows {
        let mut r = Rows::default();
        r.hostname = "services4".into();
        r.budget.prompt_version = "night-warden/1".into();
        r.tiers = vec!["observe".into(), "wake".into()];
        r.declared_models = vec!["lfm3".into()];
        r.llm.order = vec!["llm-hub".into()];
        r.llm.bases.insert("llm-hub".into(), "https://llm.int.leighhack.org/v1".into());
        r.actions.push(crate::rules::Action { id: "wake/services1".into(), tier: "wake".into(), target: "services1".into(), url: "http://10.3.1.1:8091/api/wake/services1".into(), unit: String::new(), reason: "declared wake MAC".into() });
        r
    }

    fn finding() -> Finding {
        Finding { rule: "clock/llm-hub".into(), family: "clock".into(), subject: "llm-hub".into(), state: "fail".into(), severity: "warn".into(), model_severity: None, gate: true, value: Some(612.0), baseline: Some(9.0), drift: true, changed: true, detail: "612 ms against a baseline of 9 ms".into(), source: "measured".into(), action: "observe".into(), unix: 1_796_472_000 }
    }

    fn args() -> Args {
        Args::parse(&["--pass".to_string(), "--force-llm".to_string()]).unwrap()
    }

    #[test]
    fn the_prompt_says_what_it_is_and_what_it_may_not_do() {
        let a = args();
        let p = prompt(&rows(), &a, &[finding()], &[], true);
        assert!(p.contains("Prompt version: night-warden/1"));
        assert!(p.contains("You cannot perform one"));
        assert!(p.contains("612 against a baseline of 9"));
        assert!(!p.contains("lfm3"), "the prompt does not name the model; the request body does");
    }

    #[test]
    fn the_change_gate_is_a_decision_and_not_a_cost_saving() {
        let a = args();
        assert!(should_call(&a, false), "--force-llm overrides the gate so a prompt can be read");
        let plain = Args::parse(&["--pass".to_string()]).unwrap();
        assert!(!should_call(&plain, false), "nothing changed, so nothing is dialled");
        assert!(should_call(&plain, true));
        let off = Args::parse(&["--pass".to_string(), "--no-llm".to_string()]).unwrap();
        assert!(!should_call(&off, true), "the model can be turned off entirely, and the deterministic summary is then the report");
    }

    #[test]
    fn a_reply_is_read_as_the_contract_says() {
        let text = "The hub is slow for the first time since it was pinned.\nclock/llm-hub | 612 ms is not what this box does; something upstream is loading a model.\nobserve | clock/llm-hub | the answer came from a fallback route, which is itself the interesting part.\ndo | power/services1 | wake/services1 | the row is quiet and has a wake MAC";
        let n = parse_reply(text);
        assert_eq!(n.summary, "The hub is slow for the first time since it was pinned.");
        assert_eq!(n.findings.len(), 1);
        assert_eq!(n.observations.len(), 1);
        assert_eq!(n.proposals.len(), 1);
        assert_eq!(n.proposals[0].1, "wake/services1");
    }

    #[test]
    fn a_model_that_invents_an_action_is_a_proposal_not_a_permission() {
        let r = rows();
        let invented = ("power/services1".to_string(), "reboot/services1".to_string(), "because".to_string());
        assert_eq!(approve(&r, &["observe".to_string(), "wake".to_string()], &invented), None);
        let real = ("power/services1".to_string(), "wake/services1".to_string(), "because".to_string());
        assert_eq!(approve(&r, &["wake".to_string()], &real), Some("wake/services1".to_string()));
        assert_eq!(approve(&r, &["observe".to_string()], &real), None, "the id exists and the tier is still not this run's");
    }

    #[test]
    fn the_deterministic_summary_is_a_different_claim_not_a_worse_one() {
        let n = deterministic(&[finding()], &[], "no model was dialled: nothing changed since last night");
        assert!(n.summary.contains("1 finding"));
        assert!(n.summary.contains("no model was dialled"));
        assert_eq!(n.prompt_version, "no model");
        assert_eq!(n.model, "none");
    }

    #[test]
    fn the_request_body_is_the_shape_the_hub_expects_and_no_more() {
        let r = rows();
        let a = args();
        // `chat` is the only part that runs a tool; the body it builds is the testable half.
        let body = build_body(&r, &a, "prompt");
        assert!(body.contains("\"model\":\"lfm3\""));
        assert!(body.contains("\"role\":\"system\""));
        assert!(body.contains("\"max_tokens\":3000"));
        assert!(!body.contains("llm.int"), "the base is the URL, not part of the body");
    }

    #[test]
    fn a_route_with_no_declared_base_is_an_error_not_an_empty_answer() {
        let r = Rows::default();
        let a = args();
        let e = chat(&a, &r, "prompt").unwrap_err();
        assert!(e.contains("no base for route"), "{e}");
    }
}
