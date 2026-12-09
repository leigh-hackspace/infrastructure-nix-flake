//! The per-request numbers, read out of the engine's own log.
//!
//! ## Why the log and not a socket
//!
//! The app API answers the *plan* (`/api/v1/instances`: slots, bytes, `lastResize`) and
//! the *hardware*, but nothing on it answers "what did the last request run at". The
//! engine records that itself, on its own stdout-redirected log, in two lines per
//! request that belong together — and, measured on the box, the **engagement line lands
//! first**, ~0.3 ms ahead of the completion line (`13:13:18.000428` vs `13:13:18.000712`
//! for request 6). The join is therefore keyed on the id and never on the order: each
//! half fills the same row, and `joined` means both halves were seen:
//!
//! ```text
//! magnitude_serving::chat: chat completion finished completion.id=chatcmpl-icn-91 … \
//!     input.tokens=2223 output.tokens=128 prompt.ms=8675.740809 decode.ms=20213.336088
//! magnitude_executor::experts::watcher::residency: expert engagement (request 91): \
//!     drive_busy_fraction=0.764 req_ssd_bytes_decode_burst=… req_dma_wait_ms=… \
//!     req_cpu_site_jobs=33 … vram_held=2464/2480
//! ```
//!
//! The join key is the number in `chatcmpl-icn-<id>` / `(request <id>)`, which is the
//! engine's own counter — so the `tok/s` this page shows is `output.tokens /
//! decode.ms` from the *same* line the hub's `usage` would report, not a client-side
//! measurement with network time in it. The engagement line arrives wrapped in the
//! service's `WARN inference-worker-stderr-<pid>` prefix, which is why the parser scans
//! for `key=value` pairs instead of anchoring on the line's start.
//!
//! ## Why the join is symmetric, and what a half-row means
//!
//! The first version looked the row up by id in the engagement branch only, on the
//! assumption that the completion line came first. It does not, so *every* request was
//! split into two half-rows: one with tokens and `joined=false` (every counter cell `—`)
//! and one with counters and no tokens (`in`/`out`/both `tok/s` `—`). `--max-requests`
//! then truncated the pair, which is what made most `tok/s` figures disappear from the
//! page while the bank cards above them stayed correct.
//!
//! A row with one half is still a hole, never a zero: an engagement line whose completion
//! line rotated out of the tail window keeps its counters and reports `joined=false`, and
//! `page.rs` renders the missing half as `—`.
//!
//! ## What is deliberately *not* derived here
//!
//! `decode_tokps` is the engine's number divided by the engine's milliseconds. No
//! queueing, no network, no first-token wait is folded in — the same discipline
//! `STRATA.md` uses when it says a completion's `usage` "is the request's own". The
//! sibling column that *was* derived this way, `prefill tok/s`, is gone: the completion
//! line carries no cached-token field, so `input.tokens ÷ prompt.ms` divided the whole
//! prompt by a duration whose cache semantics the line never states — measured 810–52,771
//! tok/s across eight days, a rate no machine here reaches. `prompt_ms` is kept as the
//! engine's own measured **duration**, which needs no denominator to be honest.
//!
//! ## Reading a tail, not a file
//!
//! `inference.log` is 7 MB per hour on a busy box (`~/.magnitude/logs/inference.log`
//! rotates at 10 MB). The reader seeks to `len - TAIL_BYTES` and drops the first,
//! partial line, so a probe costs a bounded read no matter how large the log grows.
//! `inference.log.1` is *not* read: a request that straddles a rotation would appear
//! with one line and not the other, and a missing join is a hole in a table a person may
//! act on — `joined=false` says so on the row instead.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

