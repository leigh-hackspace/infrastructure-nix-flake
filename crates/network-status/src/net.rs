//! The bounded HTTP GET primitives — one implementation, two callers.
//!
//! `servers.rs` dials each target's own status dashboard (`:8088/api/status`) and
//! only needs the status line; `health.rs` pulls each box's node_exporter
//! (`:9100/metrics`) and needs the body.  The plan in `docs/follow-ups.md`
//! (2026-12-01) asked for one bounded GET primitive with a path and a body budget
//! rather than a second dialler, and this file is where it lives — including the
//! `Dial` record, so the "a refused dial must never be read as a dead box" rule is
//! stated once, beside the code that produces the refusal.
//!
//! Bounded is the point: this runs on every poll and a box that has gone dark must
//! not hold the whole answer hostage.  A dead box answers nothing, times out, or
//! refuses with a refused connection — every one of those is an answer, printed
//! here in the kernel's own words and turned into nothing but a failure.

use std::io::Write as _;
use std::net::{IpAddr, TcpStream};
use std::time::Duration;

/// One dial, as the page reports it. `ok` means the HTTP status line parsed
/// with a 2xx code; `error` carries the OS's own words otherwise.
#[derive(Clone, Debug)]
pub struct Dial {
    pub attempted: bool,
    pub ok: bool,
    pub http_status: Option<u16>,
    pub error: Option<String>,
}

impl Dial {
    /// The dial's own thread died.  Not the same as a box that refused: it is
    /// a fault here, and said as one rather than counted as a reply or as a
    /// timeout.
    pub fn crashed() -> Self {
        Dial {
            attempted: true,
            ok: false,
            http_status: None,
            error: Some("the dial's own thread died".into()),
        }
    }

    pub fn not_attempted() -> Self {
        Dial {
            attempted: false,
            ok: false,
            http_status: None,
            error: None,
        }
    }

    fn refused(error: String) -> Self {
        Dial {
            attempted: true,
            ok: false,
            http_status: None,
            error: Some(error),
        }
    }

    fn status(code: u16) -> Self {
        Dial {
            attempted: true,
            ok: (200..300).contains(&code),
            http_status: Some(code),
            error: if (200..300).contains(&code) {
                None
            } else {
                Some(format!("HTTP {code}"))
            },
        }
    }

    fn unparseable(line: &str) -> Self {
        Dial {
            attempted: true,
            ok: false,
            http_status: None,
            error: Some(format!("could not parse status line: {line:?}")),
        }
    }
}

/// A successful GET: the status line's verdict and the body up to the budget.
pub struct Got {
    pub dial: Dial,
    pub body: Vec<u8>,
}

/// `GET http://<ip>:<port><path>` with a body budget in bytes.
///
/// The read stops at the budget rather than at the headers, which is the one
/// difference from the old status-only dial: the metrics scrape is the body.  A
/// box that answers a status line and then goes quiet is still a failure — the
/// read timeout ends the loop and a non-2xx verdict is what the caller sees.
pub fn get(ip: IpAddr, port: u16, path: &str, timeout: Duration, budget: usize) -> Got {
    let addr = std::net::SocketAddr::new(ip, port);
    let ip_str = ip.to_string();
    let mut stream = match TcpStream::connect_timeout(&addr, timeout) {
        Ok(s) => s,
        Err(e) => {
            return Got {
                dial: Dial::refused(format!("connect: {e}")),
                body: Vec::new(),
            }
        }
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let req = format!("GET {path} HTTP/1.1\r\nHost: {ip_str}\r\nConnection: close\r\n\r\n");
    if stream.write_all(req.as_bytes()).is_err() {
        return Got {
            dial: Dial::refused("write: could not send the request".into()),
            body: Vec::new(),
        };
    }
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    // The raw read carries the chunk framing too (node_exporter answers
    // `Transfer-Encoding: chunked`, measured 2026-12-08), so the cap is the
    // budget plus slack for the framing; `dechunk` below trims the body to
    // the budget proper. A budget that capped the *raw* read instead would
    // truncate a body the framing has barely started.
    let raw_cap = budget + 128 * 1024;
    loop {
        match std::io::Read::read(&mut stream, &mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n.min(raw_cap.saturating_sub(buf.len()))]);
                if buf.len() >= raw_cap {
                    break;
                }
            }
            // A read timeout here is the "answered a status line, then went
            // quiet" shape: whatever arrived is kept, and the verdict below is
            // made from it (a non-2xx or absent status line is a failure).
            Err(_) => break,
        }
    }
    // Split the head from the body at the first blank line. The status line is
    // parsed from the head; the body is decoded off the framing the headers
    // describe, so a chunked answer's hex sizes never reach the parser — they
    // used to, and a metric line that happened to land on a chunk boundary was
    // split in two, consistently, scrape after scrape (which is why one
    // specific sample could be null forever while its neighbours parsed).
    let sep = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|p| p + 4);
    let (head, body) = match sep {
        Some(p) => (&buf[..p], &buf[p..]),
        None => (&buf[..0], &buf[..0]),
    };
    let head_text = String::from_utf8_lossy(head);
    let line = head_text.lines().next().unwrap_or("");
    if line.is_empty() {
        return Got {
            dial: Dial::refused("no status line (connection closed before any answer)".into()),
            body: Vec::new(),
        };
    }
    let body = if head_text.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        dechunk(body, budget)
    } else {
        body[..body.len().min(budget)].to_vec()
    };
    Got {
        dial: parse_status_line(line.as_bytes()),
        body,
    }
}

