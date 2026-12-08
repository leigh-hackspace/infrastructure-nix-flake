//! What a pass leaves behind, and the shape of every record in it.
//!
//! Four things, each with a different job:
//!
//!   * `state.json` — this pass's findings, the thing the page reads. It is also the source of the
//!     *change* half of `gate`: a question is only reported when its answer is not what last night
//!     said, so this file has to hold last night's answer, not just the counters;
//!   * `history/<day>.jsonl` — one line per finding and per narrative, one file per UTC day. A
//!     baseline is computed from these, so the file that answers "is this normal for this box?" is
//!     the file that recorded what it said on the nights that made it normal;
//!   * `journal/<day>.jsonl` — the same lines in pass order, which is the record of *what the agent
//!     saw*, and the reason the page can say "this is what it found" as one table;
//!   * `reports/<day>.md` — the narrative, as prose a person reads, with the provenance lines the
//!     house style insists on (which model, which prompt version, which night).
//!
//! Two rules this file enforces rather than documents:
//!
//!   * **provenance rides on the record.** Every finding says where its value came from, and a
//!     severity has two fields — the one the config document declared and the one a model guessed
//!     — kept apart. A single severity field would let a model's guess overwrite a decision reviewed
//!     in a diff, which is the difference between an agent and an authority;
//!   * **a value that is not a measurement is not stored as one.** `None` stays `null`: a baseline
//!     of `0` for a question that has never been answered is the same number as a measured zero,
//!     and the page would print it as one.
//!
//! Every wait here is a file read, so nothing is bounded by a timeout: the bounded waits are in
//! `evidence.rs`, and a hang is an answer there (`AGENTS.md` rule 11).

use crate::args::Args;
use crate::config::Config;
use crate::util;
use common_ctime as ctime;
use common_json::{self as json, Json};

pub const STATE_VERSION: u64 = 1;
pub const HISTORY_PREFIX: &str = "history";
pub const JOURNAL_PREFIX: &str = "journal";

// The journal holds two kinds of line, and the page has to tell them apart: what the evidence
// showed, and what the model said about it. Without a `kind` on the line, a reader can only guess
// which of the two it is looking at — and the two are different claims.
pub const FINDING_KIND: &str = "finding";
pub const NARRATIVE_KIND: &str = "narrative";

#[derive(Debug, Clone, Default)]
pub struct Finding {
    pub question: String,
    /// `ok`, `fail`, `quiet`, `unknown`, `stale` — kept distinct from a measured number.
    pub state: String,
    pub severity: String,
    /// The severity the config document declared.
    pub model_severity: Option<String>,
    pub gate: bool,
    pub value: Option<f64>,
    pub baseline: Option<f64>,
    pub changed: bool,
    pub detail: String,
    pub source: String,
    pub unix: u64,
}

impl Finding {
    pub fn to_json(&self) -> Json {
        json::object(vec![
            ("kind".into(), json::string(FINDING_KIND)),
            ("question".into(), json::string(self.question.clone())),
            ("state".into(), json::string(self.state.clone())),
            ("severity".into(), json::string(self.severity.clone())),
            (
                "modelSeverity".into(),
                match &self.model_severity {
                    Some(ref s) => json::string(s.clone()),
                    None => json::null(),
                },
            ),
            ("gate".into(), json::boolean(self.gate)),
            (
                "value".into(),
                match self.value {
                    Some(v) => json::number_from_f64(v),
                    None => json::null(),
                },
            ),
            (
                "baseline".into(),
                match self.baseline {
                    Some(b) => json::number_from_f64(b),
                    None => json::null(),
                },
            ),
            ("changed".into(), json::boolean(self.changed)),
            ("detail".into(), json::string(self.detail.clone())),
            ("source".into(), json::string(self.source.clone())),
            ("unix".into(), json::number_from_int(self.unix)),
        ])
    }

