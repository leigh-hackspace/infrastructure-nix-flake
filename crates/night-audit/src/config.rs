//! The config document the module renders, and the shape every reader dispatches on.
//!
//! One JSON file, read by `import`-less consumers: the module renders it into a store path
//! (`pkgs.writeText`) and hands it to `--config`, so nothing here is told a number and nothing
//! here decides a bound. The document holds the route order and the base URLs verbatim from
//! `common/llm-endpoints.nix`, the evidence URLs and questions declared by the module, and the
//! budget. A hand-written model id would be a fact this crate cannot prove (`docs/pi-agent-models.md`);
//! the model is what `GET {base}/models` says at run time.

use crate::args::Args;
use common_json::{self as json, Json};

/// One question: the fact to gather, where to gather it from, and the bound it answers under.
#[derive(Debug, Clone, Default)]
pub struct Question {
    pub id: String,
    /// `http`, `https`, `file` or `self` — the scheme the reader dispatches on (`evidence.rs`).
    pub scheme: String,
    pub url: String,
    /// The series to read out of an exposition body. Empty means the body *is* the fact: a page that
    /// answers with one number (`/health` counters, a status API) needs no series name.
    pub metric: String,
    /// The labels the table declared for the row. Matching is a subset test (`common-rs/prom`), so a
    /// series that arrives with labels the row did not name is still the same fact.
    pub labels: std::collections::BTreeMap<String, String>,
    pub severity: String,
    /// Whether this question reports only when its answer moved (`gate = true`), or every night.
    pub gate: bool,
    /// The comparison the fact is judged by: `lt`, `eq`, `gt`.
    pub cmp: String,
    pub threshold: f64,
    pub note: String,
}

/// The budget the module declares, not one this crate invented.
#[derive(Debug, Clone, Default)]
pub struct Budget {
    pub max_llm_calls: u64,
    pub max_tokens: u64,
    pub prompt_version: String,
    pub llm_timeout_s: u64,
    pub http_timeout_s: u64,
}

// The shapes the reader has a case for. A row outside them is refused here rather than answered as
// `unknown` at 3 a.m.: `evidence.rs` dispatches on exactly these, and a scheme it has no arm for is a
// row that answers `unknown` forever — the failure `common/check-warden-rules.nix` refuses for the
// warden, caught on the other side of the boundary.
const SCHEMES: [&str; 4] = ["http", "https", "file", "self"];
const CMPS: [&str; 3] = ["lt", "eq", "gt"];
const SEVERITIES: [&str; 5] = ["info", "note", "warn", "error", "critical"];

// The whole document. `load` refuses a malformed field rather than guessing a default, which is
// the shape `crates/pi-agent-sync/src/config.rs` established: absent → default, malformed → refuse
// the file, listing every finding.
#[derive(Debug, Clone, Default)]
pub struct Config {
    pub version: u64,
    pub hostname: String,
    /// The route order from `common/llm-endpoints.nix`, verbatim — no model id here.
    pub agent_order: Vec<String>,
    /// One base URL per row in `agent_order`, also verbatim.
    pub bases: Vec<String>,
    /// The qualified `<box>/<pack>` **menu key** the pass asks the hub for, from
    /// `common/llm-plans.nix`'s `order` — a guarded row, never a copied model id
    /// (`common/night-audit-questions.nix`'s `model` states why, and
    /// `common/check-audit-questions.nix` refuses a key the menu does not have).
    ///
    /// Absent is an empty string and **not** a load finding: the deterministic half — gather,
    /// compare, baseline, gate — needs no model, and `load` refusing the whole document over a
    /// field only the call path reads would make the two halves inseparable (`README.md`: "the
    /// contract is what makes the two halves separable"). The call path is where an empty key is
    /// refused, as an error on the narrative rather than a dead pass: `pass.rs` will not send a
    /// body the hub cannot route, because dialling the hub with no `model` lets *it* pick the card
    /// — the lottery this field exists to end.
    pub model: String,
    pub questions: Vec<Question>,
    pub budget: Budget,
}

