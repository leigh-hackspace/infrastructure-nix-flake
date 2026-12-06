//! What a pass leaves behind, and the shape of every record in it.
//!
//! Four things, each with a different job:
//!
//!   * `state.json` — this pass's findings, the thing the page reads. It is also the source
//!     of the *change* half of `gate`: a rule is only reported when its answer is not what
//!     last night said, so this file has to hold last night's answer, not just the
//!     counters;
//!   * `history/<day>.jsonl` — one line per finding, per action and per narrative, one file
//!     per UTC day. A baseline is computed from these, so the file that answers "is this
//!     normal for this box?" is the file that recorded what it said on the nights that made
//!     it normal;
//!   * `journal/<day>.jsonl` — the same lines in pass order, which is the record of *what
//!     the agent did*, and the reason the page can say "this is what it decided, and this is
//!     what it actually did" as two tables rather than one;
//!   * `reports/<day>.md` — the narrative, as prose a person reads, with the provenance
//!     lines the house style insists on (which model, which prompt version, which night).
//!
//! Two rules this file enforces rather than documents:
//!
//!   * **provenance rides on the record.** Every finding says where its value came from, and
//!     a severity has two fields — the one the rule table declared and the one a model
//!     guessed — kept apart. A single severity field would let a model's guess overwrite a
//!     decision reviewed in a diff, which is the difference between an agent and an
//!     authority;
//!   * **a value that is not a measurement is not stored as one.** `None` stays `null`: a
//!     baseline of `0` for a rule that has never been answered is the same number as a
//!     measured zero, and the page would print it as one.
//!
//! Every wait here is a file read, so nothing is bounded by a timeout: the bounded waits are
//! in `ask.rs`, and a hang is an answer there (AGENTS.md rule 11).

use crate::args::Args;
use crate::rules::Rows;
use crate::util;
use common_ctime as ctime;
use common_json::{self as json, Json};
use std::collections::BTreeMap;

pub const STATE_VERSION: u64 = 1;
pub const HISTORY_PREFIX: &str = "history";
pub const JOURNAL_PREFIX: &str = "journal";

#[derive(Debug, Clone)]
pub struct Finding {
    pub rule: String,
    pub family: String,
    pub subject: String,
    /// `ok`, `fail`, `quiet`, `unknown` — census's three states plus the one the router's
    /// own Servers tab uses for a box that holds an address and has said nothing.
    pub state: String,
    /// The severity the rule table declared.
    pub severity: String,
    /// The severity a model suggested, kept apart. `None` is not `info`: it is "no model
    /// said anything about this row".
    pub model_severity: Option<String>,
    pub gate: bool,
    pub value: Option<f64>,
    pub baseline: Option<f64>,
    pub drift: bool,
    pub changed: bool,
    pub detail: String,
    pub source: String,
    pub action: String,
    pub unix: u64,
}

#[derive(Debug, Clone)]
pub struct ActionRecord {
    pub id: String,
    pub tier: String,
    pub target: String,
    pub rule: String,
    /// `rule` (the flake's row said so) or `model` (a model proposed it and the table
    /// allowed it). The two are not the same authority and the page shows them apart.
    pub asked_by: String,
    pub outcome: String,
    pub reason: String,
    pub before: String,
    pub after: String,
    pub unix: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Narrative {
    pub summary: String,
    pub findings: Vec<(String, String)>,
    pub observations: Vec<(String, String, String)>,
    /// A model's proposal that the table did not allow, recorded rather than obeyed.
    pub proposals: Vec<(String, String, String)>,
    pub model: String,
    pub route: String,
    pub prompt_version: String,
    pub called_unix: u64,
    pub elapsed_ms: u128,
    pub tokens: u64,
    pub error: String,
}

#[derive(Debug, Clone, Default)]
pub struct Pass {
    pub asked_unix: u64,
    pub duration_ms: u64,
    pub rules_asked: u64,
    pub sources_fetched: u64,
    pub actions_taken: u64,
    pub llm_called: bool,
    pub model: String,
    pub prompt_version: String,
}

#[derive(Debug, Default)]
pub struct State {
    pub version: u64,
    pub generated_unix: u64,
    pub hostname: String,
    pub rows_path: String,
    pub pass: Pass,
    pub findings: Vec<Finding>,
}

#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub phase: String,
    pub started_unix: u64,
    pub updated_unix: u64,
    pub rules_done: u64,
    /// How many rules the table declares, so the page can print `done/total` rather than
    /// `done` — the difference between "the pass is halfway" and "the pass finished".
    pub rules_total: u64,
    pub findings: u64,
    pub actions: u64,
    pub rule: String,
    pub pid: u64,
}

