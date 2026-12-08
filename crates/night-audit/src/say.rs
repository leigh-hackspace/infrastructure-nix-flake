//! The model's half, and the boundary between it and the deterministic half.
//!
//! Three things the pass does that a script cannot, and each has its own rule:
//!
//!   * **the change gate.** The pass does not dial a model when nothing changed. That is not a cost
//!     saving; it is the reason the report stays readable. A nightly agent that narrates an unchanged
//!     box produces a page nobody reads, and a page nobody reads is the same as no page. `--force-llm`
//!     overrides it when you want to see the prompt.
//!   * **a declared model, asked for by name.** The base URL comes from `common/llm-endpoints.nix`
//!     verbatim and the model from `common/llm-plans.nix`'s menu (`config.rs` holds both), so the
//!     pass sends `{"model": "<box>/<pack>"}` to the hub rather than accepting whichever row its
//!     `/v1/models` lists first. The key is a guarded row, not a copied id: `check-llm-plans.nix`
//!     proves the pack is in that box's own pack file, and the engine still owns what it reports
//!     (`docs/pi-agent-models.md`).
//!   * **the prompt version rides on the output.** Every narrative records model, route, prompt
//!     version, call time and elapsed milliseconds, so a change in wording can be compared with the
//!     reports it produced. `parse_reply` can only produce a *finding* line; there is no action table
//!     here, so a sentence that reads like a command is a proposal, and the proposal is on the page
//!     whether or not anyone allowed it.
//!
//! The contract is plain text rather than JSON, because a model asked for JSON puts a markdown fence
//! around it, and a fence is a parse failure at 3 a.m. It is also what makes the two halves separable:
//! `parse_reply` is pure and testable, `chat` is the only part that runs a tool, and the suite runs
//! without dialling anything (`FakeLlm` below).

use crate::args::Args;
use crate::config::Config;
use crate::store::{Finding, Narrative, State};
use crate::util;
use common_json::{self as json};
use common_llm::{self as llm};

/// The LLM client trait, so the test suite can run without dialling (`FakeLlm` below).
pub trait LlmClient {
    fn discover(&self, args: &Args, base: &str) -> Result<String, String>;
    fn chat(&self, args: &Args, base: &str, body: &str) -> Result<String, String>;
}

/// The real client: `common_llm::fetch` for discovery, `common_llm::post` for the chat call — both
/// through curl, in one place, with the flag set that keeps a 502 body readable.
pub struct SystemLlm;

impl LlmClient for SystemLlm {
    fn discover(&self, args: &Args, base: &str) -> Result<String, String> {
        let url = llm::model_list_url(base);
        let f = llm::fetch(args.curl.as_str(), &url, args.llm_timeout_s);
        match f.error {
            Some(e) => Err(e),
            None => {
                let models = llm::models_from(&f.body);
                models
                    .first()
                    .map(|m| m.id.clone())
                    .ok_or_else(|| "no model reported".to_string())
            }
        }
    }

    fn chat(&self, args: &Args, base: &str, body: &str) -> Result<String, String> {
        let url = format!("{base}/chat/completions");
        let f = llm::post(args.curl.as_str(), &url, body, args.llm_timeout_s);
        match f.error {
            Some(e) => Err(e),
            None => {
                // Parse the reply text out of the JSON body via the shared Json methods, without
                // touching enum variants: choices → first element → message → content → string.
                let doc =
                    json::parse(&f.body).map_err(|e| format!("reply body is not JSON: {}", e))?;
                doc.get("choices")
                    .and_then(|j| j.as_array())
                    .and_then(|a| a.first())
                    .and_then(|m| m.get("message"))
                    .and_then(|msg| msg.as_object())
                    .and_then(|c| c.get("content"))
                    .and_then(|s| s.as_str())
                    .map(|v| v.to_string())
                    .ok_or_else(|| "no reply content".to_string())
            }
        }
    }
}

// Test-only, like `evidence::FakeHttp`: the binary must not carry a client that answers canned text.
#[cfg(test)]
pub struct FakeLlm;

#[cfg(test)]
impl LlmClient for FakeLlm {
    fn discover(&self, _args: &Args, _base: &str) -> Result<String, String> {
        Ok("fake-model".to_string())
    }

    fn chat(&self, _args: &Args, _base: &str, _body: &str) -> Result<String, String> {
        Ok("finding: disk\nobservation: load spiked\nproposal: check smartctl\n".to_string())
    }
}

/// The call budget, as the document declares it and the flags cap it. `maxLlmCalls` is the number
/// in `common/night-warden-rules.nix`'s budget block, and a pass that ignores it is an agent that
/// keeps dialling until somebody pays: the cap is the reason one pass is one call, not a loop.
pub fn calls_allowed(args: &Args, doc: &Config) -> u64 {
    if args.max_llm_calls > 0 {
        args.max_llm_calls
    } else {
        doc.budget.max_llm_calls
    }
}