impl Config {
    /// Load the config document from a path, refusing malformed fields rather than guessing defaults.
    pub fn load(args: &Args) -> Result<Config, String> {
        let text = std::fs::read_to_string(&args.config)
            .map_err(|e| format!("cannot read {} : {}", args.config, e))?;
        let doc = json::parse(&text).map_err(|e| format!("{} is not JSON: {}", args.config, e))?;
        let mut findings = Vec::new();

        let version = match doc.get("version").and_then(|j| j.as_u64()) {
            Some(v) => v,
            None => {
                findings.push("version: absent".to_string());
                1
            }
        };
        let hostname = match doc.get("hostname").and_then(|j| j.as_str()) {
            Some(s) => s.to_string(),
            None => {
                findings.push("hostname: absent".to_string());
                String::new()
            }
        };
        let agent_order = match doc.get("agentOrder").and_then(|j| j.as_array()) {
            Some(a) => a
                .iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.to_string())
                .collect(),
            None => {
                findings.push("agentOrder: absent".to_string());
                Vec::new()
            }
        };
        let bases = match doc.get("bases").and_then(|j| j.as_array()) {
            Some(a) => a
                .iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.to_string())
                .collect(),
            None => {
                findings.push("bases: absent".to_string());
                Vec::new()
            }
        };
        let model = doc
            .get("model")
            .and_then(|j| j.as_str())
            .map(|s| s.to_string())
            .unwrap_or_default();
        let questions = match doc.get("questions").and_then(|j| j.as_array()) {
            Some(a) => {
                let mut rows = Vec::new();
                for (i, v) in a.iter().enumerate() {
                    let q = Question {
                        id: v
                            .get("id")
                            .and_then(|j| j.as_str())
                            .map(|s| s.to_string())
                            .unwrap_or_default(),
                        scheme: v
                            .get("scheme")
                            .and_then(|j| j.as_str())
                            .map(|s| s.to_string())
                            .unwrap_or_default(),
                        url: v
                            .get("url")
                            .and_then(|j| j.as_str())
                            .map(|s| s.to_string())
                            .unwrap_or_default(),
                        metric: v
                            .get("metric")
                            .and_then(|j| j.as_str())
                            .map(|s| s.to_string())
                            .unwrap_or_default(),
                        labels: match v.get("labels").and_then(|j| j.as_object()) {
                            Some(o) => o
                                .iter()
                                .map(|(k, val)| (k.clone(), val.as_str().unwrap_or("").to_string()))
                                .collect(),
                            None => std::collections::BTreeMap::new(),
                        },
                        severity: v
                            .get("severity")
                            .and_then(|j| j.as_str())
                            .map(|s| s.to_string())
                            .unwrap_or_default(),
                        gate: v.get("gate").and_then(|j| j.as_bool()).unwrap_or(false),
                        cmp: v
                            .get("cmp")
                            .and_then(|j| j.as_str())
                            .map(|s| s.to_string())
                            .unwrap_or_default(),
                        threshold: v.get("threshold").and_then(|j| j.as_f64()).unwrap_or(0.0),
                        note: v
                            .get("note")
                            .and_then(|j| j.as_str())
                            .map(|s| s.to_string())
                            .unwrap_or_default(),
                    };
                    // Every finding names the row by position: a table with forty rows and a complaint that
                    // says only "cmp" cannot be fixed by the person reading the error.
                    if q.id.is_empty() {
                        findings.push(format!("questions[{i}].id: empty"));
                    } else if rows.iter().any(|p: &Question| p.id == q.id) {
                        // `store.rs`'s `State::finding` answers a question by id, so a repeated id makes the
                        // change rule read the wrong night.
                        findings.push(format!("questions[{i}].id: {} is already a row", q.id));
                    }
                    // A label with no series is a label nothing can match, and a `metric` on a row the
                    // reader reads as a file or as itself is a field that can never be applied.
                    if !q.labels.is_empty() && q.metric.is_empty() {
                        findings.push(format!("questions[{i}].labels: declared with no metric, so nothing can match them"));
                    }
                    if !q.metric.is_empty() && q.scheme != "http" {
                        findings.push(format!("questions[{i}].metric: a {scheme} row is read as a body, not as an exposition", scheme = q.scheme));
                    }
                    if !SCHEMES.contains(&q.scheme.as_str()) {
                        findings.push(format!(
                            "questions[{i}].scheme: {} has no case in `evidence.rs`",
                            q.scheme
                        ));
                    }
                    if !CMPS.contains(&q.cmp.as_str()) {
                        findings.push(format!(
                            "questions[{i}].cmp: {} is not one of lt/eq/gt",
                            q.cmp
                        ));
                    }
                    if !SEVERITIES.contains(&q.severity.as_str()) {
                        findings.push(format!(
                            "questions[{i}].severity: {} is not in the table's list",
                            q.severity
                        ));
                    }
                    // A row with no source can only answer about itself, and only one scheme is about the
                    // crate: every other row has to name where the fact lives.
                    if q.url.is_empty() && q.scheme != "self" {
                        findings.push(format!(
                            "questions[{i}].url: empty, so this row can only answer `unknown`"
                        ));
                    }
                    rows.push(q);
                }
                rows
            }
            None => {
                findings.push("questions: absent".to_string());
                Vec::new()
            }
        };
        let budget = match doc.get("budget").and_then(|j| j.as_object()) {
            Some(o) => Budget {
                max_llm_calls: o.get("maxLlmCalls").and_then(|j| j.as_u64()).unwrap_or(1),
                max_tokens: o.get("maxTokens").and_then(|j| j.as_u64()).unwrap_or(3000),
                prompt_version: o
                    .get("promptVersion")
                    .and_then(|j| j.as_str())
                    .map(|s| s.to_string())
                    .unwrap_or_default(),
                llm_timeout_s: o.get("llmTimeoutS").and_then(|j| j.as_u64()).unwrap_or(15),
                http_timeout_s: o.get("httpTimeoutS").and_then(|j| j.as_u64()).unwrap_or(3),
            },
            None => {
                findings.push("budget: absent".to_string());
                Budget {
                    max_llm_calls: 1,
                    max_tokens: 3000,
                    prompt_version: String::new(),
                    llm_timeout_s: 15,
                    http_timeout_s: 3,
                }
            }
        };

        if !findings.is_empty() {
            return Err(format!(
                "{} is malformed, refusing the document:\n{}",
                args.config,
                findings.join("\n  ")
            ));
        }

        Ok(Config {
            version,
            hostname,
            agent_order,
            bases,
            model,
            questions,
            budget,
        })
    }
}