impl Progress {
    pub fn new(phase: &str) -> Progress {
        Progress {
            phase: phase.to_string(),
            started_unix: ctime::now_unix(),
            updated_unix: ctime::now_unix(),
            pid: std::process::id() as u64,
            ..Progress::default()
        }
    }

    pub fn touch(&mut self, phase: &str, rule: &str) {
        self.phase = phase.to_string();
        self.rule = rule.to_string();
        self.updated_unix = ctime::now_unix();
    }

    pub fn to_json(&self) -> Json {
        json::object(vec![
            ("phase".into(), json::string(self.phase.clone())),
            ("startedUnix".into(), json::number_from_int(self.started_unix)),
            ("updatedUnix".into(), json::number_from_int(self.updated_unix)),
            ("rulesDone".into(), json::number_from_int(self.rules_done)),
            ("rulesTotal".into(), json::number_from_int(self.rules_total)),
            ("findings".into(), json::number_from_int(self.findings)),
            ("actions".into(), json::number_from_int(self.actions)),
            ("rule".into(), json::string(self.rule.clone())),
            ("pid".into(), json::number_from_int(self.pid)),
            ("ageS".into(), json::number_from_int(self.updated_unix - self.started_unix)),
        ])
    }

    /// Written at every phase boundary, so the page's first panel is a fact rather than an
    /// inference. A pass that died leaves the last phase it reached, which is the most useful
    /// thing a page can say about a pass that died.
    pub fn write(&self, args: &Args) {
        let text = json::emit(&self.to_json(), 2);
        if let Err(e) = std::fs::write(&args.progress, text) {
            eprintln!("cannot write {}: {e}", args.progress);
        }
    }

    pub fn read(args: &Args) -> Option<Progress> {
        let text = std::fs::read_to_string(&args.progress).ok()?;
        let doc = json::parse(&text).ok()?;
        Some(Progress {
            phase: s(&doc, "phase"),
            started_unix: n(&doc, "startedUnix").unwrap_or(0),
            updated_unix: n(&doc, "updatedUnix").unwrap_or(0),
            rules_done: n(&doc, "rulesDone").unwrap_or(0),
            rules_total: n(&doc, "rulesTotal").unwrap_or(0),
            findings: n(&doc, "findings").unwrap_or(0),
            actions: n(&doc, "actions").unwrap_or(0),
            rule: s(&doc, "rule"),
            pid: n(&doc, "pid").unwrap_or(0),
        })
    }
}

impl Finding {
    /// Whether the rule reports every night or only when its answer moves. A page that says
    /// "100 ok" without saying which rules were change-only is a page that hides the rules
    /// that are quiet by design.
    pub fn gate_text(&self) -> String {
        if self.gate { "change-only".to_string() } else { "every night".to_string() }
    }

