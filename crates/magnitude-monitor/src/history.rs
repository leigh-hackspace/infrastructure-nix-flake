//! The history: one JSON line per reading, in one file per day.
//!
//! `/state` answers "what does the engine say right now"; it cannot answer the question
//! every Magnitude post-mortem asks and the current design cannot: **when did the bank
//! stop being full, and what was decode doing the hour before?** Both incidents this box
//! has had — the tier drifting to `host 47/256` with `10.38 GB` on the drive, and the
//! 14:02 shrink the engine itself logged ("as memory grew short") — were found hours after
//! they started, because the only record was a snapshot the next probe overwrites. A day
//! file makes the drift visible as a curve instead of a before/after.
//!
//! ## Why a JSONL day file and not a database
//!
//! The same reasoning `crates/census/src/history.rs` records: there is **no compression
//! crate in the workspace** (rule 2's cost rule — an external crate is a `Cargo.lock`
//! change that dirties every service's build), and the retention math makes plain text
//! affordable. Here it is one `bank` line and at most one `request` line per minute, so
//! `~2 × 1440 × ~300 B` is **~0.9 MB/day**, and the 90-day default is under 100 MB on a
//! box whose NVMe is otherwise idle. A day's file is `grep`-able by hand, which is what
//! makes a `file.md:123`-style pointer into it possible in a doc.
//!
//! ## Why a day is the unit of retention
//!
//! A day file is append-only (`OpenOptions::append`), so a crash mid-probe cannot leave a
//! partially overwritten file — the worst case is one unparseable **trailing** line, which
//! the reader skips rather than failing the whole history. Pruning deletes whole days,
//! oldest first, and never a line inside a day: a day either exists or does not, so `ls
//! /var/lib/magnitude-monitor` is a coverage map that answers "how far back do we have"
//! with no query, and a hole in the middle is impossible by construction.
//!
//! ## Provenance, because a number without a timestamp is a guess
//!
//! Every line carries the `asked_unix` of the pass that wrote it, and a `bank` line
//! carries the engine's `http_status` and `model_id` beside the tier numbers — so a row
//! written while the socket was down is distinguishable from one the engine answered.
//! That is rule 31's "keep the last known value while the socket is down, and say which
//! of the two you are serving", applied to history rather than to a page.

use crate::snapshot::Snapshot;
use common_ctime::epoch_date;
use common_json::number_from_int;
use common_json::object;
use common_json::string;
use common_json::Json;
use std::fs;
use std::io::Write;

/// The day-file prefix, so the filename *is* the date.
pub const PREFIX: &str = "history-";
/// The day-file suffix; `ls` output is then sortable and greppable by date.
pub const SUFFIX: &str = ".jsonl";

/// `dir/history-YYYY-MM-DD.jsonl` for the day `unix` falls in — the same civil-date
/// conversion `requests.rs` stamps log lines with, so a filename and a line's
/// `asked_unix` cannot disagree across a month or year boundary.
pub fn day_path(dir: &str, unix: u64) -> String {
    format!("{}/{}{}{}", dir, PREFIX, epoch_date(unix), SUFFIX)
}

/// One `bank` line: the tier's own numbers, plus the provenance that makes them mean
/// something — which model answered, and whether it answered at all.
pub fn append_bank(dir: &str, s: &Snapshot) -> Result<(), String> {
    let path = day_path(dir, s.generated_unix);
    let b = &s.bank;
    let line = object([
        ("kind".into(), string("bank")),
        ("asked_unix".into(), number_from_int(b.asked_unix)),
        ("http_status".into(), number_from_int(b.http_status as u64)),
        ("model_id".into(), string(&b.model_id)),
        ("context_tokens".into(), number_from_int(b.context_tokens)),
        ("host_slots".into(), number_from_int(b.host_slots)),
        ("host_ceiling".into(), number_from_int(b.host_ceiling)),
        ("host_bytes".into(), number_from_int(b.host_bytes)),
        ("device_slots".into(), number_from_int(b.device_slots)),
        ("device_ceiling".into(), number_from_int(b.device_ceiling)),
        ("device_bytes".into(), number_from_int(b.device_bytes)),
        ("disk_bytes".into(), number_from_int(b.disk_bytes)),
        ("last_resize".into(), string(&b.last_resize)),
        ("mem_available_bytes".into(), number_from_int(s.meminfo.available_bytes)),
    ]);
    append_line(&path, &render_json(&line))
}