impl Config {
    /// Find one question by id, or `None` when the document has no such row. A missing question is
    /// an answer rather than a crash (`--ask` says so instead of guessing).
    pub fn find_question(&self, id: &str) -> Option<&Question> {
        self.questions.iter().find(|q| q.id == id)
    }
}

impl Config {
    pub fn to_json(&self) -> Json {
        json::object(vec![
            ("version".into(), json::number_from_int(self.version)),
            ("hostname".into(), json::string(self.hostname.clone())),
            (
                "agentOrder".into(),
                json::string_array(self.agent_order.iter().cloned()),
            ),
            (
                "bases".into(),
                json::string_array(self.bases.iter().cloned()),
            ),
            ("model".into(), json::string(self.model.clone())),
            (
                "questions".into(),
                json::array(self.questions.iter().map(|q| {
                    json::object(vec![
                        ("id".into(), json::string(q.id.clone())),
                        ("scheme".into(), json::string(q.scheme.clone())),
                        ("url".into(), json::string(q.url.clone())),
                        ("metric".into(), json::string(q.metric.clone())),
                        (
                            "labels".into(),
                            json::object(
                                q.labels
                                    .iter()
                                    .map(|(k, v)| (k.clone(), json::string(v.clone()))),
                            ),
                        ),
                        ("severity".into(), json::string(q.severity.clone())),
                        ("gate".into(), json::boolean(q.gate)),
                        ("cmp".into(), json::string(q.cmp.clone())),
                        ("threshold".into(), json::number_from_f64(q.threshold)),
                        ("note".into(), json::string(q.note.clone())),
                    ])
                })),
            ),
            (
                "budget".into(),
                json::object(vec![
                    (
                        "maxLlmCalls".into(),
                        json::number_from_int(self.budget.max_llm_calls),
                    ),
                    (
                        "maxTokens".into(),
                        json::number_from_int(self.budget.max_tokens),
                    ),
                    (
                        "promptVersion".into(),
                        json::string(self.budget.prompt_version.clone()),
                    ),
                    (
                        "llmTimeoutS".into(),
                        json::number_from_int(self.budget.llm_timeout_s),
                    ),
                    (
                        "httpTimeoutS".into(),
                        json::number_from_int(self.budget.http_timeout_s),
                    ),
                ]),
            ),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::Mode;

    // A path per test. Cargo runs the tests in parallel inside one binary, so a fixture named
    // `config.json` in the crate directory is the same file for every test and one test's write lands
    // inside another's read — which surfaces as a parser error on a half-written file, not as a test
    // bug. Night-warden's `rules.rs` has the same reasoning.
    fn fixture() -> String {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        format!(
            "/tmp/audit-config-{}-{}.json",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        )
    }

    fn default_args(path: &str) -> Args {
        Args {
            mode: Mode::Config,
            ask_question: String::new(),
            config: path.to_string(),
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
    fn a_malformed_document_is_refused_with_every_finding() {
        // Refused rather than guessed: this document is valid JSON and incomplete, so the parser is
        // happy and `Config::load` is what refuses it — listing every field it did not find, not
        // filling them in with defaults it invented.
        let text = "{\"version\":1,\"hostname\":\"services1\"}".to_string();
        let path = fixture();
        std::fs::write(&path, text.as_str()).unwrap();
        let args = default_args(&path);
        let err = Config::load(&args).unwrap_err();
        assert!(err.contains("agentOrder"), "{err}");
        assert!(err.contains("questions"), "{err}");
        assert!(err.contains("budget"), "{err}");
    }

    #[test]
    fn a_complete_document_loads_with_defaults_for_absent_fields() {
        let text = "{\"version\":1,\"hostname\":\"services1\",\"agentOrder\":[\"llm-hub\"],\"bases\":[\"https://llm.int.leighhack.org/v1\"],\"model\":\"services2/qwen4-35b-a3b-balanced\",\"questions\":[{\"id\":\"q\",\"scheme\":\"http\",\"url\":\"http://localhost:9100/metrics\",\"severity\":\"warn\",\"gate\":true,\"cmp\":\"lt\",\"threshold\":24.0,\"note\":\"\"}],\"budget\":{\"maxLlmCalls\":1,\"maxTokens\":3000,\"promptVersion\":\"night-audit/1\",\"llmTimeoutS\":15,\"httpTimeoutS\":3}}\n".to_string();
        let path = fixture();
        std::fs::write(&path, text.as_str()).unwrap();
        let args = default_args(&path);
        let doc = Config::load(&args).unwrap();
        assert_eq!(doc.agent_order, vec!["llm-hub".to_string()]);
        // The declared menu key round-trips: the pass asks the hub for exactly this.
        assert_eq!(doc.model, "services2/qwen4-35b-a3b-balanced");
        assert_eq!(doc.budget.prompt_version, "night-audit/1");
    }

    #[test]
    fn a_row_outside_the_readers_shape_is_refused_by_name() {
        // Not defaults and not a guess: a `cmp` the reader has no case for, a scheme with no arm, a row
        // with no source, a severity the table never declared and a repeated id are each refused, and
        // each finding names the row by position.
        let text = "{\"version\":1,\"hostname\":\"services1\",\"agentOrder\":[],\"bases\":[],\"model\":\"\",\"questions\":[{\"id\":\"q\",\"scheme\":\"gopher\",\"url\":\"\",\"severity\":\"warn\",\"gate\":true,\"cmp\":\"ne\",\"threshold\":1.0,\"note\":\"\"},{\"id\":\"q\",\"scheme\":\"http\",\"url\":\"http://localhost:9100/metrics\",\"severity\":\"purple\",\"gate\":true,\"cmp\":\"lt\",\"threshold\":1.0,\"note\":\"\"}],\"budget\":{\"maxLlmCalls\":1,\"maxTokens\":3000,\"promptVersion\":\"night-audit/1\",\"llmTimeoutS\":15,\"httpTimeoutS\":3}}";
        let path = fixture();
        std::fs::write(&path, text).unwrap();
        let args = default_args(&path);
        let err = Config::load(&args).unwrap_err();
        assert!(err.contains("questions[0].scheme: gopher"), "{err}");
        assert!(err.contains("questions[0].cmp: ne"), "{err}");
        assert!(err.contains("questions[0].url: empty"), "{err}");
        assert!(err.contains("questions[1].id: q is already a row"), "{err}");
        assert!(err.contains("questions[1].severity: purple"), "{err}");
    }

    #[test]
    fn find_question_returns_none_for_a_missing_id() {
        let doc = Config {
            version: 1,
            hostname: String::new(),
            agent_order: Vec::new(),
            bases: Vec::new(),
            model: String::new(),
            questions: vec![Question {
                id: "disk".to_string(),
                scheme: "http".to_string(),
                url: String::new(),
                metric: String::new(),
                labels: std::collections::BTreeMap::new(),
                severity: "warn".to_string(),
                gate: true,
                cmp: "lt".to_string(),
                threshold: 0.0,
                note: String::new(),
            }],
            budget: Budget {
                max_llm_calls: 1,
                max_tokens: 3000,
                prompt_version: String::new(),
                llm_timeout_s: 15,
                http_timeout_s: 3,
            },
        };
        assert!(doc.find_question("disk").is_some());
        assert!(doc.find_question("missing").is_none());
    }
}
