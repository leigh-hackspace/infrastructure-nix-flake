//! The per-request numbers, read out of the engine's own log.
//!
//! ## Why the log and not a socket
//!
//! The app API answers the *plan* (`/api/v1/instances`: slots, bytes, `lastResize`) and
//! the *hardware*, but nothing on it answers "what did the last request run at". The
//! engine records that itself, on its own stdout-redirected log, in two lines per
//! request that belong together and are written seconds apart:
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
//! ## What is deliberately *not* derived here
//!
//! `decode_tokps` is the engine's number divided by the engine's milliseconds. No
//! queueing, no network, no first-token wait is folded in — the same discipline
//! `STRATA.md` uses when it says a completion's `usage` "is the request's own", and the
//! reason the `prefill_tokps` column is labelled as such rather than called "speed".
//!
//! ## Reading a tail, not a file
//!
//! `inference.log` is 7 MB per hour on a busy box (`~/.magnitude/logs/inference.log`
//! rotates at 10 MB). The reader seeks to `len - TAIL_BYTES` and drops the first,
//! partial line, so a probe costs a bounded read no matter how large the log grows.
//! `inference.log.1` is *not* read: a request that straddles a rotation would appear
//! with its completion line and not its engagement line, and a missing join is a hole
//! in a table a person may act on — `joined=false` says so on the row instead.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

const TAIL_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Request {
    pub id: String,
    pub unix: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub prefill_tokps: f64,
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
    /// True when both lines for this id were seen. A completion with no engagement
    /// line is a row with no counters, which is a different thing from a zero.
    pub joined: bool,
}

impl Request {
    fn new(id: &str) -> Request {
        Request {
            id: id.to_string(),
            unix: 0,
            input_tokens: 0,
            output_tokens: 0,
            prefill_tokps: 0.0,
            decode_tokps: 0.0,
            finish_reason: String::new(),
            ssd_bytes: 0,
            ssd_bytes_per_token: 0.0,
            dma_wait_ms: 0.0,
            cpu_site_jobs: 0,
            drive_busy_pct: 0.0,
            vram_held: String::new(),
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
            let mut r = Request::new(&id);
            r.unix = epoch_of(line).unwrap_or(0);
            r.input_tokens = num(line, "input.tokens") as u64;
            r.output_tokens = num(line, "output.tokens") as u64;
            let pre = num(line, "prompt.ms");
            let dec = num(line, "decode.ms");
            r.prefill_tokps = if pre > 0.0 { r.input_tokens as f64 / (pre / 1000.0) } else { 0.0 };
            r.decode_tokps = if dec > 0.0 { r.output_tokens as f64 / (dec / 1000.0) } else { 0.0 };
            r.finish_reason = field(line, "finish.reason")
                .map(|v| v.trim_matches('"').to_string())
                .unwrap_or_default();
            index.insert(id, rows.len());
            rows.push(r);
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
            r.joined = true;
        }
    }

    for r in rows.iter_mut() {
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