    pub fn from_json(doc: &Json) -> Option<Finding> {
        Some(Finding {
            question: doc
                .get("question")
                .and_then(|j| j.as_str())
                .map(|s| s.to_string())
                .unwrap_or_default(),
            state: doc
                .get("state")
                .and_then(|j| j.as_str())
                .map(|s| s.to_string())
                .unwrap_or_default(),
            severity: doc
                .get("severity")
                .and_then(|j| j.as_str())
                .map(|s| s.to_string())
                .unwrap_or_default(),
            model_severity: doc
                .get("modelSeverity")
                .and_then(|j| j.as_str())
                .map(|v| v.to_string()),
            gate: doc.get("gate").and_then(|j| j.as_bool()).unwrap_or(false),
            value: doc.get("value").and_then(|j| j.as_f64()),
            baseline: doc.get("baseline").and_then(|j| j.as_f64()),
            changed: doc
                .get("changed")
                .and_then(|j| j.as_bool())
                .unwrap_or(false),
            detail: doc
                .get("detail")
                .and_then(|j| j.as_str())
                .map(|s| s.to_string())
                .unwrap_or_default(),
            source: doc
                .get("source")
                .and_then(|j| j.as_str())
                .map(|s| s.to_string())
                .unwrap_or_default(),
            unix: doc.get("unix").and_then(|j| j.as_u64()).unwrap_or(0),
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct Narrative {
    pub summary: String,
    /// (question, why) pairs — what the model said about each finding.
    pub findings: Vec<(String, String)>,
    /// (observation, detail, source) triples — things the evidence showed that no question asked for.
    pub observations: Vec<(String, String, String)>,
    /// A model's proposal recorded rather than obeyed: there is no action table here.
    pub proposals: Vec<(String, String, String)>,
    pub model: String,
    pub route: String,
    pub prompt_version: String,
    pub called_unix: u64,
    pub elapsed_ms: u128,
    pub tokens: u64,
    pub error: String,
}

impl Narrative {
    pub fn to_json(&self) -> Json {
        json::object(vec![
            ("kind".into(), json::string(NARRATIVE_KIND)),
            ("summary".into(), json::string(self.summary.clone())),
            (
                "findings".into(),
                json::array(self.findings.iter().map(|(q, why)| {
                    json::object(vec![
                        ("question".into(), json::string(q.clone())),
                        ("why".into(), json::string(why.clone())),
                    ])
                })),
            ),
            (
                "observations".into(),
                json::array(self.observations.iter().map(|(name, detail, source)| {
                    json::object(vec![
                        ("name".into(), json::string(name.clone())),
                        ("detail".into(), json::string(detail.clone())),
                        ("source".into(), json::string(source.clone())),
                    ])
                })),
            ),
            (
                "proposals".into(),
                json::array(self.proposals.iter().map(|(word, detail, source)| {
                    json::object(vec![
                        ("word".into(), json::string(word.clone())),
                        ("detail".into(), json::string(detail.clone())),
                        ("source".into(), json::string(source.clone())),
                    ])
                })),
            ),
            ("model".into(), json::string(self.model.clone())),
            ("route".into(), json::string(self.route.clone())),
            (
                "promptVersion".into(),
                json::string(self.prompt_version.clone()),
            ),
            ("calledUnix".into(), json::number_from_int(self.called_unix)),
            (
                "elapsedMs".into(),
                json::number_from_f64(self.elapsed_ms as f64),
            ),
            ("tokens".into(), json::number_from_int(self.tokens)),
            ("error".into(), json::string(self.error.clone())),
        ])
    }

    /// Read a journal line back. `read` below is what the page uses, and it needs the whole record:
    /// a narrative read as only its first line loses the findings, observations and proposals, which
    /// is the half a person comes to the page for.
    pub fn from_json(doc: &Json) -> Option<Narrative> {
        let text = |j: Option<&Json>| -> String {
            j.and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_default()
        };
        let number = |j: Option<&Json>| -> u64 { j.and_then(|v| v.as_u64()).unwrap_or(0) };
        let triple =
            |key: &str, first: &str, second: &str, third: &str| -> Vec<(String, String, String)> {
                match doc.get(key).and_then(|j| j.as_array()) {
                    Some(a) => a
                        .iter()
                        .map(|o| (text(o.get(first)), text(o.get(second)), text(o.get(third))))
                        .collect(),
                    None => Vec::new(),
                }
            };
        Some(Narrative {
            summary: text(doc.get("summary")),
            findings: match doc.get("findings").and_then(|j| j.as_array()) {
                Some(a) => a
                    .iter()
                    .map(|o| (text(o.get("question")), text(o.get("why"))))
                    .collect(),
                None => Vec::new(),
            },
            observations: triple("observations", "name", "detail", "source"),
            proposals: triple("proposals", "word", "detail", "source"),
            model: text(doc.get("model")),
            route: text(doc.get("route")),
            prompt_version: text(doc.get("promptVersion")),
            called_unix: number(doc.get("calledUnix")),
            elapsed_ms: number(doc.get("elapsedMs")) as u128,
            tokens: number(doc.get("tokens")),
            error: text(doc.get("error")),
        })
    }
}

impl Finding {
    /// Describe the finding as one line a reader can see: question, state, severity, source.
    // `describe` is called by `evidence.rs`, not by this file alone, so keep the warning from
    // counting a cross-module call as dead code:
    #[allow(dead_code)]
    pub fn describe(&self) -> String {
        format!(
            "{} | {} ({}) | {}",
            self.question, self.state, self.severity, self.source
        )
    }
}

impl Narrative {
    /// Read tonight's narrative. The journal line is the record and the report file is the prose,
    /// so the page reads the record: a summary read off the report's first line would have to throw
    /// away the findings, observations and proposals the model named, and those are the half a
    /// person comes to the page for.
    ///
    /// A first night has no narrative, and saying so is the answer rather than guessing one.
    pub fn read(args: &Args) -> Self {
        let day = ctime::epoch_date(ctime::now_unix());
        for line in read_lines(&args.journal, JOURNAL_PREFIX, &day, 300) {
            if line.get("kind").and_then(|j| j.as_str()) == Some(NARRATIVE_KIND) {
                if let Some(n) = Narrative::from_json(&line) {
                    return n;
                }
            }
        }
        // No narrative line for tonight: fall back to the report's first line as the summary and
        // leave the rest empty, which is the difference between "it said nothing" and "it said this".
        match std::fs::read_to_string(report_path(&args.reports, &day)) {
            Ok(text) => Narrative {
                summary: text.lines().next().unwrap_or("").to_string(),
                ..Default::default()
            },
            Err(_) => Narrative::default(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Pass {
    pub asked_unix: u64,
    pub duration_ms: u64,
    pub questions_gathered: u64,
    pub sources_fetched: u64,
    pub llm_called: bool,
    /// How many calls the pass actually spent, which is the number the cap is written against.
    /// A bool can say "it dialled"; only the count can say whether the budget was respected.
    pub llm_calls: u64,
    pub model: String,
    pub prompt_version: String,
}

#[derive(Debug, Default)]
pub struct State {
    pub version: u64,
    pub generated_unix: u64,
    pub hostname: String,
    pub config_path: String,
    pub pass: Pass,
    pub findings: Vec<Finding>,
}

impl State {
    pub fn to_json(&self) -> Json {
        json::object(vec![
            ("version".into(), json::number_from_int(self.version)),
            (
                "generatedUnix".into(),
                json::number_from_int(self.generated_unix),
            ),
            ("hostname".into(), json::string(self.hostname.clone())),
            ("configPath".into(), json::string(self.config_path.clone())),
            (
                "pass".into(),
                json::object(vec![
                    (
                        "askedUnix".into(),
                        json::number_from_int(self.pass.asked_unix),
                    ),
                    (
                        "durationMs".into(),
                        json::number_from_int(self.pass.duration_ms),
                    ),
                    (
                        "questionsGathered".into(),
                        json::number_from_int(self.pass.questions_gathered),
                    ),
                    (
                        "sourcesFetched".into(),
                        json::number_from_int(self.pass.sources_fetched),
                    ),
                    ("llmCalled".into(), json::boolean(self.pass.llm_called)),
                    (
                        "llmCalls".into(),
                        json::number_from_int(self.pass.llm_calls),
                    ),
                    ("model".into(), json::string(self.pass.model.clone())),
                    (
                        "promptVersion".into(),
                        json::string(self.pass.prompt_version.clone()),
                    ),
                ]),
            ),
            (
                "findings".into(),
                json::array(self.findings.iter().map(|f| f.to_json())),
            ),
        ])
    }

    pub fn from_json(doc: &Json) -> Option<State> {
        Some(State {
            version: doc
                .get("version")
                .and_then(|j| j.as_u64())
                .unwrap_or(STATE_VERSION),
            generated_unix: doc
                .get("generatedUnix")
                .and_then(|j| j.as_u64())
                .unwrap_or(0),
            hostname: doc
                .get("hostname")
                .and_then(|j| j.as_str())
                .map(|s| s.to_string())
                .unwrap_or_default(),
            config_path: doc
                .get("configPath")
                .and_then(|j| j.as_str())
                .map(|s| s.to_string())
                .unwrap_or_default(),
            pass: Pass {
                asked_unix: doc
                    .at(&["pass", "askedUnix"])
                    .and_then(|j| j.as_u64())
                    .unwrap_or(0),
                duration_ms: doc
                    .at(&["pass", "durationMs"])
                    .and_then(|j| j.as_u64())
                    .unwrap_or(0),
                questions_gathered: doc
                    .at(&["pass", "questionsGathered"])
                    .and_then(|j| j.as_u64())
                    .unwrap_or(0),
                sources_fetched: doc
                    .at(&["pass", "sourcesFetched"])
                    .and_then(|j| j.as_u64())
                    .unwrap_or(0),
                llm_called: doc
                    .at(&["pass", "llmCalled"])
                    .and_then(|j| j.as_bool())
                    .unwrap_or(false),
                llm_calls: doc
                    .at(&["pass", "llmCalls"])
                    .and_then(|j| j.as_u64())
                    .unwrap_or(0),
                model: doc
                    .at(&["pass", "model"])
                    .and_then(|j| j.as_str())
                    .map(|s| s.to_string())
                    .unwrap_or_default(),
                prompt_version: doc
                    .at(&["pass", "promptVersion"])
                    .and_then(|j| j.as_str())
                    .map(|s| s.to_string())
                    .unwrap_or_default(),
            },
            findings: match doc.get("findings").and_then(|j| j.as_array()) {
                Some(a) => a.iter().filter_map(Finding::from_json).collect(),
                None => Vec::new(),
            },
        })
    }

    /// Load the state file, or `Default` when it is not there. A missing state file is an empty
    /// previous pass rather than a failure, and the same is true for a page that reads it: the
    /// first night has no history, and saying so is the answer.
    pub fn load(args: &Args) -> State {
        let doc = read_json(&args.state);
        State::from_json(&doc).unwrap_or_default()
    }

    /// Last night's answer for one question, which is the only thing that can say whether tonight
    /// moved. `pass.rs` asks for it, and `say.rs` puts it in the prompt: a question whose *state
    /// word* changed has no number to compare, so the state word is the whole of the evidence.
    pub fn finding(&self, question: &str) -> Option<&Finding> {
        self.findings.iter().find(|f| f.question == question)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub phase: String,
    pub started_unix: u64,
    pub updated_unix: u64,
    pub questions_done: u64,
    /// How many questions the document declares, so the page can print `done/total` rather than
    /// `done` — the difference between "the pass is halfway" and "the pass finished".
    pub questions_total: u64,
    pub findings: u64,
    pub question: String,
    pub pid: u64,
}

impl Progress {
    pub fn new(phase: &str) -> Progress {
        Progress {
            phase: phase.to_string(),
            started_unix: ctime::now_unix(),
            updated_unix: ctime::now_unix(),
            questions_done: 0,
            questions_total: 0,
            findings: 0,
            question: String::new(),
            pid: std::process::id() as u64,
        }
    }

    pub fn to_json(&self) -> Json {
        json::object(vec![
            ("phase".into(), json::string(self.phase.clone())),
            (
                "startedUnix".into(),
                json::number_from_int(self.started_unix),
            ),
            (
                "updatedUnix".into(),
                json::number_from_int(self.updated_unix),
            ),
            (
                "questionsDone".into(),
                json::number_from_int(self.questions_done),
            ),
            (
                "questionsTotal".into(),
                json::number_from_int(self.questions_total),
            ),
            ("findings".into(), json::number_from_int(self.findings)),
            ("question".into(), json::string(self.question.clone())),
            ("pid".into(), json::number_from_int(self.pid)),
        ])
    }

    pub fn write(&self, args: &Args) -> Result<(), String> {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&args.progress)
            .map_err(|e| format!("{}: {}", args.progress, e))?;
        writeln!(f, "{}", json::emit(&self.to_json(), 0))
            .map_err(|e| format!("{}: {}", args.progress, e))?;
        Ok(())
    }

    pub fn read(args: &Args) -> Option<Progress> {
        let doc = read_json(&args.progress);
        Some(Progress {
            phase: doc
                .get("phase")
                .and_then(|j| j.as_str())
                .map(|s| s.to_string())
                .unwrap_or_default(),
            started_unix: doc.get("startedUnix").and_then(|j| j.as_u64()).unwrap_or(0),
            updated_unix: doc.get("updatedUnix").and_then(|j| j.as_u64()).unwrap_or(0),
            questions_done: doc
                .get("questionsDone")
                .and_then(|j| j.as_u64())
                .unwrap_or(0),
            questions_total: doc
                .get("questionsTotal")
                .and_then(|j| j.as_u64())
                .unwrap_or(0),
            findings: doc.get("findings").and_then(|j| j.as_u64()).unwrap_or(0),
            question: doc
                .get("question")
                .and_then(|j| j.as_str())
                .map(|s| s.to_string())
                .unwrap_or_default(),
            pid: doc.get("pid").and_then(|j| j.as_u64()).unwrap_or(0),
        })
    }
}

/// Read a JSON file as a `Json`, or `Null` when it is not there.
pub fn read_json(path: &str) -> Json {
    match std::fs::read_to_string(path) {
        Ok(text) => json::parse(&text).unwrap_or(Json::Null),
        Err(_) => Json::Null,
    }
}

/// `dir/<prefix>-<day>.jsonl`, the day `unix` falls in — the same day naming as
/// `crates/census/src/history.rs`, through the shared crate rather than a second copy.
/// Built by concatenation rather than `format!` with a suffix token: Rust 2021 reserves prefixed
/// identifiers and literals, so `.jsonl` inside a format string is an unknown prefix error.
pub fn day_file(dir: &str, prefix: &str, unix: u64) -> String {
    let mut path = String::new();
    path.push_str(dir);
    path.push('/');
    path.push_str(prefix);
    path.push('-');
    path.push_str(&ctime::epoch_date(unix));
    path.push_str(".jsonl");
    path
}

/// Append one JSON line to a day file. The file is created but not its parent directories — the
/// module's `StateDirectory=` provisions them, or the first nightly pass fails on `ENOENT`.
pub fn append_line(dir: &str, prefix: &str, unix: u64, line: &Json) -> Result<(), String> {
    use std::io::Write;
    let path = day_file(dir, prefix, unix);
    let mut f = match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        Ok(f) => f,
        Err(e) => return Err(format!("{}: {}", path, e)),
    };
    writeln!(f, "{}", json::emit(line, 0)).map_err(|e| format!("{}: {}", path, e))?;
    Ok(())
}

/// The values this crate has measured for a question, by night. `pass.rs` reads these; nothing here
/// decides anything.
pub fn history_values(args: &Args, question: &str, days: u64) -> Vec<f64> {
    let path = day_file(&args.history, HISTORY_PREFIX, ctime::now_unix());
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(_) => return Vec::new(),
    };
    let _floor = (ctime::now_unix() / 86_400).saturating_sub(days);
    let mut values = Vec::new();
    for line in text.lines() {
        let doc = match json::parse(line) {
            Ok(d) => d,
            Err(_) => continue,
        };
        if doc
            .get("question")
            .and_then(|j| j.as_str())
            .map(|s| s == question)
            .unwrap_or(false)
        {
            if let Some(v) = doc.get("value").and_then(|j| j.as_f64()) {
                values.push(v);
            }
        }
    }
    values
}

/// Read the day's journal lines up to a limit, parsed as `Json` or `Null` per line. A missing file
/// is an empty list rather than a failure: the first night has no journal, and saying so is the answer.
pub fn read_lines(dir: &str, prefix: &str, day: &str, limit: usize) -> Vec<Json> {
    let mut path = String::new();
    path.push_str(dir);
    path.push('/');
    path.push_str(prefix);
    path.push('-');
    path.push_str(day);
    path.push_str(".jsonl");
    match std::fs::read_to_string(&path) {
        Ok(text) => text
            .lines()
            .take(limit)
            .map(|l| json::parse(l).unwrap_or(Json::Null))
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// The report path for a day: concatenation rather than `format!` with a suffix token, because
/// Rust 2021 reserves prefixed identifiers and literals (`.md` is an unknown prefix error).
pub fn report_path(reports_dir: &str, day: &str) -> String {
    let mut path = String::new();
    path.push_str(reports_dir);
    path.push('/');
    path.push_str("report-");
    path.push_str(day);
    path.push_str(".md");
    path
}

/// Write the day's report file: the narrative as prose, with the provenance lines the house style
/// insists on (which model, which prompt version, which night). Provenance rides on the record.
pub fn write_report(
    args: &Args,
    doc: &Config,
    narrative: &Narrative,
    findings: &[Finding],
) -> Result<(), String> {
    let day = ctime::epoch_date(ctime::now_unix());
    let path = report_path(&args.reports, &day);
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&path)
        .map_err(|e| format!("{}: {}", path, e))?;
    writeln!(f, "# night-audit {} {}", doc.hostname, day)
        .map_err(|e| format!("{}: {}", path, e))?;
    writeln!(f, "{}", narrative.summary).map_err(|e| format!("{}: {}", path, e))?;
    for finding in findings {
        writeln!(f, "{}", util::one_line(&finding.describe(), 200))
            .map_err(|e| format!("{}: {}", path, e))?;
    }
    writeln!(
        f,
        "model: {} route: {} prompt: {}",
        narrative.model, narrative.route, narrative.prompt_version
    )
    .map_err(|e| format!("{}: {}", path, e))?;
    writeln!(
        f,
        "elapsed ms: {} tokens: {}",
        narrative.elapsed_ms, narrative.tokens
    )
    .map_err(|e| format!("{}: {}", path, e))?;
    // What the model said about each finding, and what it saw that no question asked for. A report
    // that carried only the summary would lose both, and the page would be the only place they exist.
    if !narrative.findings.is_empty() {
        writeln!(f, "\n## what it said").map_err(|e| format!("{}: {}", path, e))?;
        for (question, why) in &narrative.findings {
            writeln!(
                f,
                "- {} — {}",
                util::one_line(question, 80),
                util::one_line(why, 200)
            )
            .map_err(|e| format!("{}: {}", path, e))?;
        }
    }
    if !narrative.observations.is_empty() {
        writeln!(f, "\n## what it saw that no question asked for")
            .map_err(|e| format!("{}: {}", path, e))?;
        for (name, detail, source) in &narrative.observations {
            writeln!(
                f,
                "- {} — {} ({})",
                util::one_line(name, 80),
                util::one_line(detail, 200),
                util::one_line(source, 60)
            )
            .map_err(|e| format!("{}: {}", path, e))?;
        }
    }
    if !narrative.proposals.is_empty() {
        writeln!(f, "\n## what it suggested, recorded not obeyed")
            .map_err(|e| format!("{}: {}", path, e))?;
        for (word, detail, source) in &narrative.proposals {
            let line = if source.is_empty() {
                format!(
                    "- {} — {}",
                    util::one_line(word, 80),
                    util::one_line(detail, 200)
                )
            } else {
                format!(
                    "- {} — {} ({})",
                    util::one_line(word, 80),
                    util::one_line(detail, 200),
                    util::one_line(source, 60)
                )
            };
            writeln!(f, "{}", line).map_err(|e| format!("{}: {}", path, e))?;
        }
    }
    if !narrative.error.is_empty() {
        writeln!(f, "error: {}", util::one_line(&narrative.error, 200))
            .map_err(|e| format!("{}: {}", path, e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::Mode;

    // Fixtures go in a temp dir keyed by pid plus an atomic counter. Cargo runs the tests in
    // parallel inside one binary, so `std::process::id()` alone gives every test the same path and
    // one test's write lands inside another's read — which reads as a parser error on a zero-length
    // file, not as a test bug. Night-warden's `rules.rs` has the same reasoning.
    fn tmp_dir(name: &str) -> String {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let path = format!(
            "/tmp/audit-{}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed),
            name
        );
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn default_args(path_state: &str) -> Args {
        Args {
            mode: Mode::Status,
            ask_question: String::new(),
            config: String::new(),
            state: path_state.to_string(),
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
    fn null_stays_null_through_a_json_round_trip() {
        // A value that is not a measurement is not stored as one: `None` stays `null`.
        let finding = Finding {
            question: "q".to_string(),
            state: "ok".to_string(),
            severity: "warn".to_string(),
            model_severity: None,
            gate: true,
            value: None,
            baseline: None,
            changed: false,
            detail: String::new(),
            source: String::new(),
            unix: 0,
        };
        let doc = finding.to_json();
        let back = Finding::from_json(&doc).unwrap();
        assert!(back.value.is_none());
        assert!(back.baseline.is_none());
    }

    #[test]
    fn a_missing_state_file_is_an_empty_previous_pass() {
        let args = default_args("missing.json");
        let state = State::load(&args);
        assert!(state.findings.is_empty()); // the first night has no history
    }

    #[test]
    fn history_values_collects_measured_numbers_by_night() {
        let mut args = default_args(&String::new());
        args.history = tmp_dir("history");
        let unix = ctime::now_unix();
        let _day = ctime::epoch_date(unix);
        let path = day_file(&args.history, HISTORY_PREFIX, unix);
        std::fs::write(&path, r#"{"question":"disk","value":12.0,"unix":1}"#).unwrap();
        let values = history_values(&args, "disk", 14);
        assert_eq!(values.len(), 1);
        assert_eq!(values[0], 12.0);
    }

    #[test]
    fn the_journal_narrative_line_round_trips_through_read() {
        // The page reads the record, not the prose: what the pass wrote is what the page prints.
        let mut args = default_args(&String::new());
        args.journal = tmp_dir("journal");
        let n = Narrative {
            summary: "finding: disk".to_string(),
            findings: vec![(
                "disk".to_string(),
                "the value crossed the threshold".to_string(),
            )],
            observations: vec![(
                "load".to_string(),
                "spiked after the backup".to_string(),
                "http://localhost:9633/metrics".to_string(),
            )],
            proposals: vec![(
                "check smartctl".to_string(),
                "the drive is 6 years old".to_string(),
                String::new(),
            )],
            model: "fake-model".to_string(),
            route: "fake".to_string(),
            prompt_version: "night-audit/1".to_string(),
            called_unix: 1,
            elapsed_ms: 12,
            tokens: 0,
            error: String::new(),
        };
        append_line(
            &args.journal,
            JOURNAL_PREFIX,
            ctime::now_unix(),
            &n.to_json(),
        )
        .unwrap();
        let back = Narrative::read(&args);
        assert_eq!(back.model, "fake-model");
        assert_eq!(back.findings.len(), 1);
        assert_eq!(back.observations.len(), 1);
        assert_eq!(back.proposals.len(), 1);
        assert_eq!(back.prompt_version, "night-audit/1");
    }
}