const TAIL_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Request {
    pub id: String,
    pub unix: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// The engine's own reported prompt duration in milliseconds — **a duration, not a
    /// rate**; see the header for why the derived `prefill tok/s` was removed.
    pub prompt_ms: f64,
    pub decode_tokps: f64,
    pub finish_reason: String,
    /// `req_ssd_bytes_decode_burst` — the bytes the *decode* burst pulled off the drive.
    pub ssd_bytes: u64,
    /// `ssd_bytes / output.tokens`, the number that decided this box's 6 tok/s.
    pub ssd_bytes_per_token: f64,
    pub dma_wait_ms: f64,
    pub cpu_site_jobs: u64,
    pub drive_busy_pct: f64,
    pub vram_held: String,
    /// True when *this* half's line was in the tail window. Each cell on the row is gated on
    /// the half it came from, so a straddling request still reports what was read.
    pub have_completion: bool,
    pub have_engagement: bool,
    /// True when both lines for this id were seen. Kept as the one-word answer the page's
    /// prose and `--status` use; `have_completion && have_engagement`, never a third state.
    pub joined: bool,
}

impl Request {
    fn new(id: &str) -> Request {
        Request {
            id: id.to_string(),
            unix: 0,
            input_tokens: 0,
            output_tokens: 0,
            prompt_ms: 0.0,
            decode_tokps: 0.0,
            finish_reason: String::new(),
            ssd_bytes: 0,
            ssd_bytes_per_token: 0.0,
            dma_wait_ms: 0.0,
            cpu_site_jobs: 0,
            drive_busy_pct: 0.0,
            vram_held: String::new(),
            have_completion: false,
            have_engagement: false,
            joined: false,
        }
    }
}

/// Seconds since the epoch from the log's leading ISO-8601 stamp.
///
/// A hand-rolled civil-days calculation, because a date library is an external crate
/// and `llm-hub`'s reasoning holds: a machine-readable file needs no `date` subprocess,
/// and the page turns seconds into "40 s" the same way.
fn epoch_of(line: &str) -> Option<u64> {
    // `2026-12-09T00:26:35.602758Z`
    let date = line.get(0..10)?;
    let time = line.get(11..19)?;
    let y: i64 = date.get(0..4)?.parse().ok()?;
    let m: i64 = date.get(5..7)?.parse().ok()?;
    let d: i64 = date.get(8..10)?.parse().ok()?;
    let hh: i64 = time.get(0..2)?.parse().ok()?;
    let mm: i64 = time.get(3..5)?.parse().ok()?;
    let ss: i64 = time.get(6..8)?.parse().ok()?;
    // Days from 1970-01-01 (Howard Hinnant's civil_from_days, inverted).
    let y0 = if m <= 2 { y - 1 } else { y };
    let era = if y0 >= 0 { y0 } else { y0 - 399 } / 400;
    let yoe = y0 - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some((days * 86400 + hh * 3600 + mm * 60 + ss).max(0) as u64)
}

/// One `key=value` pair, or none.
fn field(line: &str, key: &str) -> Option<String> {
    let pat = format!(" {key}=");
    let at = line.find(&pat)? + pat.len();
    let rest = &line[at..];
    let end = rest.find(' ').unwrap_or(rest.len());
    let v = &rest[..end];
    if v.is_empty() {
        return None;
    }
    Some(v.to_string())
}

fn num(line: &str, key: &str) -> f64 {
    field(line, key).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0)
}

fn tail(path: &str) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("{path}: {e}"))?;
    let len = f.metadata().map_err(|e| e.to_string())?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    if start > 0 {
        f.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
    }
    let mut buf = Vec::with_capacity((len - start) as usize + 1);
    f.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    // Drop a partial first line unless we read from the very start.
    Ok(if start > 0 {
        match text.find('\n') {
            Some(n) => text[n + 1..].to_string(),
            None => String::new(),
        }
    } else {
        text
    })
}