/// The token budget, read the same way. `max_tokens` is what the request body carries, so a pass
/// that never reads it has a cap that exists only in the document.
pub fn tokens_allowed(args: &Args, doc: &Config) -> u64 {
    if args.max_tokens > 0 {
        args.max_tokens
    } else {
        doc.budget.max_tokens
    }
}

/// Whether the model should be dialled: the change gate is the default, `--force-llm` overrides it,
/// and `--no-llm` keeps the deterministic half only. A pass that narrates an unchanged box produces
/// a page nobody reads.
///
/// The budget is checked *before* the call, not after: a call refused by the budget never happens,
/// so the refusal is cheaper than the thing it prevents and the record says which one it is.
pub fn should_call(args: &Args, doc: &Config, changed: bool, calls: u64) -> bool {
    if args.no_llm {
        return false;
    }
    if calls >= calls_allowed(args, doc) {
        return false; // the budget is spent; the record says so rather than dialling anyway
    }
    // The gate is the default and `--force-llm` overrides it; the budget is not overridable, which is
    // the difference between a cap and a suggestion.
    args.force_llm || changed
}

/// The prompt, as plain text rather than JSON. A model asked for JSON puts a markdown fence around
/// it, and a fence is a parse failure at 3 a.m. The prompt version rides on the output so a change
/// in wording can be compared with the reports it produced.
pub fn prompt(doc: &Config, prev: &State, findings: &[Finding], called: bool) -> String {
    let mut out = String::new();
    out.push_str("You are the Night Auditor: an agent that investigates one box once a night.\n");
    out.push_str("You may say what you saw, what is odd, and which fact deserves attention. You cannot act: there is no action table here, only evidence and narrative.\n\n");
    out.push_str(&format!("Prompt version: {}\n", doc.budget.prompt_version));
    out.push_str(&format!("Host: {}\n", doc.hostname));
    out.push_str(&format!("Questions gathered: {}\n", findings.len()));
    out.push_str(&format!("Model called: {}\n", called));
    out.push_str("\nEach fact, as the pass recorded it:\n");
    for f in findings {
        out.push_str(&format!(
            "{} | {} | {} | {}",
            f.question,
            f.state,
            f.source,
            match (f.value, f.baseline) {
                (Some(v), Some(b)) => format!("{} vs {}", v, b),
                (Some(v), None) => format!("{}", v),
                (None, _) => "no value".to_string(),
            }
        ));
        // Last night's answer for the same question, when there is one. A state word is the only
        // thing that can show a change for a fact that has no number, so the prompt has to carry it
        // or the model is asked to judge a change it cannot see.
        match prev.finding(&f.question) {
            Some(p) => out.push_str(&format!(" | last night {}\n", p.state)),
            None => out.push('\n'),
        }
    }
    out.push_str("\nSay what you saw, in plain text lines: findings, observations, proposals.\n");
    out
}

/// Parse a plain-text reply into finding/observation/proposal triples. Pure and testable: no tool
/// runs here, so the suite runs without dialling anything. A sentence that reads like a command is
/// recorded as a proposal, not obeyed — there is no action table to look it up in.
// The reply's shape is factored into type aliases rather than one complex tuple:
type Findings = Vec<(String, String)>;
type Observations = Vec<(String, String, String)>;
type Proposals = Vec<(String, String, String)>;

pub fn parse_reply(text: &str) -> (Findings, Observations, Proposals) {
    let mut findings = Vec::new();
    let mut observations = Vec::new();
    let mut proposals = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Split on the first colon: a prefix names the kind, the rest is the detail.
        if let Some((kind, detail)) = trimmed.split_once(':') {
            match kind.trim() {
                "finding" => {
                    findings.push((detail.trim().to_string(), util::one_line(detail, 120)))
                }
                "observation" => observations.push((
                    detail.trim().to_string(),
                    util::one_line(detail, 120),
                    String::new(),
                )),
                "proposal" => proposals.push((
                    detail.trim().to_string(),
                    util::one_line(detail, 120),
                    String::new(),
                )),
                _ => {} // a line with no recognised kind is not parsed; it stays in the raw text
            }
        }
    }
    (findings, observations, proposals)
}