/// One `request` line for the newest completed request in the snapshot, **written only
/// when its id differs from the last one appended today** — the probe runs every minute,
/// and an idle box would otherwise repeat one finished request 1,440 times. The id is read
/// back from the day file's last line, because a oneshot timer has no memory of the
/// previous run.
///
/// `prompt_ms` is rounded to whole milliseconds and `decode_tokps` to whole tokens here;
/// the page keeps the fractions. A history curve needs the trend, and `id` joins back to
/// the live row for the exact figure.
pub fn append_newest_request(dir: &str, s: &Snapshot) -> Result<(), String> {
    let path = day_path(dir, s.requests_asked_unix);
    let Some(r) = s
        .requests
        .iter()
        .filter(|r| r.have_completion)
        .max_by_key(|r| r.id.parse::<u64>().unwrap_or(0))
    else {
        return Ok(());
    };
    if last_request_id(&path).as_deref() == Some(r.id.as_str()) {
        return Ok(());
    }
    let line = object([
        ("kind".into(), string("request")),
        ("asked_unix".into(), number_from_int(s.requests_asked_unix)),
        ("id".into(), string(&r.id)),
        ("input_tokens".into(), number_from_int(r.input_tokens)),
        ("output_tokens".into(), number_from_int(r.output_tokens)),
        ("prompt_ms".into(), number_from_int(r.prompt_ms.round() as u64)),
        ("decode_tokps".into(), number_from_int(r.decode_tokps.round() as u64)),
        ("ssd_bytes_per_token".into(), number_from_int(r.ssd_bytes_per_token.round() as u64)),
        ("drive_busy_pct".into(), number_from_int(r.drive_busy_pct.round() as u64)),
        ("joined".into(), string(if r.joined { "1" } else { "0" })),
    ]);
    append_line(&path, &render_json(&line))
}

/// One `prefill` line whenever a probe actually ran (`asked_unix != 0`), so the series is
/// the measured rate with its own `tokens`/`elapsed_ms` — the inputs, not just the
/// quotient, so a later reader can tell a 1.7K-token probe from a 6.5K one.
pub fn append_prefill(dir: &str, s: &Snapshot) -> Result<(), String> {
    if s.prefill.asked_unix == 0 {
        return Ok(());
    }
    let path = day_path(dir, s.prefill.asked_unix);
    if last_prefill_asked(&path) == s.prefill.asked_unix {
        return Ok(());
    }
    let line = object([
        ("kind".into(), string("prefill")),
        ("asked_unix".into(), number_from_int(s.prefill.asked_unix)),
        ("tokens".into(), number_from_int(s.prefill.tokens)),
        ("elapsed_ms".into(), number_from_int(s.prefill.elapsed_ms)),
        ("tokps".into(), number_from_int(s.prefill.tokps)),
        ("completion_id".into(), string(&s.prefill.completion_id)),
    ]);
    append_line(&path, &render_json(&line))
}

/// The `asked_unix` of the last `prefill` line today, so a probe is recorded once per pass
/// even though `--probe` rewrites the snapshot every minute.
fn last_prefill_asked(path: &str) -> u64 {
    let Ok(bytes) = fs::read(path) else { return 0 };
    let Ok(text) = std::str::from_utf8(&bytes) else { return 0 };
    for line in text.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(Json::Obj(map)) = common_json::parse(trimmed) else { continue };
        if map.get("kind").and_then(|v| v.as_str()) != Some("prefill") {
            continue;
        }
        return map.get("asked_unix").and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
    }
    0
}

/// The `id` of the last `request` line in a day file, or `None` when the file has none or
/// does not exist. Reading the tail is the cheap way for a stateless oneshot to know what
/// it wrote last.
pub fn last_request_id(path: &str) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let text = std::str::from_utf8(&bytes).ok()?;
    for line in text.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(Json::Obj(map)) = common_json::parse(trimmed) else {
            continue; // a partial trailing line: skip it, do not fail the read
        };
        if map.get("kind").and_then(|v| v.as_str()) != Some("request") {
            continue;
        }
        return map.get("id").and_then(|v| v.as_str()).map(|s| s.to_string());
    }
    None
}

/// Append one rendered line, creating the file (and the directory) on first write.
fn append_line(path: &str, line: &str) -> Result<(), String> {
    if let Some(parent) = std::path::Path::new(path).parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all {}: {e}", parent.display()))?;
    }
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("open {path}: {e}"))?;
    writeln!(f, "{line}").map_err(|e| format!("write {path}: {e}"))?;
    Ok(())
}

/// Render a `Json` value as one compact line (`common_json::emit` at indent 0), which is
/// what a JSONL record is.
fn render_json(v: &Json) -> String {
    common_json::emit(v, 0)
}