/// Read the tail and join the two lines by the engine's request id, newest first.
pub fn read(path: &str, limit: usize) -> Result<Vec<Request>, String> {
    let text = tail(path)?;
    let mut rows: Vec<Request> = Vec::new();
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();

    for line in text.lines() {
        if line.contains("chat completion finished") {
            let id = field(line, "completion.id")
                .and_then(|v| v.strip_prefix("chatcmpl-icn-").map(|s| s.to_string()))
                .unwrap_or_default();
            if id.is_empty() {
                continue;
            }
            // The same lookup the engagement branch makes; the two branches differ only in
            // *which* fields of the shared row they fill.
            let slot = match index.get(&id) {
                Some(i) => *i,
                None => {
                    index.insert(id.clone(), rows.len());
                    rows.push(Request::new(&id));
                    rows.len() - 1
                }
            };
            let r = &mut rows[slot];
            r.unix = epoch_of(line).unwrap_or(0);
            r.input_tokens = num(line, "input.tokens") as u64;
            r.output_tokens = num(line, "output.tokens") as u64;
            let pre = num(line, "prompt.ms");
            let dec = num(line, "decode.ms");
            r.prompt_ms = pre;
            r.decode_tokps = if dec > 0.0 { r.output_tokens as f64 / (dec / 1000.0) } else { 0.0 };
            r.finish_reason = field(line, "finish.reason")
                .map(|v| v.trim_matches('"').to_string())
                .unwrap_or_default();
            r.have_completion = true;
        } else if line.contains("expert engagement (request ") {
            let at = line.find("(request ").map(|i| i + 9).unwrap_or(0);
            let end = line[at..].find(')').unwrap_or(0);
            let id = line[at..at + end].to_string();
            if id.is_empty() {
                continue;
            }
            let slot = match index.get(&id) {
                Some(i) => *i,
                // The completion line rotated away, or has not been written yet.
                None => {
                    index.insert(id.clone(), rows.len());
                    rows.push(Request::new(&id));
                    rows.len() - 1
                }
            };
            let r = &mut rows[slot];
            r.ssd_bytes = num(line, "req_ssd_bytes_decode_burst") as u64;
            r.dma_wait_ms = num(line, "req_dma_wait_ms");
            r.cpu_site_jobs = num(line, "req_cpu_site_jobs") as u64;
            r.drive_busy_pct = num(line, "drive_busy_fraction") * 100.0;
            r.vram_held = field(line, "vram_held").unwrap_or_default();
            r.have_engagement = true;
        }
    }

    for r in rows.iter_mut() {
        // Both halves, in either order — not "the engagement line happened to arrive".
        r.joined = r.have_completion && r.have_engagement;
        r.ssd_bytes_per_token = if r.output_tokens > 0 {
            r.ssd_bytes as f64 / r.output_tokens as f64
        } else {
            0.0
        };
    }

    rows.sort_by(|a, b| b.unix.cmp(&a.unix).then_with(|| b.id.parse::<u64>().unwrap_or(0).cmp(&a.id.parse::<u64>().unwrap_or(0))));
    rows.truncate(limit);
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both lines verbatim from the box's `inference.log` (request 6, 2026-12-09), so a
    /// format change in the fixture would show up as a real parse failure rather than a
    /// test that agrees with the parser about a fiction.
    const COMPLETION: &str = "2026-12-09T13:13:18.000712Z  INFO                tokio-rt-worker magnitude_serving::chat: chat completion finished completion.id=chatcmpl-icn-6 model.id=hf:magnitudedev/Qwen4-35B-A3B-GGUF/NVFP4/Qwen4-35B-A3B-NVFP4-00001-of-00002.gguf finish.reason=\"tool_calls\" input.tokens=28165 output.tokens=105 prompt.ms=3531.617777 decode.ms=12679.544239";
    const ENGAGEMENT: &str = "2026-12-09T13:13:18.000428Z  WARN inference-worker-stderr-609248 magnitude_service_server::residency::worker: inference worker worker.pid=609248 2026-12-09T13:13:18.000413Z  INFO magnitude_executor::experts::watcher::residency: expert engagement (request 6): drive_busy_fraction=0.719 req_ssd_bytes_decode_burst=9372893184 req_dma_wait_ms=9606.071 req_cpu_site_jobs=253 vram_held=3264/3280";

    fn log_named(tag: &str, lines: &[&str]) -> String {
        let path = format!("/tmp/magnitude-monitor-test-{tag}-{}.log", std::process::id());
        std::fs::write(&path, lines.join("\n")).unwrap();
        path
    }

    /// The regression: the engagement line lands ~0.3 ms **first** on this engine, and the
    /// completion branch used to skip the `index` lookup, so the pair became two rows —
    /// one with no tokens (so both `tok/s` cells `—`) and one with no counters — and
    /// `--max-requests` truncated them. One row, every cell filled, in either order.
    #[test]
    fn joins_in_either_line_order() {
        for (tag, lines) in [
            ("engagement-first", &[ENGAGEMENT, COMPLETION]),
            ("completion-first", &[COMPLETION, ENGAGEMENT]),
        ] {
            let path = log_named(tag, lines);
            let rows = read(&path, 30).unwrap();
            std::fs::remove_file(&path).ok();
            assert_eq!(rows.len(), 1, "{tag}: the two lines became {} rows", rows.len());
            let r = &rows[0];
            assert_eq!(r.id, "6");
            assert!(r.joined, "{tag}: both halves were in the window");
            assert!(r.have_completion && r.have_engagement, "and each half says so");
            assert_eq!((r.input_tokens, r.output_tokens), (28165, 105));
            assert_eq!(r.unix, 1796821998, "the completion line's own stamp");
            assert!((r.decode_tokps - 8.28).abs() < 0.01, "105 / 12.679 s = {:.2}", r.decode_tokps);
            assert!((r.prompt_ms - 3531.618).abs() < 1e-3, "the reported milliseconds: {:.3}", r.prompt_ms);
            assert_eq!(r.cpu_site_jobs, 253);
            assert_eq!(r.vram_held, "3264/3280");
            // 9 372 893 184 B / 105 tokens — ~89 MB pulled off the drive per token, which
            // is the number `page.rs` renders as `89 MB` in the SSD/token column.
            assert!((r.ssd_bytes_per_token - 89_265_649.37).abs() < 1.0, "ssd bytes / output tokens");
        }
    }

    /// A hole is not a zero, in either direction: an engagement line whose completion line
    /// rotated out of the tail keeps its counters and says `joined=false`, and a completion
    /// with no engagement line keeps its `tok/s` and says the same.
    #[test]
    fn a_missing_half_is_a_hole_not_a_zero() {
        let path = log_named("engagement-only", &[ENGAGEMENT]);
        let rows = read(&path, 30).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].joined, "no completion line in the window");
        assert!(!rows[0].have_completion && rows[0].have_engagement, "which half arrived is recorded");
        assert_eq!((rows[0].input_tokens, rows[0].output_tokens), (0, 0), "so no tok/s either");
        assert_eq!(rows[0].cpu_site_jobs, 253, "what was read is still reported");
        assert_eq!(rows[0].unix, 0, "no completion line, no age — page.rs renders a dash");

        let path = log_named("completion-only", &[COMPLETION]);
        let rows = read(&path, 30).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].joined, "no engagement line in the window");
        assert!(rows[0].have_completion && !rows[0].have_engagement);
        assert_eq!(rows[0].output_tokens, 105);
        assert_eq!(rows[0].ssd_bytes, 0, "and `joined=false` is what makes the page dash it");
    }

    /// `id` is the engine's own counter and grows without bound, so `in`/`out`/age come
    /// from the completion line and never from whichever row arrived first.
    #[test]
    fn newest_first_across_ids() {
        let late = COMPLETION.replace("chatcmpl-icn-6", "chatcmpl-icn-7").replace(
            "2026-12-09T13:13:18.000712Z",
            "2026-12-09T13:20:00.000000Z",
        );
        let path = log_named("order", &[ENGAGEMENT, COMPLETION, &late]);
        let rows = read(&path, 30).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(
            rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["7", "6"],
            "newest first, and id 6 joined exactly once"
        );
        assert!(rows[1].joined && rows[1].output_tokens == 105);
    }
}