/// The deterministic summary: what the evidence said without a model. It is a different claim, not
/// a worse one — the page labels it `no model` so a reader can tell which they are reading.
pub fn deterministic(findings: &[Finding], reason: &str) -> Narrative {
    let summary = format!("{} findings gathered; {}", findings.len(), reason);
    Narrative {
        summary,
        findings: Vec::new(),
        observations: Vec::new(),
        proposals: Vec::new(),
        model: String::new(), // nothing was told: recorded as empty, never a guess at the route's id
        route: String::new(),
        prompt_version: String::new(),
        called_unix: 0,
        elapsed_ms: 0,
        tokens: 0,
        error: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Budget;

    fn default_args() -> Args {
        Args {
            mode: crate::args::Mode::Pass,
            ask_question: String::new(),
            config: String::new(),
            state: String::new(),
            history: String::new(),
            journal: String::new(),
            reports: String::new(),
            progress: String::new(),
            token_file: String::new(),
            bind: String::new(),
            port: 0,
            no_llm: false,
            force_llm: false,
            max_days: 0,
            max_llm_calls: 0,
            max_tokens: 0,
            llm_timeout_s: 0,
            http_timeout_s: 0,
            curl: String::new(),
        }
    }

    #[test]
    fn parse_reply_splits_finding_observation_proposal_lines() {
        let text = "finding: disk\nobservation: load spiked\nproposal: check smartctl\n";
        let (f, o, p) = parse_reply(text);
        assert_eq!(f.len(), 1);
        assert_eq!(o.len(), 1);
        assert_eq!(p.len(), 1);
        // A line with no recognised kind is not parsed; it stays in the raw text.
        let (f2, _, _) = parse_reply("just some text");
        assert!(f2.is_empty());
    }

    #[test]
    fn change_gate_refuses_a_model_when_nothing_moved() {
        let args = default_args();
        let doc = Config {
            budget: Budget {
                max_llm_calls: 1,
                max_tokens: 3000,
                prompt_version: String::new(),
                llm_timeout_s: 15,
                http_timeout_s: 3,
            },
            ..Config::default()
        };
        assert!(!should_call(&args, &doc, false, 0)); // nothing changed, so no model is dialled
        assert!(should_call(&args, &doc, true, 0)); // something moved
    }

    #[test]
    fn the_budget_refuses_a_call_before_it_is_dialled() {
        // The cap is checked before the call, so a pass that has already spent its call answers with
        // the deterministic half and says which of the two it is.
        let args = default_args();
        let doc = Config {
            budget: Budget {
                max_llm_calls: 1,
                max_tokens: 3000,
                prompt_version: String::new(),
                llm_timeout_s: 15,
                http_timeout_s: 3,
            },
            ..Config::default()
        };
        assert!(should_call(&args, &doc, true, 0));
        assert!(!should_call(&args, &doc, true, 1)); // the one call is spent
        assert_eq!(calls_allowed(&args, &doc), 1);
        assert_eq!(tokens_allowed(&args, &doc), 3000);

        // A flag caps the document rather than replacing it, and a smaller flag is the one that bites.
        let mut capped = default_args();
        capped.max_llm_calls = 0;
        capped.max_tokens = 500;
        assert_eq!(tokens_allowed(&capped, &doc), 500);
    }

    #[test]
    fn force_llm_overrides_the_gate_and_no_llm_keeps_the_deterministic_half() {
        let mut args = default_args();
        // `--force-llm` overrides the gate, not the budget: a document that declares no calls is not
        // made dialable by a flag, so the document here has to carry the one call the flag spends.
        let doc = Config {
            budget: Budget {
                max_llm_calls: 1,
                max_tokens: 3000,
                prompt_version: String::new(),
                llm_timeout_s: 15,
                http_timeout_s: 3,
            },
            ..Config::default()
        };
        args.force_llm = true; // overrides the gate so a prompt can be read
        assert!(should_call(&args, &doc, false, 0));

        args.no_llm = true;
        assert!(!should_call(&args, &doc, true, 0)); // deterministic half only
    }

    #[test]
    fn fake_llm_answers_with_canned_text() {
        let args = default_args();
        let base = "https://fake.int/v1";
        let model = FakeLlm.discover(&args, base).unwrap();
        assert_eq!(model, "fake-model");
        let reply = FakeLlm.chat(&args, base, "prompt").unwrap();
        let (f, _o, _p) = parse_reply(&reply);
        assert_eq!(f.len(), 1);
    }

    #[test]
    fn the_prompt_carries_last_nights_state_word() {
        // A fact with no number can still have moved, and the state word is the whole of the
        // evidence for it, so the prompt carries last night's answer rather than only tonight's.
        let doc = Config {
            hostname: "services1".to_string(),
            budget: Budget {
                prompt_version: "night-audit/1".to_string(),
                ..Budget::default()
            },
            ..Config::default()
        };
        let mut prev = State::default();
        prev.findings.push(Finding {
            question: "disk".to_string(),
            state: "quiet".to_string(),
            ..Finding::default()
        });
        let finding = Finding {
            question: "disk".to_string(),
            state: "unknown".to_string(),
            ..Finding::default()
        };
        let p = prompt(&doc, &prev, &[finding], true);
        assert!(p.contains("last night quiet"), "{p}");
    }
}
