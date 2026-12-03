//! The state file: the last answer for every fact, with its age and its provenance.
//!
//! This is the file `--serve` reads per request and `--once` writes, and it is the
//! reason the two modes can exist at all — the same reason `crates/llm-hub` gives for
//! reading its snapshot from disk rather than holding it in memory: a wedged pass cannot
//! take the page down, because the page and the pass share no state.
//!
//! The rule that shapes it is AGENTS.md rule 31: *"Keep the last known value while the
//! socket is down, and say which of the two you are serving."* So every row carries two
//! clocks — `asked_unix` (when this fact was last asked) and `value_since_unix` (when
//! the value now on the row was last measured) — and they differ exactly when the row is
//! serving a carried answer. `docs/pi-agent-models.md` is the record of what happens
//! when the second clock is left out: a stale number outlives the thing it describes and
//! reads as current truth.
//!
//! The merge is the only place that decides what carries over, and it is a pure function
//! so it can be tested against a previous file without running a pass.

use crate::check::Row;
use crate::check::State;
use common_json::array;
use common_json::emit;
use common_json::null;
use common_json::number_from_int;
use common_json::object;
use common_json::parse;
use common_json::string;
use common_json::Json;
use std::collections::BTreeMap;

/// The file's format version. `load` refuses a higher one rather than reading a newer
/// shape with older assumptions and silently dropping a field.
pub const VERSION: u64 = 1;

/// One pass, as recorded: when, how long, and how many facts it asked about.
#[derive(Debug, Clone)]
pub struct Pass {
    pub asked_unix: u64,
    pub duration_ms: u64,
    /// Jobs run *this pass* — fewer than the row count whenever a family's cadence
    /// skipped it, which is normal and not a partial pass.
    pub jobs_run: u64,
    pub interval_s: u64,
}

// There is no `complete` flag, and that is deliberate. A pass that was killed by the
// unit's `TimeoutStartSec` never reaches the atomic write, so the file on disk is the
// *previous* pass's — and the only honest signal for that is the age the page prints
// (`generated_unix`), not a flag inside a file the dead pass could not have written.

/// The whole state: the pass that produced it, and one row per fact id.
#[derive(Debug)]
pub struct Store {
    pub version: u64,
    pub generated_unix: u64,
    /// The box that wrote it, so a page read from another machine cannot be mistaken
    /// for a local measurement (AGENTS.md rule 27).
    pub hostname: String,
    /// The store path this file was rendered from: the rows file's hash *is* which
    /// evaluation produced it, which is how a box running an older generation than the
    /// checkout (rule 20) shows up on the page.
    pub rows_path: String,
    pub pass: Pass,
    pub rows: BTreeMap<String, Row>,
}

impl Store {
    /// An empty store, for a first pass or a `--serve` before anything has been asked.
    pub fn empty(now: u64, hostname: String, rows_path: String, interval_s: u64) -> Store {
        Store {
            version: VERSION,
            generated_unix: now,
            hostname,
            rows_path,
            pass: Pass {
                asked_unix: now,
                duration_ms: 0,
                jobs_run: 0,
                interval_s,
            },
            rows: BTreeMap::new(),
        }
    }

    /// Read a state file. A missing file is an empty store, not an error: the first
    /// `--once` after a deploy has nothing to carry, and `--serve` on a box that has
    /// never probed answers "no pass yet" rather than failing to start.
    /// Parse a state file's text. `load` is the file-reading wrapper over this.
    #[cfg(test)] // every runtime caller has a path, so `load` is the only verb that needs one
    pub fn load_from_str(text: &str) -> Result<Store, String> {
        let doc = parse(text).map_err(|e| e.to_string())?;
        Store::from_json(&doc)
    }