    pub fn to_json(&self) -> Json {
        json::object(vec![
            ("rule".into(), json::string(self.rule.clone())),
            ("family".into(), json::string(self.family.clone())),
            ("subject".into(), json::string(self.subject.clone())),
            ("state".into(), json::string(self.state.clone())),
            ("severity".into(), json::string(self.severity.clone())),
            (
                "modelSeverity".into(),
                match &self.model_severity {
                    Some(s) => json::string(s.clone()),
                    None => json::null(),
                },
            ),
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
                    Some(v) => json::number_from_f64(v),
                    None => json::null(),
                },
            ),
            ("gate".into(), json::boolean(self.gate)),
            ("drift".into(), json::boolean(self.drift)),
            ("changed".into(), json::boolean(self.changed)),
            ("detail".into(), json::string(self.detail.clone())),
            ("source".into(), json::string(self.source.clone())),
            ("action".into(), json::string(self.action.clone())),
            ("unix".into(), json::number_from_int(self.unix)),
        ])
    }

    pub fn from_json(doc: &Json) -> Option<Finding> {
        Some(Finding {
            rule: s(doc, "rule"),
            family: s(doc, "family"),
            subject: s(doc, "subject"),
            state: s(doc, "state"),
            severity: s(doc, "severity"),
            model_severity: doc.get("modelSeverity").and_then(|j| j.as_str()).map(|v| v.to_string()),
            value: doc.get("value").and_then(|j| j.as_f64()),
            baseline: doc.get("baseline").and_then(|j| j.as_f64()),
            gate: doc.get("gate").and_then(|j| j.as_bool()).unwrap_or(false),
            drift: doc.get("drift").and_then(|j| j.as_bool()).unwrap_or(false),
            changed: doc.get("changed").and_then(|j| j.as_bool()).unwrap_or(false),
            detail: s(doc, "detail"),
            source: s(doc, "source"),
            action: s(doc, "action"),
            unix: n(doc, "unix").unwrap_or(0),
        })
    }
}

impl ActionRecord {
    pub fn to_json(&self) -> Json {
        json::object(vec![
            ("id".into(), json::string(self.id.clone())),
            ("tier".into(), json::string(self.tier.clone())),
            ("target".into(), json::string(self.target.clone())),
            ("rule".into(), json::string(self.rule.clone())),
            ("askedBy".into(), json::string(self.asked_by.clone())),
            ("outcome".into(), json::string(self.outcome.clone())),
            ("reason".into(), json::string(self.reason.clone())),
            ("before".into(), json::string(self.before.clone())),
            ("after".into(), json::string(self.after.clone())),
            ("unix".into(), json::number_from_int(self.unix)),
        ])
    }
}

impl Narrative {
    pub fn to_json(&self) -> Json {
        json::object(vec![
            ("summary".into(), json::string(self.summary.clone())),
            (
                "findings".into(),
                json::array(
                    self.findings.iter().map(|(rule, why)| json::object(vec![
                        ("rule".into(), json::string(rule.clone())),
                        ("why".into(), json::string(why.clone())),
                    ])),
                ),
            ),
            (
                "observations".into(),
                json::array(self.observations.iter().map(|(rule, text, sev)| json::object(vec![
                    ("rule".into(), json::string(rule.clone())),
                    ("text".into(), json::string(text.clone())),
                    ("severity".into(), json::string(sev.clone())),
                ]))),
            ),
            (
                "proposals".into(),
                json::array(self.proposals.iter().map(|(rule, action, why)| json::object(vec![
                    ("rule".into(), json::string(rule.clone())),
                    ("action".into(), json::string(action.clone())),
                    ("why".into(), json::string(why.clone())),
                    ("approved".into(), json::boolean(false)),
                ]))),
            ),
            ("model".into(), json::string(self.model.clone())),
            ("route".into(), json::string(self.route.clone())),
            ("promptVersion".into(), json::string(self.prompt_version.clone())),
            ("calledUnix".into(), json::number_from_int(self.called_unix)),
            ("elapsedMs".into(), json::number_from_int(self.elapsed_ms as u64)),
            ("tokens".into(), json::number_from_int(self.tokens)),
            ("error".into(), json::string(self.error.clone())),
        ])
    }

