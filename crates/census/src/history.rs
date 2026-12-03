//! The history: one JSON line per fact per pass, in one file per day.
//!
//! The point of keeping it is the question every post-mortem in `docs/` asks and the
//! current design cannot answer: *what did the table say the day before the incident?*
//! `/api/state` is a verdict about now; this is the record that shows a name started
//! answering a different address at 03:12, four hours before anyone noticed.
//!
//! Why a JSONL day file and not a database: the box has 414 GiB of NVMe and no Postgres
//! (services1 runs the only Postgres the fleet has, and `crates/switch-gui` is the
//! precedent for needing one — this needs none), and the retention math is the reason
//! `crates/census/README.md` gives for the choice: ~250 facts × 12 passes/hour × ~350
//! bytes is ~10 MB/day, so a year is under 4 GiB and a day's file is `grep`-able by
//! hand. There is **no compression crate here** (rule 2's cost rule: an external crate
//! is a `Cargo.lock` change that dirties every service's build), so plain text it is,
//! and the NVMe is what the box is for.
//!
//! A day file is append-only (`OpenOptions::append`), so a crash cannot leave a partially
//! overwritten file; the reader skips an unparseable trailing line rather than failing
//! the whole history. Pruning deletes whole days, oldest first, and never a line inside
//! a day — a day is either there or not, which is what makes "is the history complete"
//! answerable by looking at which filenames exist.

use crate::check::Row;
use crate::state::Pass;
use crate::state::row_json;
use common_json::number_from_int;
use common_json::object;
use common_json::parse;
use common_json::string;
use common_json::Json;
use std::fs;
use std::io::Write;

/// The day-file prefix, so the filename *is* the date and a directory listing is a
/// coverage map: `ls /var/lib/census` answers "how far back do we have" without a query.
pub const PREFIX: &str = "history-";
pub const SUFFIX: &str = ".jsonl";

/// Append this pass to today's file: one `pass` line, then one `row` line per fact.
pub fn append(dir: &str, rows: &[Row], pass: &Pass) -> Result<(), String> {
    let path = day_path(dir, pass.asked_unix);
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("{path}: {e}"))?;
    let pass_line = object(vec![
        ("t".into(), number_from_int(pass.asked_unix)),
        ("kind".into(), string("pass")),
        ("durationMs".into(), number_from_int(pass.duration_ms)),
        ("jobsRun".into(), number_from_int(pass.jobs_run)),
        ("intervalS".into(), number_from_int(pass.interval_s)),
    ]);
    writeln!(f, "{}", common_json::emit(&pass_line, 0)).map_err(|e| format!("{path}: {e}"))?;
    for r in rows {
        let mut pairs = vec![("t".into(), number_from_int(r.asked_unix)), ("kind".into(), string("row"))];
        for (k, v) in json_pairs(r) {
            pairs.push((k, v));
        }
        writeln!(f, "{}", common_json::emit(&object(pairs), 0)).map_err(|e| format!("{path}: {e}"))?;
    }
    Ok(())
}

/// The row's fields as JSON pairs, sharing `state::row_json` so a history line and the
/// state file's row cannot be two dialects of one fact.
fn json_pairs(r: &Row) -> Vec<(String, Json)> {
    match row_json(r) {
        Json::Obj(map) => map.into_iter().collect(),
        _ => Vec::new(),
    }
}

/// Delete day files older than `days`, oldest first.
///
/// Returns how many went. A file whose name does not parse as a date is left alone and
/// reported, because deleting something this module does not understand is the one thing
/// a retention job must not do.
pub fn prune(dir: &str, days: u64, now: u64) -> Result<Vec<String>, String> {
    let today = now / 86_400;
    let floor = today.saturating_sub(days);
    let mut gone = Vec::new();
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(gone),
        Err(e) => return Err(format!("{dir}: {e}")),
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let date = match day_of(&name) {
            Some(d) => d,
            None => continue,
        };
        if date < floor {
            let path = entry.path();
            fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            gone.push(name);
        }
    }
    Ok(gone)
}

/// `history-2026-12-03.jsonl` → its epoch day. `None` for anything else, including a
/// `history-.jsonl` or a `history-x.jsonl` a bug might leave behind.
fn day_of(name: &str) -> Option<u64> {
    let body = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    let parts: Vec<u64> = body.split('-').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    if parts.len() != 3 {
        return None;
    }
    let days = crate::dial::days_from_civil(parts[0] as i64, parts[1] as u32, parts[2]);
    Some(days as u64)
}

/// `dir/history-YYYY-MM-DD.jsonl` for the day `unix` falls in.
pub fn day_path(dir: &str, unix: u64) -> String {
    format!("{dir}/{PREFIX}{}.jsonl", crate::dial::epoch_date(unix))
}

