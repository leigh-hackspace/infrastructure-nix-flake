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
    loop {
        match std::io::Read::read(&mut stream, &mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n.min(budget.saturating_sub(buf.len()))]);
                if buf.len() >= budget {
                    break;
                }
            }
            // A read timeout here is the "answered a status line, then went
            // quiet" shape: whatever arrived is kept, and the verdict below is
            // made from it (a non-2xx or absent status line is a failure).
            Err(_) => break,
        }
    }
    let head = String::from_utf8_lossy(&buf);
    let line = head.lines().next().unwrap_or("");
    if line.is_empty() {
        return Got {
            dial: Dial::refused("no status line (connection closed before any answer)".into()),
            body: buf,
        };
    }
    Got {
        dial: parse_status_line(line.as_bytes()),
        body: buf,
    }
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