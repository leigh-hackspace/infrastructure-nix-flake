//! The measured side: everything this process asks a socket or a subprocess.
//!
//! Three rules, and each has a reason in the fleet's own docs:
//!
//!   * **every wait is bounded** (AGENTS.md rule 11). `TcpStream::connect_timeout` for a
//!     connect, a read timeout on the DNS socket, `--max-time` on curl and a `timeout`
//!     wrapper around `ssh-keyscan` and `openssl`, so a box that answers nothing yields
//!     an answer ("it did not answer within N s") rather than a unit that hangs;
//!   * **TLS goes through `curl`** and `common-rs/llm`'s shared flag set, because
//!     `common-rs/http` refuses `https://` by design and a second curl flag list would be
//!     a second thing to keep honest (rule 2). Plain-HTTP LAN origins go through
//!     `common-rs/http`, which is that crate's own split;
//!   * **a scan is a measurement, never a pin.** `ssh_keyscan` returns what a box
//!     offered; the comparison against `common/ssh-known-hosts.nix` is in `check.rs`,
//!     because the rule that file states — never *trust* a scan — is about the pin, and
//!     the pin is the only truth here.
//!
//! Nothing in this module decides anything: it returns bytes, a status code, a refusal or
//! a timeout, and `verdict::verdict` is what turns those into `ok`/`fail`/`unknown`. That
//! separation is what makes the semantics testable without a network.

use common_llm::fetch;
use std::io::Write;
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::process::{Command, Stdio};
use std::str::FromStr;
use std::time::Duration;

/// How a TCP connect ended. Four states because the difference between the last two is
/// the most important distinction in this crate.
#[derive(Debug, Clone, PartialEq)]
pub enum Tcp {
    /// SYN, SYN-ACK: something is listening, or at least the address is owned.
    Connected,
    /// SYN, RST: **an answer.** The host is up and nothing listens on that port, which
    /// is a different fact from "we never heard from it" — and for an IPv6 address it is
    /// proof the address is owned by someone (see `verdict::verdict`'s `V6Reach` arm).
    Refused,
    /// Nothing came back inside the timeout. This is `unknown` for every family except
    /// the IPv6-ownership check, where a hang is precisely the fault being looked for.
    TimedOut,
    /// The address did not resolve or the socket could not be created at all.
    Failed(String),
}

/// A TCP connect to `address:port`, bounded by `timeout`.
///
/// Resolved through `ToSocketAddrs` on the *address* the flake declared, never a name:
/// every target in this crate is an `IpAddr` that came out of `common/hosts.nix` or
/// `common/dns-records.nix`, so no check depends on the resolver it is checking.
pub fn connect(address: &str, port: u16, timeout: Duration) -> Tcp {
    let ip = match IpAddr::from_str(address) {
        Ok(ip) => ip,
        Err(e) => return Tcp::Failed(format!("{address} is not an address: {e}")),
    };
    let sock = SocketAddr::new(ip, port);
    match TcpStream::connect_timeout(&sock, timeout) {
        Ok(_) => Tcp::Connected,
        Err(e) => match e.kind() {
            // ECONNREFUSED on Linux is an RST, i.e. a reply. Everything else that comes
            // back synchronously is a local failure (no route, no permission, invalid
            // address) and cannot support a claim about the remote box.
            std::io::ErrorKind::ConnectionRefused => Tcp::Refused,
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => Tcp::TimedOut,
            _ => Tcp::Failed(format!("{}", e.kind())),
        },
    }
}

/// What an HTTP(S) GET returned. `code` is what the server sent, including the `000`
/// `common-rs/llm` uses when curl could not start.
#[derive(Debug)]
pub struct Http {
    pub code: u16,
    pub error: Option<String>,
}