    /// The last pass's narrative, from the state file, so the page's headline and provenance panel
    /// read the same record the pass wrote — including `model: none` and `prompt_version: no model`
    /// when the change gate kept the model out. A missing file is an empty narrative, which the page
    /// shows as "no pass has run yet" rather than a blank headline.
    pub fn read(args: &Args) -> Narrative {
        let doc = read_json(&narrative_path(args));
        let triple = |j: &Json| -> (String, String, String) {
            let r = s(j, "rule");
            let t = if j.get("why").is_some() { s(j, "why") } else { s(j, "text") };
            let sev = s(j, "severity");
            (r, t, sev)
        };
        let list = |key: &str, f: fn(&Json) -> (String, String)| -> Vec<(String, String)> { doc.get(key).and_then(|j| j.as_array()).map(|a| a.iter().map(f).collect()).unwrap_or_default() };
        let list3 = |key: &str, f: fn(&Json) -> (String, String, String)| -> Vec<(String, String, String)> { doc.get(key).and_then(|j| j.as_array()).map(|a| a.iter().map(f).collect()).unwrap_or_default() };
        Narrative {
            summary: s(&doc, "summary"),
            findings: list("findings", |j| pair(j, "rule", "why")),
            observations: list3("observations", triple),
            proposals: list3("proposals", triple),
            model: s(&doc, "model"),
            route: s(&doc, "route"),
            prompt_version: s(&doc, "promptVersion"),
            called_unix: n(&doc, "calledUnix").unwrap_or(0),
            elapsed_ms: n(&doc, "elapsedMs").unwrap_or(0) as u128,
            tokens: n(&doc, "tokens").unwrap_or(0),
            error: s(&doc, "error"),
        }
    }
}

impl State {
    /// Load last pass's findings. A missing file is an empty state, not an error: the first
    /// night has no previous pass, and a pass that cannot report because it cannot remember
    /// is the wrong way round.
    pub fn load(args: &Args) -> State {
        match std::fs::read_to_string(&args.state) {
            Ok(t) => match json::parse(&t) {
                Ok(d) => State::from_json(&d),
                Err(_) => State::default(),
            },
            Err(_) => State::default(),
        }
    }

    /// A `Json` already in hand, as a `State`. `load` is this over a file; the page and the MCP
    /// server read the same file through `read_json` and need the same parse, because `counts` and
    /// `severities` are `State` methods and the alternative is a second, looser parse of the same
    /// document that could disagree with the pass's own about what a finding's severity is.
    pub fn from_json(doc: &Json) -> State {
        let version = doc.get("version").and_then(|j| j.as_u64()).unwrap_or(0);
        if version > STATE_VERSION {
            return State::default();
        }
        let findings = doc
            .get("findings")
            .and_then(|j| j.as_array())
            .map(|a| a.iter().filter_map(Finding::from_json).collect())
            .unwrap_or_default();
        State {
            version,
            generated_unix: doc.get("generatedUnix").and_then(|j| j.as_u64()).unwrap_or(0),
            hostname: doc.get("hostname").and_then(|j| j.as_str()).unwrap_or_default().to_string(),
            rows_path: doc.get("rowsPath").and_then(|j| j.as_str()).unwrap_or_default().to_string(),
            pass: Pass {
                asked_unix: doc.at(&["pass", "askedUnix"]).and_then(|j| j.as_u64()).unwrap_or(0),
                duration_ms: doc.at(&["pass", "durationMs"]).and_then(|j| j.as_u64()).unwrap_or(0),
                rules_asked: doc.at(&["pass", "rulesAsked"]).and_then(|j| j.as_u64()).unwrap_or(0),
                sources_fetched: doc.at(&["pass", "sourcesFetched"]).and_then(|j| j.as_u64()).unwrap_or(0),
                actions_taken: doc.at(&["pass", "actionsTaken"]).and_then(|j| j.as_u64()).unwrap_or(0),
                llm_called: doc.at(&["pass", "llmCalled"]).and_then(|j| j.as_bool()).unwrap_or(false),
                model: doc.at(&["pass", "model"]).and_then(|j| j.as_str()).unwrap_or_default().to_string(),
                prompt_version: doc.at(&["pass", "promptVersion"]).and_then(|j| j.as_str()).unwrap_or_default().to_string(),
            },
            findings,
        }
    }