    pub fn load(path: &str) -> Result<Store, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Store::empty(0, String::new(), String::new(), 0))
            }
            Err(e) => return Err(format!("{path}: {e}")),
        };
        let doc = parse(&text).map_err(|e| format!("{path}: {e}"))?;
        Store::from_json(&doc).map_err(|e| format!("{path}: {e}"))
    }

    /// [`Store::load`] for a string, so the round trip is testable without a filesystem.
    /// The parse itself: one shape, one reader, so a file `--once` writes and a file
    /// `--serve` reads cannot be two dialects.
    fn from_json(doc: &Json) -> Result<Store, String> {
        let version = doc.get("version").and_then(|j| j.as_u64()).unwrap_or(0);
        if version > VERSION {
            return Err(format!("state file version {version} is newer than this binary's {VERSION}"));
        }
        let rows_json = doc
            .get("rows")
            .and_then(|j| j.as_array())
            .ok_or_else(|| "no `rows` array".to_string())?;
        let mut rows = BTreeMap::new();
        for r in rows_json {
            let row = row_from_json(r).ok_or_else(|| "a row is missing `id` or `state`".to_string())?;
            rows.insert(row.id.clone(), row);
        }
        Ok(Store {
            version,
            generated_unix: doc.get("generatedUnix").and_then(|j| j.as_u64()).unwrap_or(0),
            hostname: doc.get("hostname").and_then(|j| j.as_str()).unwrap_or_default().to_string(),
            rows_path: doc.get("rowsPath").and_then(|j| j.as_str()).unwrap_or_default().to_string(),
            pass: Pass {
                asked_unix: doc.at(&["pass", "askedUnix"]).and_then(|j| j.as_u64()).unwrap_or(0),
                duration_ms: doc.at(&["pass", "durationMs"]).and_then(|j| j.as_u64()).unwrap_or(0),
                jobs_run: doc.at(&["pass", "jobsRun"]).and_then(|j| j.as_u64()).unwrap_or(0),
                interval_s: doc.at(&["pass", "intervalS"]).and_then(|j| j.as_u64()).unwrap_or(0),
            },
            rows,
        })
    }

    /// Serialise. `emit` at indent 2, so the file is diffable by hand — it is a record,
    /// and a record nobody can read in a `git diff` of two boxes is only a machine
    /// artifact.
    pub fn to_json(&self) -> String {
        let doc = object(vec![
            ("version".into(), number_from_int(self.version)),
            ("generatedUnix".into(), number_from_int(self.generated_unix)),
            ("hostname".into(), string(self.hostname.clone())),
            ("rowsPath".into(), string(self.rows_path.clone())),
            (
                "pass".into(),
                object(vec![
                    ("askedUnix".into(), number_from_int(self.pass.asked_unix)),
                    ("durationMs".into(), number_from_int(self.pass.duration_ms)),
                    ("jobsRun".into(), number_from_int(self.pass.jobs_run)),
                    ("intervalS".into(), number_from_int(self.pass.interval_s)),
                ]),
            ),
            ("counts".into(), self.counts()),
            (
                "rows".into(),
                array(self.rows.values().map(row_json)),
            ),
        ]);
        emit(&doc, 2)
    }

    /// The pass summary: how many rows in each state, as the page header and the
    /// `census_rows_total` metric both read it.
    pub fn counts(&self) -> Json {
        let (mut ok, mut fail, mut unknown, mut carried) = (0u64, 0u64, 0u64, 0u64);
        for r in self.rows.values() {
            match r.state {
                State::Ok => ok += 1,
                State::Fail => fail += 1,
                State::Unknown => unknown += 1,
            }
            if r.value_since_unix != 0 && r.value_since_unix < r.asked_unix {
                carried += 1;
            }
        }
        object(vec![
            ("total".into(), number_from_int(self.rows.len() as u64)),
            ("ok".into(), number_from_int(ok)),
            ("fail".into(), number_from_int(fail)),
            ("unknown".into(), number_from_int(unknown)),
            ("carried".into(), number_from_int(carried)),
        ])
    }

    /// Write atomically: a sibling temp file, then `rename`. A pass killed halfway must
    /// leave the *previous* file readable, not a truncated one — the same rule
    /// `crates/netd`'s snapshot follows (`tmp` + `rename`), for the same reason.
    pub fn save(&self, path: &str) -> Result<(), String> {
        let tmp = format!("{path}.tmp");
        std::fs::write(&tmp, self.to_json()).map_err(|e| format!("{tmp}: {e}"))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{path}: {e}"))?;
        Ok(())
    }

    /// `id → last asked`, which is all `check::jobs` needs to decide what is due.
    pub fn asked_map(&self) -> BTreeMap<String, u64> {
        self.rows.iter().map(|(id, r)| (id.clone(), r.asked_unix)).collect()
    }

    /// Fold a pass's fresh rows into the previous store, applying rule 31's carry.
    ///
    /// * a row asked this pass with an answer (`ok`/`fail`) — its `value_since_unix` is
    ///   this pass, and it replaces the old row whole;
    /// * a row asked this pass with no answer (`unknown`) — the previous row's
    ///   `measured`, `state` and `value_since_unix` survive, and the new row's
    ///   `asked_unix` and `error` say it was asked and nothing came back. The page then
    ///   says which of the two it is showing;
    /// * a row that had no job this pass (its family was not due) — carried whole, so
    ///   its `asked_unix` stays when it really was last asked.
    pub fn merge(&self, fresh: Vec<Row>, now: u64, duration_ms: u64, interval_s: u64) -> Store {
        let mut rows = self.rows.clone();
        let mut run = 0u64;
        for mut row in fresh {
            run += 1;
            if row.state == State::Unknown {
                if let Some(prev) = self.rows.get(&row.id) {
                    // Nothing to compare: keep the last value and its age, and say why.
                    row.measured = prev.measured.clone();
                    row.state = prev.state;
                    row.value_since_unix = prev.value_since_unix;
                } else {
                    // No previous value either: the row has nothing to show.
                    row.value_since_unix = 0;
                }
            }
            rows.insert(row.id.clone(), row);
        }
        Store {
            version: VERSION,
            generated_unix: now,
            hostname: self.hostname.clone(),
            rows_path: self.rows_path.clone(),
            pass: Pass {
                asked_unix: now,
                duration_ms,
                jobs_run: run,
                interval_s,
            },
            rows,
        }
    }
}