/// One HTTPS GET through the front door. `common-rs/llm::fetch` supplies the flag set
/// (`-sS -m N -w '\n%{http_code}'`) so a 502's body is kept rather than thrown away by
/// `--fail`, which is the reason that crate parses the code off stdout.
pub fn https(curl: &str, url: &str, timeout: Duration) -> Http {
    let f = fetch(curl, url, timeout.as_secs());
    let code: u16 = f.code.parse().unwrap_or(0);
    // A status line is an **answer**, whatever it says. `common-rs/llm::fetch` is written
    // for callers that want a 2xx body, so it fills `error` with `HTTP 404` for anything
    // outside 2xx — correct for them, wrong here, because the census asks whether the
    // **door routed the name**, and a 404 proves it did: the name resolved, TLS completed,
    // the upstream produced a response. Measured 2026-12-03 on the first pass, where that
    // shape turned 15 served vhosts into `unknown` and hid the one distinction that matters
    // — a 4xx answered by the upstream against a 502 from the door itself.
    //
    // Only `000` (no status at all) is a failure to ask, and then `error` is the reason.
    Http {
        code,
        error: if code >= 100 { None } else { f.error },
    }
}

/// The lines `ssh-keyscan` printed, as `(key type, base64 blob)` pairs.
#[derive(Debug, Default)]
pub struct Scanned {
    pub keys: Vec<(String, String)>,
    pub error: Option<String>,
}

/// Ask a box which host keys it offers.
///
/// `ssh-keyscan -T <secs> -t <type>` is used rather than a handshake library because the
/// alternative is a TLS-less, KEX-doing ssh client written here, and the fleet already
/// has one: OpenSSH. The process is wrapped in `timeout` so a box that accepts the TCP
/// connection and then says nothing cannot pin a probe unit open (rule 11), and stderr
/// is discarded rather than reported: `ssh-keyscan` warns about *other* hosts' keys on a
/// multi-name row, which is noise, and the exit status is the verdict.
pub fn ssh_keyscan(ssh_keyscan: &str, timeout_bin: &str, address: &str, key_type: &str, timeout: Duration) -> Scanned {
    let secs = timeout.as_secs().max(1).to_string();
    let out = Command::new(timeout_bin)
        .args(["-k", "2", &secs, ssh_keyscan, "-T", &secs, "-t", key_type, address])
        .stderr(Stdio::null())
        .output();
    match out {
        Err(e) => Scanned {
            keys: Vec::new(),
            error: Some(format!("{ssh_keyscan} could not start: {e}")),
        },
        Ok(o) => {
            let mut keys = Vec::new();
            for line in String::from_utf8_lossy(&o.stdout).lines() {
                // `<host> <type> <base64>` — or `<host>:<port> <type> <base64>`.
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() == 3 {
                    keys.push((parts[1].to_string(), parts[2].to_string()));
                }
            }
            if keys.is_empty() && o.status.success() {
                // An empty stdout with exit 0 is "nothing answered", not "we failed":
                // the caller reports `unknown` and the evidence says so.
                return Scanned {
                    keys,
                    error: Some("no key offered".into()),
                };
            }
            Scanned {
                // `keys` is moved into the struct below, so the emptiness test has to be
                // taken before the move — `error:` is evaluated after `keys` in field order.
                error: if keys.is_empty() {
                    Some(format!("{} exited {}", ssh_keyscan, o.status.code().unwrap_or(-1)))
                } else {
                    None
                },
                keys,
            }
        }
    }
}

/// A certificate's `notAfter`, and how many whole days are left.
#[derive(Debug)]
pub struct Cert {
    pub not_after_unix: u64,
    pub error: Option<String>,
}