/// Delete day files older than `keep_days`, oldest first, whole days only.
///
/// Returns how many were removed. A filename that does not match `history-<date>.jsonl`
/// is left alone, so `snapshot.json` and any unrelated file in the state directory are
/// never collateral damage.
pub fn prune(dir: &str, keep_days: u64, now: u64) -> Result<usize, String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(0); // no directory yet = nothing to prune, which is not an error
    };
    let cutoff = now.saturating_sub(keep_days * 86_400);
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(rest) = name.strip_prefix(PREFIX) else { continue };
        let Some(date) = rest.strip_suffix(SUFFIX) else { continue };
        let Ok(days) = parse_day(date) else { continue };
        if days * 86_400 < cutoff {
            let path = entry.path();
            match fs::remove_file(&path) {
                Ok(()) => removed += 1,
                Err(e) => eprintln!("magnitude-monitor: prune {}: {e}", path.display()),
            }
        }
    }
    Ok(removed)
}

/// Days since 1970-01-01 for a `YYYY-MM-DD` filename, or `Err` if the name is not a date.
/// The inverse of the civil-date math `requests.rs` uses for the other direction.
fn parse_day(date: &str) -> Result<u64, ()> {
    let parts: Vec<u64> = date.split('-').map(|p| p.parse::<u64>().map_err(|_| ())).collect::<Result<_, _>>()?;
    if parts.len() != 3 {
        return Err(());
    }
    Ok(days_from_civil(parts[0], parts[1], parts[2]))
}