// --- one row's JSON, in one place -----------------------------------------------------
//
// `history.rs` writes the same shape per line, so there is one formatter for a row and
// two readers of it — the same reason `llm-hub`'s `page::ago` is the only age formatter.

pub(crate) fn row_json(r: &Row) -> Json {
    let mut pairs = vec![
        ("id".into(), string(r.id.clone())),
        ("family".into(), string(r.family.id().to_string())),
        ("subject".into(), string(r.subject.clone())),
        ("state".into(), string(r.state.id().to_string())),
        ("declared".into(), string(r.declared.clone())),
        ("measured".into(), string(r.measured.clone())),
        ("evidence".into(), string(r.evidence.clone())),
        ("source".into(), string(r.source.clone())),
        ("askedUnix".into(), number_from_int(r.asked_unix)),
        ("valueSinceUnix".into(), number_from_int(r.value_since_unix)),
    ];
    match &r.error {
        Some(e) => pairs.push(("error".into(), string(e.clone()))),
        None => pairs.push(("error".into(), null())),
    }
    object(pairs)
}

pub(crate) fn row_from_json(j: &Json) -> Option<Row> {
    let id = j.get("id")?.as_str()?.to_string();
    let state = match j.get("state")?.as_str()? {
        "ok" => State::Ok,
        "fail" => State::Fail,
        _ => State::Unknown,
    };
    Some(Row {
        id: id.clone(),
        family: family_from(j.get("family").and_then(|s| s.as_str()).unwrap_or("dns")),
        subject: j.get("subject").and_then(|s| s.as_str()).unwrap_or_default().to_string(),
        declared: j.get("declared").and_then(|s| s.as_str()).unwrap_or_default().to_string(),
        measured: j.get("measured").and_then(|s| s.as_str()).unwrap_or_default().to_string(),
        state,
        evidence: j.get("evidence").and_then(|s| s.as_str()).unwrap_or_default().to_string(),
        source: j.get("source").and_then(|s| s.as_str()).unwrap_or_default().to_string(),
        asked_unix: j.get("askedUnix").and_then(|s| s.as_u64()).unwrap_or(0),
        value_since_unix: j.get("valueSinceUnix").and_then(|s| s.as_u64()).unwrap_or(0),
        error: j.get("error").and_then(|s| s.as_str()).map(|s| s.to_string()),
    })
}