/// The leaf certificate the address presents for `sni`, and when it stops being valid.
///
/// Two `openssl` calls: `s_client` to make the handshake and print the chain, then
/// `x509 -noout -enddate` on **the first PEM block only** — the leaf, because the chain's
/// next block is an intermediate whose expiry says nothing about the name. The `sni` is
/// what makes the answer checkable by hand: it is in the row's provenance, and it is the
/// SNI the door routes on.
/// `openssl s_client -connect`'s `host:port` argument.
///
/// An IPv6 literal contains the separator the argument is split on, so `2001:8b0:1d14:225::1:443`
/// is neither a host nor a port and `s_client` prints no chain at all. The resulting error —
/// "s_client printed no certificate" — is indistinguishable from the fault the row exists to
/// catch, which is how both of the door's IPv6 rows came to be red on the first pass while
/// `openssl s_client -connect [2001:8b0:1d14:225::1]:443` completed the handshake and printed
/// `subject=CN=*.ai.leighhack.org` on the same box seconds later. Bracketing is what every
/// other caller of an `addr:port` string here already does for the same reason (`v6`'s
/// `connect [addr]:22`).
pub fn connect_target(address: &str, port: u16) -> String {
    if address.contains(':') {
        format!("[{address}]:{port}")
    } else {
        format!("{address}:{port}")
    }
}