/// Decode chunked transfer framing up to `budget` bytes of *decoded* body.
/// A stream that ends mid-chunk (the read timeout's shape) yields what
/// arrived: the caller's verdict is made from the parse, not from here.
fn dechunk(data: &[u8], budget: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() && out.len() < budget {
        // The chunk-size line, up to its CRLF, extensions after a `;`.
        let Some(nl) = data[i..].windows(2).position(|w| w == b"\r\n").map(|p| i + p) else {
            break;
        };
        let size_line = String::from_utf8_lossy(&data[i..nl]);
        let size_line = size_line.split(';').next().unwrap_or("").trim();
        let Ok(size) = usize::from_str_radix(size_line, 16) else {
            break;
        };
        if size == 0 {
            break;
        }
        i = nl + 2;
        // A chunk whose declared size has not fully arrived is not a sample:
        // a half-read line is the torn-write shape this crate refuses
        // elsewhere, so the stream stops here and yields what arrived before.
        if data.len() < i + size {
            break;
        }
        let take = size.min(budget - out.len());
        out.extend_from_slice(&data[i..i + take]);
        i += size;
        // The CRLF that closes the chunk's data.
        if data.get(i..i + 2) == Some(b"\r\n") {
            i += 2;
        }
    }
    out
}

/// The status dashboard dial: attempted, answered, or refused with the OS's words.
pub fn dial(ip: IpAddr, port: u16, timeout: Duration) -> Dial {
    let got = get(ip, port, "/api/status", timeout, 4096);
    got.dial
}

fn parse_status_line(line: &[u8]) -> Dial {
    let line = String::from_utf8_lossy(line);
    let mut parts = line.split_whitespace();
    let _version = parts.next();
    let code: Option<u16> = parts.next().and_then(|s| s.parse().ok());
    match code {
        Some(c) => Dial::status(c),
        None => Dial::unparseable(&line),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dechunk_removes_the_framing_and_respects_the_budget() {
        // The exact shape node_exporter sends (measured 2026-12-08): hex size,
        // CRLF, data, CRLF, repeat, then the terminating 0-chunk. The framing
        // bytes must never reach the parse — a metric line split by a chunk
        // boundary used to be null forever while its neighbours parsed.
        let framed = b"2d\r\nnode_memory_MemTotal_bytes 1.6637935616e+10\r\n\r\n\
                      10\r\nnode_load1 2.8\r\n\r\n0\r\n\r\n";
        let out = dechunk(framed, 4096);
        let text = String::from_utf8_lossy(&out);
        assert_eq!(
            text,
            "node_memory_MemTotal_bytes 1.6637935616e+10\r\nnode_load1 2.8\r\n"
        );
        // A budget stops the decoded body, not the framing: a truncated read
        // is the timeout's shape and the parse makes the verdict from what it
        // got.
        let trimmed = dechunk(framed, 10);
        assert_eq!(trimmed.len(), 10);
        // A stream that ends mid-chunk yields what arrived, and nothing else.
        let torn = dechunk(b"2d\r\nnode_load1 2.8\r\n", 4096);
        assert!(torn.is_empty(), "a chunk whose data never arrived is not a sample");
    }

    #[test]
    fn dial_reports_refusal_rather_than_guessing() {
        // Nothing should be listening on this port on loopback; the dial must
        // report a failure, not invent a status.
        let d = dial("127.0.0.1".parse().unwrap(), 1, Duration::from_millis(200));
        assert!(d.attempted);
        assert!(!d.ok);
        assert!(d.http_status.is_none());
        assert!(d.error.is_some());
    }
}