    pub fn counts(&self) -> BTreeMap<String, u64> {
        let mut c = BTreeMap::new();
        for f in &self.findings {
            *c.entry(f.state.clone()).or_insert(0) += 1;
            *c.entry(format!("sev:{}", f.severity)).or_insert(0) += 1;
        }
        c
    }

    /// The count by severity alone. `counts` folds both axes into one map with a `sev:` prefix
    /// because it is a state file's summary; a scrape wants one label per series, so this is the
    /// same walk without the prefix — the two must agree, so neither re-derives the other.
    pub fn severities(&self) -> BTreeMap<String, u64> {
        let mut c = BTreeMap::new();
        for f in &self.findings {
            *c.entry(f.severity.clone()).or_insert(0) += 1;
        }
        c
    }

    pub fn to_json(&self) -> String {
        let counts = json::object(self.counts().into_iter().map(|(k, v)| (k, json::number_from_int(v))));
        json::emit(
            &json::object(vec![
                ("version".into(), json::number_from_int(self.version)),
                ("generatedUnix".into(), json::number_from_int(self.generated_unix)),
                ("hostname".into(), json::string(self.hostname.clone())),
                ("rowsPath".into(), json::string(self.rows_path.clone())),
                (
                    "pass".into(),
                    json::object(vec![
                        ("askedUnix".into(), json::number_from_int(self.pass.asked_unix)),
                        ("durationMs".into(), json::number_from_int(self.pass.duration_ms)),
                        ("rulesAsked".into(), json::number_from_int(self.pass.rules_asked)),
                        ("sourcesFetched".into(), json::number_from_int(self.pass.sources_fetched)),
                        ("actionsTaken".into(), json::number_from_int(self.pass.actions_taken)),
                        ("llmCalled".into(), json::boolean(self.pass.llm_called)),
                        ("model".into(), json::string(self.pass.model.clone())),
                        ("promptVersion".into(), json::string(self.pass.prompt_version.clone())),
                    ]),
                ),
                ("counts".into(), counts),
                ("findings".into(), json::array(self.findings.iter().map(|f| f.to_json()))),
            ]),
            2,
        )
    }
}

fn s(doc: &Json, key: &str) -> String {
    doc.get(key).and_then(|j| j.as_str()).unwrap_or_default().to_string()
}

/// Two named string fields of a JSON object, as one tuple. A *free* `fn`, not a closure, so
/// `|j| pair(j, "rule", "why")` coerces to the `fn(&Json) -> (String, String)` a `list` mapper
/// wants — a local closure capturing `pair` is a distinct type and is refused (E0277).
fn pair(doc: &Json, a: &str, b: &str) -> (String, String) {
    (s(doc, a), s(doc, b))
}

fn n(doc: &Json, key: &str) -> Option<u64> {
    doc.get(key).and_then(|j| j.as_u64())
}

/// `dir/<prefix>-<day>.jsonl`, the day `unix` falls in — the same day naming as
/// `crates/census/src/history.rs`, through the shared crate rather than a second copy.
/// Read a JSON file as a `Json`, or `Null` when it is not there. A missing state file is an
/// empty previous pass rather than a failure, and the same is true for a page that reads it:
/// the first night has no history, and saying so is the answer.
pub fn read_json(path: &str) -> Json {
    match std::fs::read_to_string(path) {
        Ok(text) => json::parse(&text).unwrap_or(Json::Null),
        Err(_) => Json::Null,
    }
}