pub fn cert(openssl: &str, timeout_bin: &str, address: &str, sni: &str, port: u16, timeout: Duration) -> Cert {
    let target = connect_target(address, port);
    let secs = timeout.as_secs().max(1).to_string();
    let out = Command::new(timeout_bin)
        .args(["-k", "2", &secs, openssl, "s_client", "-servername", sni, "-connect", &target])
        .stdin(Stdio::null())
        .output();
    let stdout = match out {
        Err(e) => return Cert::failed(format!("{openssl} s_client could not start: {e}")),
        Ok(o) => String::from_utf8_lossy(&o.stdout).to_string(),
    };
    let pem = match first_pem_block(&stdout) {
        Some(p) => p,
        None => return Cert::failed("s_client printed no certificate".into()),
    };
    let x509 = Command::new(timeout_bin)
        .args(["-k", "2", &secs, openssl, "x509", "-noout", "-enddate"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn();
    let mut child = match x509 {
        Err(e) => return Cert::failed(format!("{openssl} x509 could not start: {e}")),
        Ok(c) => c,
    };
    {
        let mut stdin = match child.stdin.take() {
            Some(s) => s,
            None => return Cert::failed("cannot pipe the certificate to x509".into()),
        };
        // The block is ~1.5 KB, well inside the 64 KiB pipe buffer, so writing before
        // reading cannot deadlock.
        let _ = stdin.write_all(pem.as_bytes());
    }
    let read = child.wait_with_output();
    let out = match read {
        Err(e) => return Cert::failed(format!("{openssl} x509 failed: {e}")),
        Ok(o) => String::from_utf8_lossy(&o.stdout).to_string(),
    };
    // `notAfter=Nov 30 12:00:00 2026 GMT`
    let value = match out.trim().strip_prefix("notAfter=") {
        Some(v) => v.trim(),
        None => return Cert::failed(format!("no notAfter in `{}`", out.trim())),
    };
    match parse_gmt(value) {
        Some(secs) => Cert {
            not_after_unix: secs,
            error: None,
        },
        None => Cert::failed(format!("cannot read the date in `{value}`")),
    }
}

impl Cert {
    fn failed(error: String) -> Cert {
        Cert {
            not_after_unix: 0,
            error: Some(error),
        }
    }
}

/// The first `-----BEGIN CERTIFICATE----- … -----END CERTIFICATE-----` block, with its
/// newlines, as `openssl x509` wants it.
fn first_pem_block(text: &str) -> Option<String> {
    let begin = "-----BEGIN CERTIFICATE-----";
    let end = "-----END CERTIFICATE-----";
    let start = text.find(begin)?;
    let rest = &text[start..];
    let stop = rest.find(end)? + end.len();
    Some(format!("{}\n", &rest[..stop]))
}

/// `Nov 30 12:00:00 2026 GMT` → whole seconds since the epoch.
///
/// `days_from_civil` is Howard Hinnant's algorithm (the same one `gmtime` implements):
/// integer-only, no timezone database, and correct across the 1583..9999 range — which is
/// more than enough for a certificate, and cheaper than a date crate in the workspace
/// lock. GMT is assumed because that is what `-enddate` prints.
pub fn parse_gmt(value: &str) -> Option<u64> {
    let parts: Vec<&str> = value.split_whitespace().collect();
    if parts.len() != 5 || parts[4] != "GMT" {
        return None;
    }
    let month = month(parts[0])?;
    let day: u64 = parts[1].parse().ok()?;
    let clock: Vec<u64> = parts[2].split(':').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let year: i64 = parts[3].parse().ok()?;
    if clock.len() != 3 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some((days as u64) * 86_400 + clock[0] * 3600 + clock[1] * 60 + clock[2])
}

fn month(name: &str) -> Option<u32> {
    Some(match name {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    })
}

/// Days between 1970-01-01 and `y-m-d`, for `y` in 1..9999 (Howard Hinnant, `civil_from_days`' inverse).
pub(crate) fn days_from_civil(y: i64, m: u32, d: u64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Whole seconds since the epoch → `YYYY-MM-DD`, UTC.
///
/// `civil_from_days` is Hinnant's `days_from_civil` inverse, so the two agree by
/// construction and `epoch_date(parse_gmt(x)) == x`'s date half is a testable pair. Used
/// for a certificate's evidence line, where "valid until 2027-01-15" is actionable and
/// "valid for 40 d" is not — the row carries both.
pub fn epoch_date(unix: u64) -> String {
    let z = (unix as i64) / 86_400 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    // The inverse of `days_from_civil`'s `doy`, term for term: `days_from_civil` builds
    // `doe = yoe*365 + yoe/4 - yoe/100 + doy`, so `doy` is `doe` minus that year part.
    // (Hinnant's `civil_from_days` writes the same quantity as `doe - (153*yoe+2)/5`
    // under a different era decomposition; spelling out the inverse of *this* file's
    // forward function is what makes `epoch_date(parse(x)) == x`'s date half true.)
    let doy = doe - (yoe * 365 + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// The address list a name's declared set can be compared against, normalised the same
/// way for both sides of a comparison: parsed and re-emitted by `IpAddr`, so `2001:08b0:…`
/// and `2001:8b0:…` are the same string and `10.3.1.23` never differs from `010.3.1.23`.
/// An address that does not parse is dropped and reported by the caller as unusable.
pub fn normalise_addrs(list: &[String]) -> Vec<String> {
    list.iter()
        .filter_map(|a| IpAddr::from_str(a).ok().map(|i| i.to_string()))
        .collect()
}

/// Sort and de-duplicate a measured set, so two answers in a different order compare
/// equal. Order is not a fact about a DNS answer; the set is.
pub fn set_of(mut addrs: Vec<String>) -> Vec<String> {
    addrs.sort();
    addrs.dedup();
    addrs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_connect_is_an_answer_and_a_timeout_is_not() {
        // Port 1 on loopback answers RST immediately: that is `Refused`, an answer about
        // the box, and not `TimedOut`, which says only that nothing said anything.
        let t = connect("127.0.0.1", 1, Duration::from_millis(500));
        assert_eq!(t, Tcp::Refused, "an RST is a reply: {t:?}");
        // An unroutable address on a LAN box fails synchronously (`Failed`, "no route")
        // rather than hanging: either way the call returns inside its bound.
        let t = connect("203.0.113.1", 9, Duration::from_millis(200));
        assert!(matches!(t, Tcp::TimedOut | Tcp::Failed(_)), "{t:?}");
    }

    #[test]
    fn an_invalid_address_never_reaches_a_socket() {
        assert!(matches!(connect("nope", 22, Duration::from_secs(1)), Tcp::Failed(_)));
    }

    #[test]
    fn days_from_civil_matches_known_epochs() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 1, 1), 10_957);
        assert_eq!(days_from_civil(2024, 2, 29), 19_782, "a leap day");
        assert_eq!(days_from_civil(2023, 3, 1), 19_417, "the day after a non-leap Feb");
        assert_eq!(days_from_civil(2026, 12, 3), 20_790);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017, "the century leap-year rule");
        assert_eq!(days_from_civil(1900, 3, 1), -25_508, "and the exception to it");
    }

    #[test]
    fn parses_an_openssl_enddate() {
        assert_eq!(parse_gmt("Jan  1 00:00:00 1970 GMT"), Some(0));
        assert_eq!(parse_gmt("Dec 31 23:59:59 2099 GMT"), Some(4_102_444_799));
        // `Dec  5` (two spaces, a right-aligned day) splits the same way.
        assert_eq!(parse_gmt("Dec  5 12:00:00 2026 GMT"), Some(1_796_472_000));
        assert_eq!(parse_gmt("Nov 30 12:00:00 2026 GMT"), Some(1_796_040_000));
        assert_eq!(parse_gmt("30 Nov 2026"), None, "not the openssl form");
        assert_eq!(parse_gmt("Nov 30 12:00:00 2026 UTC"), None, "not GMT");
    }

    #[test]
    fn takes_the_leaf_pem_block_and_not_the_chain() {
        let text = "CONNECTED(00000003)\n---\n-----BEGIN CERTIFICATE-----\nMIIB leaf\n-----END CERTIFICATE-----\n-----BEGIN CERTIFICATE-----\nMIIB intermediate\n-----END CERTIFICATE-----\n";
        assert_eq!(
            first_pem_block(text).as_deref(),
            Some("-----BEGIN CERTIFICATE-----\nMIIB leaf\n-----END CERTIFICATE-----\n")
        );
        assert_eq!(first_pem_block("no certificate here"), None);
    }

    #[test]
    fn normalising_an_addrs_set_collapses_spellings_and_orders() {
        assert_eq!(
            set_of(normalise_addrs(&[
                "2001:08b0:1d14:225::1".into(),
                "10.3.1.1".into(),
                "fd99::1".into(),
                "10.3.1.1".into(),
                "nonsense".into(),
            ])),
            vec!["10.3.1.1", "2001:8b0:1d14:225::1", "fd99::1"],
            "the IPv6 spelling normalises, the junk drops, the set orders"
        );
    }

    #[test]
    fn epoch_date_round_trips_the_civil_functions() {
        assert_eq!(epoch_date(0), "1970-01-01");
        assert_eq!(epoch_date(10_957 * 86_400), "2000-01-01");
        assert_eq!(epoch_date(20_790 * 86_400), "2026-12-03");
        assert_eq!(epoch_date(1_796_040_000), "2026-11-30");
        assert_eq!(epoch_date(4_102_444_799), "2099-12-31");
        // The pair is the test: parse a date, render it back, and it is the same day.
        for secs in [0u64, 1_000_000_000, 1_796_040_000, 4_102_444_799] {
            let day = (secs as i64) / 86_400;
            assert_eq!(
                days_from_civil(
                    epoch_date(secs)[0..4].parse().unwrap(),
                    epoch_date(secs)[5..7].parse().unwrap(),
                    epoch_date(secs)[8..10].parse().unwrap(),
                ),
                day,
                "{secs}"
            );
        }
    }

    #[test]
    fn an_ipv6_literal_is_bracketed_before_it_reaches_an_addr_port_argument() {
        assert_eq!(connect_target("10.3.1.1", 443), "10.3.1.1:443");
        assert_eq!(connect_target("2001:8b0:1d14:225::1", 443), "[2001:8b0:1d14:225::1]:443");
        assert_eq!(connect_target("fd99:dead:beef:225d::1", 443), "[fd99:dead:beef:225d::1]:443");
        // The unbracketed form is the bug: it is what the first pass sent, and `s_client`
        // answers it with no certificate rather than with an error, which is why it read as
        // a network finding instead of a malformed argument.
        assert_ne!(connect_target("2001:8b0:1d14:225::1", 443), "2001:8b0:1d14:225::1:443");
    }

}