/// Days since 1970-01-01 for a proleptic Gregorian `YYYY-MM-DD`.
fn days_from_civil(y: u64, m: u64, d: u64) -> u64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::requests::Request;
    use crate::snapshot::Bank;
    use crate::snapshot::Memory;
    use crate::snapshot::Meminfo;
    use crate::snapshot::Snapshot;

    fn dir_named(tag: &str) -> String {
        let p = format!("/tmp/mag-hist-{tag}-{}", std::process::id());
        fs::create_dir_all(&p).unwrap();
        p
    }

    /// A snapshot with one completed request, so a test can assert what a line contains
    /// without dialling an engine that is not there.
    fn fixture() -> Snapshot {
        Snapshot {
            generated_unix: 1796821932,
            bank: Bank {
                host_slots: 256,
                host_ceiling: 256,
                host_bytes: 18_120_000_000,
                device_slots: 124,
                device_ceiling: 124,
                device_bytes: 8_780_000_000,
                disk_bytes: 0,
                last_resize: String::new(),
                context_tokens: 196608,
                model_id: "hf:magnitudedev/Qwen4-35B-A3B-GGUF/NVFP4/x.gguf".into(),
                http_status: 200,
                asked_unix: 1796821930,
            },
            memory: Memory {
                cpu: "AMD".into(),
                gpu_capacity_bytes: 12_000_000_000,
                host_capacity_bytes: 30_060_000_000,
                diagnostics: vec![],
                http_status: 200,
                asked_unix: 1796821930,
            },
            meminfo: Meminfo {
                total_bytes: 32_986_271_744,
                available_bytes: 9_700_000_000,
                free_bytes: 9_000_000_000,
                cached_bytes: 500_000_000,
            },
            requests: vec![Request {
                id: "7".into(),
                unix: 1796821900,
                input_tokens: 28165,
                output_tokens: 105,
                prompt_ms: 3531.618,
                decode_tokps: 8.28,
                finish_reason: "tool_calls".into(),
                ssd_bytes: 0,
                ssd_bytes_per_token: 0.0,
                dma_wait_ms: 0.0,
                cpu_site_jobs: 4,
                drive_busy_pct: 0.0,
                vram_held: "8.8 GB".into(),
                have_completion: true,
                have_engagement: true,
                joined: true,
            }],
            requests_asked_unix: 1796821932,
            log_path: "/dev/null".into(),
            prefill: crate::snapshot::Prefill {
                asked_unix: 1796821900,
                tokens: 1664,
                elapsed_ms: 1610,
                tokps: 1033,
                completion_id: "chatcmpl-icn-59".into(),
                error: String::new(),
            },
        }
    }

    /// The filename *is* the date, so a directory listing is a coverage map.
    #[test]
    fn day_path_names_the_day_in_the_filename() {
        assert_eq!(day_path("/var/lib/magnitude-monitor", 1796821932), "/var/lib/magnitude-monitor/history-2026-12-09.jsonl");
    }

    /// Appending twice keeps both lines (append-only, so a crash cannot lose the earlier
    /// one), and the file is created when it does not exist.
    #[test]
    fn append_creates_the_file_and_keeps_every_line() {
        let d = dir_named("append");
        let s = fixture();
        append_bank(&d, &s).unwrap();
        append_bank(&d, &s).unwrap();
        let text = fs::read_to_string(day_path(&d, s.generated_unix)).unwrap();
        assert_eq!(text.lines().count(), 2, "two probes, two lines");
        let Json::Obj(map) = common_json::parse(text.lines().next().unwrap()).unwrap() else {
            panic!("the line is not an object")
        };
        assert_eq!(map.get("kind").and_then(|v| v.as_str()), Some("bank"));
        assert_eq!(map.get("host_slots").and_then(|v| v.as_f64()), Some(256.0));
        assert_eq!(map.get("disk_bytes").and_then(|v| v.as_f64()), Some(0.0));
        assert_eq!(map.get("http_status").and_then(|v| v.as_f64()), Some(200.0));
        fs::remove_dir_all(&d).ok();
    }

    /// The dedupe that keeps an idle box at one line per request: a second pass over the
    /// same finished request writes nothing, and a new id writes.
    #[test]
    fn newest_request_is_written_once_per_id() {
        let d = dir_named("dedupe");
        let mut s = fixture();
        append_newest_request(&d, &s).unwrap();
        append_newest_request(&d, &s).unwrap();
        let path = day_path(&d, s.requests_asked_unix);
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 1, "id 7 twice, one line");
        assert_eq!(last_request_id(&path).as_deref(), Some("7"));
        s.requests[0].id = "8".into();
        append_newest_request(&d, &s).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 2);
        assert_eq!(last_request_id(&path).as_deref(), Some("8"));
        fs::remove_dir_all(&d).ok();
    }

    /// Of several requests in the tail, the line names the **highest id**, not the first
    /// row — the newest completion is the one whose speed matters.
    #[test]
    fn the_newest_request_is_the_highest_id_not_the_first_row() {
        let d = dir_named("maxid");
        let mut s = fixture();
        s.requests[0].id = "3".into();
        s.requests.push(Request { id: "12".into(), ..s.requests[0].clone() });
        s.requests.push(Request { id: "9".into(), ..s.requests[0].clone() });
        append_newest_request(&d, &s).unwrap();
        assert_eq!(last_request_id(&day_path(&d, s.requests_asked_unix)).as_deref(), Some("12"));
        fs::remove_dir_all(&d).ok();
    }

    /// A request that never completed is not a decode sample, so nothing is written.
    #[test]
    fn an_unfinished_request_writes_no_line() {
        let d = dir_named("unfinished");
        let mut s = fixture();
        s.requests[0].have_completion = false;
        append_newest_request(&d, &s).unwrap();
        assert!(!std::path::Path::new(&day_path(&d, s.requests_asked_unix)).exists());
        fs::remove_dir_all(&d).ok();
    }

    /// A crash mid-`writeln!` leaves an unparseable trailing line; the reader skips it
    /// rather than failing the whole history, because the earlier lines are still valid.
    #[test]
    fn a_partial_trailing_line_is_skipped_not_fatal() {
        let d = dir_named("partial");
        let s = fixture();
        append_newest_request(&d, &s).unwrap();
        let path = day_path(&d, s.requests_asked_unix);
        let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
        write!(f, "{{\"kind\":\"requ").unwrap(); // a torn write, no newline
        drop(f);
        assert_eq!(last_request_id(&path).as_deref(), Some("7"), "the torn line is ignored");
        fs::remove_dir_all(&d).ok();
    }

    /// Pruning removes whole day files, never a line inside a day, and leaves anything
    /// that is not a day file alone.
    #[test]
    fn prune_deletes_whole_days_and_nothing_else() {
        let d = dir_named("prune");
        let now = 1796821932; // 2026-12-09
        for tag in ["2026-11-01", "2026-12-08", "2026-12-09"] {
            fs::write(format!("{d}/history-{tag}.jsonl"), "{}\n").unwrap();
        }
        fs::write(format!("{d}/snapshot.json"), "{}").unwrap();
        assert_eq!(prune(&d, 30, now).unwrap(), 1, "only 2026-11-01 is older than 30 days");
        let names: Vec<String> = fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert!(names.contains(&"history-2026-12-09.jsonl".to_string()));
        assert!(names.contains(&"history-2026-12-08.jsonl".to_string()));
        assert!(names.contains(&"snapshot.json".to_string()), "not a day file, untouched");
        fs::remove_dir_all(&d).ok();
    }

    /// A missing state directory is not an error to prune — the first probe creates it.
    #[test]
    fn pruning_an_absent_directory_is_ok() {
        assert_eq!(prune("/tmp/mag-hist-absent-dir", 30, 1796821932).unwrap(), 0);
    }

    /// The calendar is the same one `requests.rs` stamps lines with, so a filename and a
    /// line's `asked_unix` cannot disagree across a month or year boundary.
    #[test]
    fn days_from_civil_agrees_with_the_date_it_names() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2026, 12, 9), 20796, "the day `history-2026-12-09.jsonl` names");
        assert_eq!(days_from_civil(2024, 2, 29), 19782, "a leap day counts");
        assert_eq!(days_from_civil(2000, 3, 1), 11017, "and March after a century year");
    }
}