pub fn day_file(dir: &str, prefix: &str, unix: u64) -> String {
    format!("{dir}/{prefix}-{}.jsonl", ctime::epoch_date(unix))
}

pub fn append_line(dir: &str, prefix: &str, unix: u64, line: &Json) -> Result<(), String> {
    use std::io::Write;
    let path = day_file(dir, prefix, unix);
    let mut f = match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        Ok(f) => f,
        Err(e) => return Err(format!("{path}: {e}")),
    };
    writeln!(f, "{}", json::emit(line, 0)).map_err(|e| format!("{path}: {e}"))?;
    Ok(())
}

/// The values this crate has measured for a rule, by night. `drift.rs` reads these; nothing
/// here decides anything.
pub fn history_values(args: &Args, rule: &str, days: u64) -> Vec<f64> {
    let path = day_file(&args.history, HISTORY_PREFIX, ctime::now_unix());
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(_) => return Vec::new(),
    };
    let floor = (ctime::now_unix() / 86_400).saturating_sub(days);
    let mut values = Vec::new();
    for line in text.lines() {
        let doc = match json::parse(line) {
            Ok(d) => d,
            Err(_) => continue,
        };
        if doc.get("kind").and_then(|j| j.as_str()) != Some("finding") {
            continue;
        }
        // A line with no `t` is a measurement of the day the *file* names — the day file is
        // `history-<today>.jsonl`, read for `now_unix()`, so its floor is that day. Defaulting a
        // missing `t` to `0` would put it 56+ years before `floor` and drop it, giving a rule a
        // baseline of `None` from a file that plainly lists it. Fall back to the file's own day.
        let t = doc.get("t").and_then(|j| j.as_u64()).unwrap_or_else(|| ctime::now_unix() / 86_400 * 86_400);
        if t / 86_400 < floor {
            continue;
        }
        if doc.get("rule").and_then(|j| j.as_str()) != Some(rule) {
            continue;
        }
        if let Some(v) = doc.get("value").and_then(|j| j.as_f64()) {
            values.push(v);
        }
    }
    values
}

/// Read the newest `limit` lines of a day file, newest first. `--serve` uses this rather
/// than holding a pass in memory, so a page cannot be taken down by the pass it is
/// reporting on — the split `machines/services4/census.nix` records for the same reason.
pub fn read_lines(dir: &str, prefix: &str, day: &str, limit: usize) -> Vec<Json> {
    let path = format!("{dir}/{prefix}-{day}.jsonl");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    for line in text.lines().rev() {
        if out.len() >= limit {
            break;
        }
        if let Ok(d) = json::parse(line) {
            out.push(d);
        }
    }
    out
}

pub fn day_names(dir: &str, prefix: &str, limit: usize) -> Vec<String> {
    let mut days = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let body = match name.strip_prefix(&format!("{prefix}-")).and_then(|b| b.strip_suffix(".jsonl")) {
                Some(b) => b.to_string(),
                None => continue,
            };
            days.push(body);
        }
    }
    days.sort();
    days.reverse();
    days.truncate(limit);
    days
}

/// Prune the history to `days`, so a nightly pass cannot grow the disk forever. Returns the
/// names it removed, because a pass that deletes the record of what it deleted should say so.
pub fn prune(dir: &str, prefix: &str, days: u64, now: u64) -> Vec<String> {
    let floor = (now / 86_400).saturating_sub(days);
    let mut gone = Vec::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return gone,
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let body = match name.strip_prefix(&format!("{prefix}-")).and_then(|b| b.strip_suffix(".jsonl")) {
            Some(b) => b,
            None => continue,
        };
        let unix = match ctime::parse_gmt(&format!("{body} GMT")) {
            Some(u) => u,
            None => continue,
        };
        if unix / 86_400 < floor {
            let path = entry.path();
            if fs_remove(&path) {
                gone.push(name);
            }
        }
    }
    gone
}

fn fs_remove(path: &std::path::Path) -> bool {
    std::fs::remove_file(path).is_ok()
}