fn family_from(name: &str) -> crate::check::Family {
    use crate::check::Family;
    match name {
        "rows" => Family::Rows,
        "ptr" => Family::Ptr,
        "vhost" => Family::Vhost,
        "socket" => Family::Socket,
        "v6" => Family::V6,
        "hostkey" => Family::HostKey,
        "cert" => Family::Cert,
        _ => Family::Dns,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::Family;

    fn row(id: &str, state: State, measured: &str, asked: u64) -> Row {
        Row {
            id: id.into(),
            family: Family::Dns,
            subject: id.into(),
            declared: "10.3.1.23".into(),
            measured: measured.into(),
            state,
            evidence: "test".into(),
            source: "test".into(),
            asked_unix: asked,
            value_since_unix: asked,
            error: None,
        }
    }

    fn store() -> Store {
        Store::empty(1_000, "services4".into(), "/nix/store/x-rows.json".into(), 300)
    }

    #[test]
    fn a_missing_state_file_is_an_empty_store() {
        let s = Store::load("/nonexistent/census-state.json").expect("a missing file is not an error");
        assert_eq!(s.generated_unix, 0, "the marker of \"no pass yet\"");
        assert!(s.rows.is_empty());
    }

    #[test]
    fn an_unknown_answer_carries_the_last_value_and_its_age() {
        let mut prev = store();
        prev.rows.insert(
            "dns/a/x".into(),
            row("dns/a/x", State::Ok, "10.3.1.23", 1_000),
        );
        let fresh = vec![Row {
            error: Some("no reply from 10.3.1.1".into()),
            ..row("dns/a/x", State::Unknown, "", 2_000)
        }];
        let merged = prev.merge(fresh, 2_000, 42, 300);
        let r = &merged.rows["dns/a/x"];
        assert_eq!(r.measured, "10.3.1.23", "the last known value survives");
        assert_eq!(r.value_since_unix, 1_000, "and its age is the old ask, not this one");
        assert_eq!(r.asked_unix, 2_000, "but the row says it *was* asked just now");
        assert_eq!(r.state, State::Ok, "the verdict carried with the value");
        assert!(r.error.is_some(), "and it says there was no fresh answer");
        assert_eq!(
            merged.counts().get("carried").and_then(|j| j.as_u64()),
            Some(1),
            "and the pass header counts it as carried"
        );
    }

    #[test]
    fn an_unknown_with_no_previous_value_has_nothing_to_show() {
        let prev = store();
        let merged = prev.merge(
            vec![Row {
                error: Some("no reply".into()),
                ..row("dns/a/new", State::Unknown, "", 2_000)
            }],
            2_000,
            1,
            300,
        );
        assert_eq!(merged.rows["dns/a/new"].value_since_unix, 0, "no value, so no age");
    }

    #[test]
    fn a_fresh_answer_replaces_the_row_whole() {
        let mut prev = store();
        prev.rows.insert("dns/a/x".into(), row("dns/a/x", State::Ok, "10.3.1.23", 1_000));
        let merged = prev.merge(vec![row("dns/a/x", State::Fail, "10.3.1.191", 2_000)], 2_000, 1, 300);
        let r = &merged.rows["dns/a/x"];
        assert_eq!(r.state, State::Fail);
        assert_eq!(r.measured, "10.3.1.191");
        assert_eq!(r.value_since_unix, 2_000, "this pass is the value's own age");
        assert_eq!(r.error, None);
    }

    #[test]
    fn a_row_not_asked_this_pass_is_carried_whole() {
        let mut prev = store();
        prev.rows.insert("ssh/hostkey/k".into(), row("ssh/hostkey/k", State::Ok, "AAAA", 1_000));
        let merged = prev.merge(vec![row("dns/a/x", State::Ok, "10.3.1.2", 2_000)], 2_000, 1, 300);
        assert_eq!(merged.rows["ssh/hostkey/k"].asked_unix, 1_000, "a host key asked 3 passes ago keeps its age");
        assert_eq!(merged.rows.len(), 2);
    }

    #[test]
    fn round_trips_through_json() {
        let mut s = store();
        s.rows.insert("dns/a/x".into(), row("dns/a/x", State::Ok, "10.3.1.23", 1_000));
        s.rows.insert(
            "cert/notafter/10.3.1.1".into(),
            Row {
                family: Family::Cert,
                error: Some("curl failed".into()),
                ..row("cert/notafter/10.3.1.1", State::Unknown, "", 1_000)
            },
        );
        let text = s.to_json();
        let back = Store::load_from_str(&text).expect("round trip");
        assert_eq!(back.hostname, "services4");
        assert_eq!(back.rows_path, "/nix/store/x-rows.json");
        assert_eq!(back.rows["dns/a/x"].measured, "10.3.1.23");
        assert_eq!(back.rows["cert/notafter/10.3.1.1"].family, Family::Cert);
        assert_eq!(
            back.rows["cert/notafter/10.3.1.1"].error.as_deref(),
            Some("curl failed"),
            "the error survives too"
        );
        assert_eq!(back.pass.asked_unix, 1_000);
    }

    #[test]
    fn a_newer_version_is_refused_not_misread() {
        let e = Store::load_from_str(r#"{"version": 99, "rows": []}"#).expect_err("must refuse");
        assert!(e.contains("newer than this binary"), "{e}");
    }

    #[test]
    fn counts_separate_the_three_states() {
        let mut s = store();
        s.rows.insert("a".into(), row("a", State::Ok, "1", 1));
        s.rows.insert("b".into(), row("b", State::Fail, "2", 1));
        s.rows.insert("c".into(), row("c", State::Unknown, "", 1));
        let c = s.counts();
        assert_eq!(c.get("ok").and_then(|j| j.as_u64()), Some(1));
        assert_eq!(c.get("fail").and_then(|j| j.as_u64()), Some(1));
        assert_eq!(c.get("unknown").and_then(|j| j.as_u64()), Some(1));
        assert_eq!(c.get("total").and_then(|j| j.as_u64()), Some(3));
    }

    #[test]
    fn state_is_ordered_by_id_so_two_boxes_diff_cleanly() {
        let mut s = store();
        s.rows.insert("z".into(), row("z", State::Ok, "", 1));
        s.rows.insert("a".into(), row("a", State::Ok, "", 1));
        let text = s.to_json();
        assert!(text.find("\"a\"").unwrap() < text.find("\"z\"").unwrap());
    }
}