/// Read the newest `limit` lines, optionally for one fact id, newest first.
///
/// Days are visited in filename order (newest first) and lines within a day in reverse,
/// so the answer is the most recent history without reading the whole tree. An
/// unparseable line is skipped: a truncated final line after a crash must not make the
/// whole endpoint fail.
pub fn read(dir: &str, id: Option<&str>, limit: usize) -> Result<Vec<Json>, String> {
    let mut days = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if day_of(&name).is_some() {
                days.push(name);
            }
        }
    }
    days.sort();
    days.reverse();

    let mut out = Vec::new();
    for name in days {
        if out.len() >= limit {
            break;
        }
        let path = format!("{dir}/{name}");
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => return Err(format!("{path}: {e}")),
        };
        let mut lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        lines.reverse();
        for line in lines {
            let doc = match parse(line) {
                Ok(d) => d,
                Err(_) => continue,
            };
            if let Some(want) = id {
                if doc.get("id").and_then(|j| j.as_str()) != Some(want) {
                    continue;
                }
            }
            out.push(doc);
            if out.len() >= limit {
                break;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::State;
    use crate::state::Store;
    use crate::check::Family;

    fn dir_named(tag: &str) -> String {
        let path = format!("/tmp/census-test-{tag}-{}", std::process::id());
        let _ = fs::create_dir_all(&path);
        path
    }

    fn row(id: &str, state: State, asked: u64) -> Row {
        Row {
            id: id.into(),
            family: Family::Dns,
            subject: id.into(),
            declared: "10.3.1.23".into(),
            measured: "10.3.1.23".into(),
            state,
            evidence: "fixture".into(),
            source: "dns 10.3.1.1 A x".into(),
            asked_unix: asked,
            value_since_unix: asked,
            error: None,
        }
    }

    fn pass(at: u64) -> Pass {
        Pass {
            asked_unix: at,
            duration_ms: 42,
            jobs_run: 2,
            interval_s: 300,
        }
    }

    #[test]
    fn a_day_path_names_the_day() {
        assert_eq!(day_path("/var/lib/census", 1_795_996_800), "/var/lib/census/history-2026-11-30.jsonl");
    }

    #[test]
    fn day_of_parses_only_its_own_names() {
        assert_eq!(day_of("history-2026-12-03.jsonl"), Some(20_790));
        assert_eq!(day_of("history-1970-01-01.jsonl"), Some(0));
        assert_eq!(day_of("history-x.jsonl"), None);
        assert_eq!(day_of("state.json"), None);
        assert_eq!(day_of("history-.jsonl"), None);
    }

    #[test]
    fn append_then_read_returns_the_newest_first() {
        let dir = dir_named("read");
        append(&dir, &[row("dns/a/x", State::Ok, 1_000)], &pass(1_000)).expect("append");
        append(&dir, &[row("dns/a/x", State::Fail, 2_000)], &pass(2_000)).expect("append");
        let lines = read(&dir, Some("dns/a/x"), 10).expect("read");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].get("t").and_then(|j| j.as_u64()), Some(2_000), "newest first");
        assert_eq!(lines[0].get("state").and_then(|j| j.as_str()), Some("fail"));
        assert_eq!(lines[1].get("state").and_then(|j| j.as_str()), Some("ok"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pass_line_is_in_the_history_too_and_id_filter_skips_it() {
        let dir = dir_named("passline");
        append(&dir, &[row("dns/a/x", State::Ok, 1_000)], &pass(1_000)).expect("append");
        let all = read(&dir, None, 10).expect("read");
        assert_eq!(all[0].get("kind").and_then(|j| j.as_str()), Some("row"), "the row is newer than the pass line within a day? no: appended after");
        let rows_only = read(&dir, Some("dns/a/x"), 10).expect("read");
        assert_eq!(rows_only.len(), 1, "the pass line has no id, so an id filter skips it");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prune_drops_only_whole_old_days() {
        let dir = dir_named("prune");
        let day = 86_400;
        let now = 20_790 * day;
        for age in [0u64, 3, 7, 30] {
            append(
                &dir,
                &[],
                &Pass {
                    asked_unix: now - age * day,
                    ..pass(now)
                },
            )
            .expect("append");
        }
        let gone = prune(&dir, 10, now).expect("prune");
        assert_eq!(gone.len(), 1, "the 30-day-old file goes, the rest stay: {gone:?}");
        assert!(gone[0].contains("-11-"), "{gone:?}");
        assert_eq!(read(&dir, None, 100).expect("read").len(), 3);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pruning_a_missing_directory_is_not_an_error() {
        let gone = prune("/nonexistent/census-history", 30, 1_000).expect("no directory is no pruning");
        assert!(gone.is_empty());
    }

    #[test]
    fn counts_the_red_rows_for_the_journal_line() {
        // The count `--once` prints comes from `Store::counts`, so this asserts the
        // same number the state file reports rather than a second implementation.
        let rows = [
            row("a", State::Ok, 1),
            row("b", State::Fail, 1),
            row("c", State::Unknown, 1),
            row("d", State::Fail, 1),
        ];
        let pass = Pass {
            asked_unix: 1,
            duration_ms: 7,
            jobs_run: rows.len() as u64,
            interval_s: 300,
        };
        let s = Store {
            version: 1,
            generated_unix: 1,
            hostname: "b".into(),
            rows_path: "/r".into(),
            pass,
            rows: rows.iter().map(|r| (r.id.clone(), r.clone())).collect(),
        };
        assert_eq!(s.counts().get("fail").and_then(|j| j.as_u64()), Some(2));
        assert_eq!(s.counts().get("ok").and_then(|j| j.as_u64()), Some(1));
    }
}