/// The report as a file: the machine-readable JSON (the page's `/api/report`) and the
/// human-readable markdown, both with the provenance lines. Written for the night the pass
/// ran, so the day a person is reading is the day the pass decided.
pub fn write_report(args: &Args, rows: &Rows, narrative: &Narrative, findings: &[Finding], actions: &[ActionRecord]) -> Result<(), String> {
    let day = ctime::epoch_date(ctime::now_unix());
    let json_path = format!("{}/report-{}.json", args.reports, day);
    let md_path = format!("{}/report-{}.md", args.reports, day);
    let doc = json::object(vec![
        ("day".into(), json::string(day.clone())),
        ("host".into(), json::string(rows.hostname.clone())),
        ("narrative".into(), narrative.to_json()),
        (
            "findings".into(),
            json::array(findings.iter().map(|f| f.to_json())),
        ),
        (
            "actions".into(),
            json::array(actions.iter().map(|a| a.to_json())),
        ),
    ]);
    std::fs::write(&json_path, json::emit(&doc, 2)).map_err(|e| format!("{json_path}: {e}"))?;
    std::fs::write(&md_path, report_md(rows, &day, narrative, findings, actions)).map_err(|e| format!("{md_path}: {e}"))?;
    // The narrative as its own file, because the page's headline and provenance panel need it and the
    // state file carries only the fields a verdict rests on (model, prompt version, whether it was
    // called). Written last, with the report, so a page that reads it is reading the narrative that
    // belongs to the report on disk — the pair a person compares.
    std::fs::write(narrative_path(args), json::emit(&narrative.to_json(), 2)).map_err(|e| format!("{}: {e}", narrative_path(args)))?;
    Ok(())
}

/// Where the last pass's narrative lives: one file per state directory, so `read` has one path to
/// name and the day the report is for is the day the narrative belongs to.
pub fn narrative_path(args: &Args) -> String {
    format!("{}/narrative.json", args.reports)
}

pub fn report_md(rows: &Rows, day: &str, narrative: &Narrative, findings: &[Finding], actions: &[ActionRecord]) -> String {
    let mut out = String::new();
    out.push_str(&format!("# Night Warden — {day} on {}\n\n", rows.hostname));
    out.push_str(&format!("Provenance: model `{}`, route `{}`, prompt `{}`, called {}.\n\n", narrative.model, narrative.route, narrative.prompt_version, if narrative.called_unix == 0 { "not called (the change gate)".to_string() } else { ctime::utc_stamp(narrative.called_unix) }));
    if narrative.error.is_empty() {
        out.push_str(&format!("{}\n\n", narrative.summary));
    } else {
        out.push_str(&format!("The narrative did not happen: {}\n\n", narrative.error));
    }
    out.push_str("## What it decided\n\n");
    if findings.is_empty() {
        out.push_str("Nothing was worth reporting.\n\n");
    }
    for f in findings {
        out.push_str(&format!(
            "- `{}` — {} ({}, severity {}, gate {}): {}\n",
            f.rule, f.state, f.source, f.severity, f.gate_text(), util::one_line(&f.detail, 200)
        ));
    }
    out.push_str("
## What it did\n\n");
    if actions.is_empty() {
        out.push_str("Nothing. The pass only looks, unless a rule row names a verb and the module allows its tier.\n\n");
    }
    for a in actions {
        out.push_str(&format!(
            "- `{}` (tier {}, asked by {}) → {}: {}\n",
            a.id, a.tier, a.asked_by, a.outcome, util::one_line(&a.reason, 200)
        ));
    }
    if !narrative.observations.is_empty() {
        out.push_str("
## What it thought was odd\n\n");
        for (rule, text, sev) in &narrative.observations {
            out.push_str(&format!("- `{}` ({}): {}\n", rule, sev, util::one_line(text, 300)));
        }
    }
    if !narrative.proposals.is_empty() {
        out.push_str("
## What it suggested and was not allowed to do\n\n");
        for (rule, action, why) in &narrative.proposals {
            out.push_str(&format!("- `{}` → {} (not in the table, or its tier is not allowed): {}\n", rule, action, util::one_line(why, 200)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding() -> Finding {
        Finding {
            rule: "power/services1".into(),
            family: "power".into(),
            subject: "services1".into(),
            state: "quiet".into(),
            severity: "warn".into(),
            model_severity: Some("critical".into()),
            value: Some(0.0),
            baseline: Some(1.0),
            drift: true,
            changed: true,
            gate: true,
            detail: "no answer, no traffic, a lease still inside its renewal window".into(),
            source: "crates/network-status".into(),
            action: "wake/services1".into(),
            unix: 1_796_472_000,
        }
    }

    #[test]
    fn a_record_survives_the_round_trip() {
        let f = finding();
        let back = Finding::from_json(&f.to_json()).unwrap();
        assert_eq!(back.rule, f.rule);
        assert_eq!(back.state, "quiet");
        // Both severities survive, and they are not the same field: the model's guess did not
        // overwrite the table's decision.
        assert_eq!(back.severity, "warn");
        assert_eq!(back.model_severity.as_deref(), Some("critical"));
        assert!(back.drift && back.changed);
        assert!(back.gate);
    }

    #[test]
    fn an_unmeasured_value_stays_unmeasured() {
        let mut f = finding();
        f.value = None;
        f.baseline = None;
        let back = Finding::from_json(&f.to_json()).unwrap();
        assert_eq!(back.value, None, "null is not 0");
        assert_eq!(back.baseline, None);
    }

    #[test]
    fn the_day_file_is_named_by_the_day_the_measurement_is_about() {
        // 2026-12-05 12:00:00 GMT, and the day a pass ran is the day its report belongs to.
        assert_eq!(day_file("/var/lib/night-warden", JOURNAL_PREFIX, 1_796_472_000), "/var/lib/night-warden/journal-2026-12-05.jsonl");
        assert!(day_file("/tmp", HISTORY_PREFIX, 1_796_515_200).ends_with("history-2026-12-06.jsonl"), "the first second of the next day");
    }

    #[test]
    fn counts_separate_the_states_and_the_severities() {
        let mut s = State::default();
        s.findings.push(finding());
        let mut quiet_ok = finding();
        quiet_ok.state = "ok".into();
        s.findings.push(quiet_ok);
        let c = s.counts();
        assert_eq!(c.get("quiet"), Some(&1));
        assert_eq!(c.get("ok"), Some(&1));
        // Both findings carry the table's `warn` (only `state` differs), so the severity axis
        // counts two — `sev:` is the rule table's severity, not the model's `critical`.
        assert_eq!(c.get("sev:warn"), Some(&2));
    }

    #[test]
    fn a_missing_state_file_is_an_empty_previous_pass_not_a_failure() {
        let args = Args::parse(&vec!["--plan".to_string()]).unwrap();
        let s = State::load(&args);
        assert_eq!(s.version, 0, "nothing remembered");
        assert!(s.findings.is_empty());
    }

    #[test]
    fn a_report_names_the_model_and_the_prompt_it_used() {
        let rows = Rows::default();
        let mut n = Narrative::default();
        n.model = "lfm3".into();
        n.route = "llm-hub".into();
        n.prompt_version = "night-warden/1".into();
        n.summary = "Two boxes were quiet; one was woken.".into();
        let md = report_md(&rows, "2026-12-06", &n, &[finding()], &[]);
        assert!(md.contains("model `lfm3`"));
        assert!(md.contains("prompt `night-warden/1`"));
        assert!(md.contains("not called (the change gate)"));
        assert!(md.contains("power/services1"));
        assert!(md.contains("Nothing. The pass only looks"), "an empty action table is said out loud");
    }
}
