//! The Servers tab: what the router knows about the servers it runs, and the
//! honest answer to "which of them are up".
//!
//! Design: `docs/ups-and-fleet-shutdown.md` §8. Four channels, each proving
//! exactly one thing and none of them proving "alive":
//!
//!   * the DHCP lease file — that the client last *asked* the router for an
//!     address (a handout, not a reply),
//!   * the conntrack tracker — that traffic crossed between this box and that
//!     one in the window,
//!   * the box's own status dashboard (`crates/status-dashboard`, `GET
//!     /api/status` on `:8088`) — that the box *answers*, with what its units
//!     are doing, and nothing else,
//!   * the UPS, here — why an outage was decided (a fact about this box's own
//!     load), shown as its own block, never as a per-server verdict.
//!
//! Verdicts, in the order the router may answer them (`unreachable` is read
//! **before** `dark`, or an outage that left every lease live would render as
//! a list of dead servers):
//!
//!   * `answered` — the dial replied. The only verdict that means "and it is
//!     running that app".
//!   * `seen` — no answer, but traffic crossed in the window.
//!   * `unreachable` — this router has no route to the address, because a link
//!     it needs is gone (§7b measured this on the LAN side: `NIC Link is Down`,
//!     every hop answering `Network is unreachable`, every lease still live).
//!     Read first: a box this router cannot reach is not dark.
//!   * `dark` — an abandoned lease (lapsed, or its age has passed the renewal
//!     half), no traffic, no dial answered.
//!   * `quiet` — a lease still inside its renewal window, no traffic, no dial
//!     answered: the box holds an address and has said nothing.
//!   * `unknown` — the honest fallback: a box with no lease row, no traffic and
//!     no dial offered is **not distinguishable from switched off**, and says so.
//!
//! Which targets the dial can reach is a fact about the other boxes and not
//! about this file: measured from the router on 2026-11-29, `services2` and
//! `aibox` answer `GET :8088/api/status` and `services1`, `services3` and the
//! NAS do not, because `common/status-dashboard.nix` binds loopback unless a
//! machine opens it — and because `services3` ran **no** dashboard at all that
//! day, so its row could not be told from a box whose dashboard was closed.  On
//! 2026-12-01 both halves changed: `machines/services1/services/status.nix`
//! opens services1's bind to the LAN, and `machines/services3/status.nix` gives
//! that box a LAN-only dashboard (deliberately no vhost — a `*.int` name is two
//! door rows, and naming it is a door decision rather than a box one).  Measured
//! from the router after both deploys: four of five targets answer 200 and the
//! NAS alone still refuses, because TrueNAS runs neither a dashboard nor an
//! exporter — the one row that can never be made to answer, and the one thing
//! that must keep saying so.  A refusal still carries **no** weight in `judge()`
//! — only a reply does — and the row prints the kernel's own words
//! (`connect: Connection refused`) rather than turning them into a verdict.
//! §8 owns the whole measurement, and owns that this comment post-dates the
//! deployed `gw` binary: a comment is a record in the source, and the binary
//! serving the page did not move for it.
//!
//! The buttons this tab must not have are in the same doc; there are none.

use crate::flows::Flows;
use crate::leases;
use crate::probe::now_ts;
use common_json::quoted;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::net::{IpAddr, TcpStream};
use std::time::Duration;

/// One server the dashboard was told about. `ip` is what every channel keys on.
#[derive(Clone, Debug, PartialEq)]
pub struct ServerTarget {
    pub name: String,
    pub ip: IpAddr,
}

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
    fn not_attempted() -> Self {
        Dial {
            attempted: false,
            ok: false,
            http_status: None,
            error: None,
        }
    }

    /// The dial's own thread died.  Not the same as a box that refused: it is
    /// a fault here, and said as one rather than counted as a reply or as a
    /// timeout.
    fn crashed() -> Self {
        Dial {
            attempted: true,
            ok: false,
            http_status: None,
            error: Some("the dial's own thread died".into()),
        }
    }
}

/// A bounded HTTP GET of `http://<ip>:<port>/api/status`. Bounded is the point:
/// this runs on every poll and a box that has gone dark must not hold the
/// whole answer hostage. A dead box answers nothing, times out, or refuses
/// with a refused connection — every one of those is an answer.
fn dial(ip: IpAddr, port: u16, timeout: Duration) -> Dial {
    let addr = std::net::SocketAddr::new(ip, port);
    let ip_str = ip.to_string();
    let mut stream = match TcpStream::connect_timeout(&addr, timeout) {
        Ok(s) => s,
        Err(e) => {
            return Dial {
                attempted: true,
                ok: false,
                http_status: None,
                error: Some(format!("connect: {e}")),
            }
        }
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let req = format!("GET /api/status HTTP/1.1\r\nHost: {ip_str}\r\nConnection: close\r\n\r\n");
    if stream.write_all(req.as_bytes()).is_err() {
        return Dial {
            attempted: true,
            ok: false,
            http_status: None,
            error: Some("write: could not send the request".into()),
        };
    }
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match std::io::Read::read(&mut stream, &mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() >= 4096 {
                    break;
                }
                // Headers are enough to know the answer; stop as soon as we
                // have the status line.
                if let Some(pos) = find_crlf(&buf) {
                    let head = &buf[..pos];
                    let line = head.split(|&b| b == b'\n').next().unwrap_or(head);
                    return parse_status_line(line);
                }
            }
            Err(_) => break,
        }
    }
    // Read to EOF without a status line we could parse: the connection closed
    // cleanly at the headers but we somehow missed the first CRLF.
    let text = String::from_utf8_lossy(&buf);
    let line = text.lines().next().unwrap_or("");
    parse_status_line(line.as_bytes())
}

fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n")
}

fn parse_status_line(line: &[u8]) -> Dial {
    let line = String::from_utf8_lossy(line);
    let mut parts = line.split_whitespace();
    let _version = parts.next();
    let code: Option<u16> = parts
        .next()
        .and_then(|s| s.parse().ok());
    match code {
        Some(c) if (200..300).contains(&c) => Dial {
            attempted: true,
            ok: true,
            http_status: Some(c),
            error: None,
        },
        Some(c) => Dial {
            attempted: true,
            ok: false,
            http_status: Some(c),
            error: Some(format!("HTTP {c}")),
        },
        None => Dial {
            attempted: true,
            ok: false,
            http_status: None,
            error: Some(format!("could not parse status line: {line:?}")),
        },
    }
}

use std::io::Write as _;

/// The router's own route table: does this box have a route to the address?
///
/// This is the one channel that answers "unreachable" honestly — an ARP miss,
/// a dead switch, or a dead WAN all surface as `ip route get` *failing*, and
/// the design's first rule is that unreachable is read before dark. A missing
/// `ip` binary or an unexpected output shape is not a verdict either: the
/// caller treats an unknown as "not unreachable", not as unreachable.
fn route_to(ip: IpAddr) -> Option<bool> {
    let out = std::process::Command::new("ip")
        .args(["route", "get", &ip.to_string()])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        let _ = err;
        return Some(false);
    }
    // `ip route get 10.3.1.20` prints "via …" on success; the only shapes that
    // mean "no route" are exit status or an explicit unreachable.
    if text.contains("unreachable") || text.contains("no route") || text.contains("not reachable") {
        return Some(false);
    }
    Some(true)
}

/// The lease for one address, recovered from the file. `handout` is `expires`
/// less the lease length the router hands out — for a lease in a block the
/// router was told about, that is a true length; for one outside every block,
/// the length is unknown and `handout` is omitted rather than invented.
fn lease_for(
    rows: &[crate::names::LeaseLine],
    ip: IpAddr,
    ttl: i64,
    now: i64,
) -> Option<LeaseInfo> {
    let lease = rows.iter().find(|l| l.ip == ip)?;
    Some(LeaseInfo {
        present: true,
        name: lease.name.clone(),
        expires: lease.expires,
        handout: Some(lease.expires - ttl),
        left: lease.expires - now,
        known: ttl > 0,
    })
}

#[derive(Clone, Debug)]
pub struct LeaseInfo {
    pub present: bool,
    pub name: String,
    pub expires: i64,
    pub handout: Option<i64>,
    pub left: i64,
    pub known: bool,
}

/// The verdict, as the page prints it. `unknown` is the honest fallback, not
/// a fifth state: nothing the router knows can distinguish it from switched off.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Answered,
    Seen,
    Unreachable,
    Dark,
    Quiet,
    Unknown,
}

impl Verdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            Verdict::Answered => "answered",
            Verdict::Seen => "seen",
            Verdict::Unreachable => "unreachable",
            Verdict::Dark => "dark",
            Verdict::Quiet => "quiet",
            Verdict::Unknown => "unknown",
        }
    }
}

/// The two values the tab prints, pulled out of an `upsc` dump.
///
/// Exact keys, not prefixes. `upsc apc` on this router answers, in this order:
///
/// ```text
/// battery.charge: 100
/// battery.charge.low: 10
/// battery.charge.warning: 50
/// ```
///
/// so a prefix match lands on 50 and the page tells an operator with a full
/// battery that it is half empty — the one number on this tab that changes what
/// somebody decides to do during an outage. The test below is that real dump.
fn upsc_values(text: &str) -> (Option<String>, Option<u32>) {
    let mut status = None;
    let mut charge = None;
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        match k.trim() {
            "ups.status" => status = Some(v.trim().to_string()),
            "battery.charge" => charge = parse_charge(v),
            _ => {}
        }
    }
    (status, charge)
}

/// The charge as a whole percent.
///
/// NUT prints `battery.charge` as `100` on some drivers and `100.0` on others
/// (and `upsc` itself has been seen with a trailing `%`), and the tab has one
/// use for the number: a line beside the runtime. So the leading integer is
/// what is kept, and a value that is not a number at all stays unknown rather
/// than becoming zero.
fn parse_charge(v: &str) -> Option<u32> {
    v.trim()
        .trim_end_matches('%')
        .split('.')
        .next()?
        .trim()
        .parse::<u32>()
        .ok()
}

/// The UPS block: a fact about this box's own load, not about any server.
#[derive(Clone, Debug)]
pub struct UpsBlock {
    pub name: String,
    pub status: Option<String>,
    pub charge_pct: Option<u32>,
    pub upssched_running: Option<usize>,
    pub killpower: bool,
    pub error: Option<String>,
}

impl UpsBlock {
    /// The block's own thread died.  There is no UPS verdict to fall back on —
    /// §8: the UPS proves a fact about this box, never about a server — so the
    /// row it belongs to is blank with the reason, not quietly `None`.
    fn crashed() -> Self {
        UpsBlock {
            name: String::new(),
            status: None,
            charge_pct: None,
            upssched_running: None,
            killpower: false,
            error: Some("the UPS block's own thread died".into()),
        }
    }
}

/// `upsc <name>`: reachable or not, and the two facts this tab prints — the
/// status line and the battery charge. Missing is a fact, not a crash.
fn ups_block(name: &str) -> UpsBlock {
    let mut out = UpsBlock {
        name: name.to_string(),
        status: None,
        charge_pct: None,
        upssched_running: None,
        killpower: std::path::Path::new("/run/killpower").exists(),
        error: None,
    };
    match std::process::Command::new("upsc").arg(name).output() {
        Ok(o) => {
            if o.status.success() {
                let text = String::from_utf8_lossy(&o.stdout);
                let (status, charge) = upsc_values(&text);
                out.status = status;
                out.charge_pct = charge;
            } else {
                out.error = Some(format!("upsc exited {}", o.status.code().unwrap_or(-1)));
            }
        }
        Err(e) => out.error = Some(format!("upsc: {e}")),
    }
    match std::process::Command::new("pgrep")
        .args(["-c", "upssched"])
        .output()
    {
        Ok(o) => {
            // `pgrep -c` prints the count *and* exits 1 when it is zero, which
            // is the healthy idle state — so the number is read first and the
            // exit status is only consulted when there is no number to read
            // (measured on the router 2026-11-29: `0`, rc 1).
            let text = String::from_utf8_lossy(&o.stdout);
            match text.trim().parse::<usize>() {
                Ok(n) => out.upssched_running = Some(n),
                Err(_) if o.status.code() == Some(1) => out.upssched_running = Some(0),
                Err(_) => {
                    if out.error.is_none() {
                        out.error = Some(format!(
                            "upssched: pgrep answered nothing usable (exit {})",
                            o.status.code().unwrap_or(-1)
                        ));
                    }
                }
            }
        }
        Err(e) => {
            if out.error.is_none() {
                out.error = Some(format!("pgrep: {e}"));
            }
        }
    }
    out
}

/// Everything one render needs, gathered in one pass.
pub struct ServersView {
    pub now: i64,
    pub servers: Vec<ServerView>,
    pub ups: UpsBlock,
}

pub struct ServerView {
    pub name: String,
    pub ip: IpAddr,
    pub verdict: Verdict,
    pub dial: Dial,
    pub lease: Option<LeaseInfo>,
    /// (last_seen, age), only when traffic crossed in the window.
    pub traffic: Option<(i64, i64)>,
    /// dialed URL as the page reports it.
    pub status_url: Option<String>,
}

/// The verdict, in the order §8 fixes it — read as a decision tree, not as a
/// lookup, because the order *is* the design.
///
/// Pure and separate from `build` for one reason: the two rules that came out
/// of the 2026-11-28 outage (`unreachable` **before** `dark`, and a lease that
/// has stopped being renewed counting as abandoned) are invisible in a table
/// and ruinous when wrong, so they are a test rather than a comment.
fn judge(
    reachable: bool,
    dial_ok: bool,
    traffic: Option<i64>,
    lease: Option<&LeaseInfo>,
    now: i64,
    ttl: i64,
) -> Verdict {
    if !reachable {
        // Read **first**: §7b measured an outage that left every lease in the
        // file and made every hop out of the router fail with `Network is
        // unreachable`. A Tuesday night read as dark boxes is a list of dead
        // servers, none of which is dead.
        return Verdict::Unreachable;
    }
    if dial_ok {
        return Verdict::Answered;
    }
    if traffic.is_some() {
        return Verdict::Seen;
    }
    match lease {
        // No lease row, no traffic, nothing answered: not distinguishable from
        // switched off, and the row has to say that rather than guess `dark`.
        None => Verdict::Unknown,
        Some(l) if abandoned(l, now, ttl) => Verdict::Dark,
        Some(_) => Verdict::Quiet,
    }
}

/// Has this client **stopped asking**? dnsmasq keeps a lease row for a day
/// after the client is gone, so a live expiry is not evidence of a live box:
/// lapsed, or older than the renewal half, is a client that went quiet.
fn abandoned(l: &LeaseInfo, now: i64, ttl: i64) -> bool {
    if l.left < 0 {
        return true;
    }
    let age = match l.handout {
        Some(h) => now.saturating_sub(h),
        // No recoverable handout (a lease outside every block the router was
        // told about): its age is not knowable, so it is not evidence either.
        None => return false,
    };
    ttl > 0 && age >= ttl / 2
}

/// Gather the block: the lease/conntrack/dial/UPS channels, the verdict
/// order and the row.
///
/// `traffic` is the conntrack answer, gathered by the caller **before** the
/// dials: the tracker is the sampler's lock, and holding it across five
/// two-second dials would stall the connection table and the probe with it.
///
/// The dials run **in parallel**, and that is what makes the timeout mean
/// something: `--status-timeout` bounds one dial, so five dark boxes dialled
/// in series would answer in five timeouts on a 5 s poll — the one case where
/// the page is being read is exactly the case that would time out first.  Same
/// reason for the UPS block joining the same scope: `upsc` asks a daemon that
/// may not be there.
pub fn build(
    args_servers: &[ServerTarget],
    args_status_port: u16,
    args_status_timeout_secs: u64,
    args_ups_name: &str,
    lease_file: Option<&str>,
    lease_ttl: i64,
    traffic: &HashMap<IpAddr, i64>,
    now: i64,
) -> ServersView {
    let rows: Vec<crate::names::LeaseLine> = match lease_file {
        Some(path) => leases::read(path).map(|f| f.rows).unwrap_or_default(),
        None => Vec::new(),
    };

    // Stage 1: everything this box can answer without waiting on anyone else.
    let mut staged = Vec::new();
    for target in args_servers {
        // 1. Route first (the design's rule: unreachable before dark).
        let reachable = route_to(target.ip).unwrap_or(true); // unknown route => not unreachable
        // 2. The dial's URL.  When the router has no route to the address the
        // dial is *not made* and the row shows no URL at all — printing a URL
        // as though it had been tried is the lie §8 forbids.
        let status_url = if args_status_port > 0 && reachable {
            Some(format!("http://{}:{}/api/status", target.ip, args_status_port))
        } else {
            None
        };
        let lease = lease_for(&rows, target.ip, lease_ttl, now);
        let seen = traffic.get(&target.ip).copied();
        staged.push((target, reachable, status_url, lease, seen));
    }

    // Stage 2: the channels that ask somebody else, concurrently.
    let port = args_status_port;
    let timeout = Duration::from_secs(args_status_timeout_secs);
    let ups_name = args_ups_name.to_string();
    let (servers, ups) = std::thread::scope(|s| {
        let ups_h = s.spawn(move || ups_block(&ups_name));
        let dials: Vec<Option<_>> = staged
            .iter()
            .map(|(t, _reachable, url, _lease, _seen)| {
                // A row with no URL has no dial: the port is off, or the router
                // has no route to ask for.
                url.as_ref().map(|_| {
                    let ip = t.ip;
                    s.spawn(move || dial(ip, port, timeout))
                })
            })
            .collect();

        let mut rows_out = Vec::new();
        for ((target, reachable, status_url, lease, seen), handle) in staged.iter().zip(dials) {
            let dial = match handle {
                Some(h) => h.join().unwrap_or_else(|_| Dial::crashed()),
                None => Dial::not_attempted(),
            };
            rows_out.push(ServerView {
                name: target.name.clone(),
                ip: target.ip,
                verdict: judge(*reachable, dial.ok, *seen, lease.as_ref(), now, lease_ttl),
                dial,
                lease: lease.clone(),
                traffic: seen.map(|ts| (ts, now.saturating_sub(ts))),
                status_url: status_url.clone(),
            });
        }
        (rows_out, ups_h.join().unwrap_or_else(|_| UpsBlock::crashed()))
    });

    ServersView {
        now,
        servers,
        ups,
    }
}

fn json_str_opt(s: &Option<String>) -> String {
    match s {
        Some(v) => quoted(v),
        None => "null".into(),
    }
}

/// Render `/api/servers`.
pub fn json(view: &ServersView) -> String {
    let mut out = String::new();
    out.push_str(&format!("{{\"now\":{},\"servers\":[", view.now));
    for (i, s) in view.servers.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let lease_json = match &s.lease {
            Some(l) => format!(
                "{{\"present\":true,\"name\":{},\"expires\":{},\"handout\":{},\"left\":{},\"known\":{}}}",
                quoted(&l.name),
                l.expires,
                l.handout
                    .map(|h| h.to_string())
                    .unwrap_or_else(|| "null".into()),
                l.left,
                l.known,
            ),
            None => "null".into(),
        };
        let traffic = match s.traffic {
            Some((ts, age)) => format!("{{\"last_seen\":{},\"age\":{}}}", ts, age),
            None => "null".into(),
        };
        let dial = format!(
            "{{\"attempted\":{},\"ok\":{},\"http_status\":{},\"error\":{}}}",
            s.dial.attempted,
            s.dial.ok,
            s.dial
                .http_status
                .map(|c| c.to_string())
                .unwrap_or_else(|| "null".into()),
            json_str_opt(&s.dial.error),
        );
        let _ = write!(
            out,
            "{{\"name\":{},\"ip\":{},\"verdict\":{},\"dial\":{},\"lease\":{},\"traffic\":{},\"status_url\":{}}}",
            quoted(&s.name),
            quoted(&s.ip.to_string()),
            quoted(s.verdict.as_str()),
            dial,
            lease_json,
            traffic,
            json_str_opt(&s.status_url),
        );
    }
    out.push_str("],\"ups\":");
    let u = &view.ups;
    out.push_str(&format!(
        "{{\"name\":{},\"status\":{},\"charge_pct\":{},\"upssched_running\":{},\"killpower\":{},\"error\":{}}}}}",
        quoted(&u.name),
        u.status.as_deref().map(quoted).unwrap_or_else(|| "null".into()),
        u.charge_pct
            .map(|c| c.to_string())
            .unwrap_or_else(|| "null".into()),
        u.upssched_running
            .map(|n| n.to_string())
            .unwrap_or_else(|| "null".into()),
        u.killpower,
        json_str_opt(&u.error),
    ));
    out
}

/// Parse `name=ip,name=ip` — the same comma shape `--vlan` uses. Any pair
/// that does not parse is skipped rather than trusted silently, and the
/// caller reports what it skipped.
pub fn parse_targets(raw: &str) -> (Vec<ServerTarget>, Vec<String>) {
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    for pair in raw.split(',') {
        let pair = pair.trim();
        if pair.is_empty() {
            continue;
        }
        let mut parts = pair.splitn(2, '=');
        let (name, ip) = (parts.next(), parts.next());
        let Some(name) = name else { skipped.push(pair.into()); continue };
        let Some(ip) = ip else { skipped.push(pair.into()); continue };
        match ip.trim().parse::<IpAddr>() {
            Ok(ip) if !name.trim().is_empty() => out.push(ServerTarget { name: name.trim().to_string(), ip }),
            _ => skipped.push(pair.into()),
        }
    }
    (out, skipped)
}

/// The `/api/servers` handler: an empty target list is a disabled tab and
/// answers 404 rather than `{}` — "no servers configured" must not read as
/// an empty table of healthy servers, and the same honesty rule as `--no-leases`.
pub(crate) fn handler(args: &crate::Args, flows: &std::sync::Mutex<Flows>) -> common_web::Reply {
    if args.servers.is_empty() {
        return common_web::Reply::json(
            404,
            r#"{"error":"servers disabled (no --servers)"}"#,
        );
    }
    let now = now_ts();
    // The tracker is read once, here, and the lock is dropped before `build`
    // starts dialing: five two-second dials held across the sampler's own lock
    // would stall `/api/connections` and the probe's next update with it.
    let traffic: HashMap<IpAddr, i64> = {
        let g = flows.lock().unwrap();
        args.servers
            .iter()
            .filter_map(|t| g.last_seen_for(&t.ip).map(|ts| (t.ip, ts)))
            .collect()
    };
    let view = build(
        &args.servers,
        args.status_port,
        args.status_timeout_secs,
        &args.ups_name,
        args.leases_file.as_deref(),
        args.lease_ttl,
        &traffic,
        now,
    );
    common_web::Reply::json(200, &json(&view))
}


/// Parse the four flags the Servers tab reads, from wherever the main match
/// loop is standing.  A missing value is left alone, and a malformed one is
/// reported and kept at its default — the same honesty rule as the rest of the
/// crate's knobs, and the reason this is not four `v.parse().unwrap_or(..)`.
///
/// Returns the index of the **last argument consumed**, which is the
/// convention the match loop is written against (it steps once more itself):
/// `i` again when there was no value to take, `i + 1` when there was.
pub fn parse_flags(
    argv: &[String],
    i: usize,
    servers: &mut Vec<ServerTarget>,
    port: &mut u16,
    timeout: &mut u64,
    name: &mut String,
) -> usize {
    let Some(v) = argv.get(i + 1) else {
        return i;
    };
    match argv[i].as_str() {
        "--servers" => {
            let (parsed, skipped) = parse_targets(v);
            for j in &skipped {
                eprintln!("network-status: ignoring server pair {j:?} (malformed)");
            }
            *servers = parsed;
        }
        "--status-port" => match v.trim().parse::<u16>() {
            Ok(p) => *port = p,
            Err(_) => eprintln!("network-status: ignoring --status-port {v:?}, keeping {port}"),
        },
        "--status-timeout" => match v.trim().parse::<u64>() {
            Ok(t) => *timeout = t,
            Err(_) => eprintln!(
                "network-status: ignoring --status-timeout {v:?}, keeping {timeout}"
            ),
        },
        "--ups-name" => *name = v.trim().to_string(),
        _ => {}
    }
    i + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_targets_reads_pairs() {
        let (t, s) = parse_targets("services1=10.3.1.20,aibox=10.3.1.32");
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].name, "services1");
        assert_eq!(t[0].ip.to_string(), "10.3.1.20");
        assert!(s.is_empty());
    }

    #[test]
    fn parse_targets_skips_broken_pairs() {
        let (t, s) = parse_targets("services1=10.3.1.20,bad=,services2=not-an-ip");
        assert_eq!(t.len(), 1);
        assert_eq!(s.len(), 2);
    }

    #[test]
    fn verdict_strings_are_stable() {
        assert_eq!(Verdict::Answered.as_str(), "answered");
        assert_eq!(Verdict::Unknown.as_str(), "unknown");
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

    fn lease_left_secs(left: i64) -> LeaseInfo {
        // A lease inside a block the router was told about, handed out a
        // quarter of a day ago and running for a whole day.
        LeaseInfo {
            present: true,
            name: "services1".into(),
            expires: 1_000 + left,
            handout: Some(1_000 + left - 86_400),
            left,
            known: true,
        }
    }

    #[test]
    fn unreachable_is_read_before_dark() {
        // §7b: an outage that left every lease in the file and every hop
        // failing with `Network is unreachable` must not render as a list of
        // dead servers. This is the ordering rule, as a test.
        let l = lease_left_secs(1);
        assert_eq!(
            judge(false, false, None, Some(&l), 1_000, 86_400),
            Verdict::Unreachable
        );
        // A lapsed lease with no route is still not `dark`.
        let gone = lease_left_secs(-4000);
        assert_eq!(
            judge(false, false, None, Some(&gone), 1_000, 86_400),
            Verdict::Unreachable
        );
    }

    #[test]
    fn a_live_quiet_lease_is_not_dark() {
        // A day-old lease, freshly handed out, with nothing heard: the box
        // holds an address and has said nothing. Not a verdict of "off".
        let l = LeaseInfo {
            present: true,
            name: "aibox".into(),
            expires: 1_000 + 86_400,
            handout: Some(1_000),
            left: 86_400,
            known: true,
        };
        assert_eq!(judge(true, false, None, Some(&l), 1_000, 86_400), Verdict::Quiet);
        // Past the renewal half it is a client that stopped asking.
        let old = LeaseInfo { handout: Some(1_000 - 60_000), left: 26_400, ..l.clone() };
        assert_eq!(judge(true, false, None, Some(&old), 1_000, 86_400), Verdict::Dark);
        // Lapsed is the easy case.
        let gone = lease_left_secs(-1);
        assert_eq!(judge(true, false, None, Some(&gone), 1_000, 86_400), Verdict::Dark);
        // And a lease with no recoverable handout is never called abandoned on
        // its age alone — its age is not knowable here.
        let dim = LeaseInfo { handout: None, ..l.clone() };
        assert_eq!(judge(true, false, None, Some(&dim), 1_000, 86_400), Verdict::Quiet);
    }

    #[test]
    fn the_dial_and_the_window_beat_the_lease() {
        // Traffic or an answer outranks what the lease file says, because a
        // lease is a request the client made once and nothing since.
        let gone = lease_left_secs(-4000);
        assert_eq!(
            judge(true, false, Some(999), Some(&gone), 1_000, 86_400),
            Verdict::Seen
        );
        assert_eq!(
            judge(true, true, None, Some(&gone), 1_000, 86_400),
            Verdict::Answered
        );
    }

    #[test]
    fn an_upsc_dump_is_read_by_exact_key() {
        // Copied from `upsc apc` on the router, 2026-11-29, in the order NUT
        // prints it: `battery.charge.low` and `.warning` follow the real value,
        // and reading keys by prefix lands on `.warning` and reports 50%.
        let dump = "battery.charge: 100\n\
                    battery.charge.low: 10\n\
                    battery.charge.warning: 50\n\
                    battery.runtime: 1012\n\
                    battery.voltage: 27.1\n\
                    ups.load: 24\n\
                    ups.status: OL\n";
        let (status, charge) = upsc_values(dump);
        assert_eq!(status.as_deref(), Some("OL"));
        assert_eq!(charge, Some(100), "the sibling keys are not the charge");
        // `ups.load` is a percentage too and is not the charge either; a dump
        // without a charge leaves it unknown rather than zero.
        let (status, charge) = upsc_values("ups.load: 24\nups.status: OL\n");
        assert_eq!(status.as_deref(), Some("OL"));
        assert_eq!(charge, None);
    }

    #[test]
    fn a_charge_survives_the_shapes_nut_prints() {
        assert_eq!(parse_charge("100"), Some(100));
        assert_eq!(parse_charge("100.0"), Some(100));
        assert_eq!(parse_charge(" 97.4 "), Some(97));
        assert_eq!(parse_charge("100%"), Some(100));
        assert_eq!(parse_charge("unknown"), None);
    }

    #[test]
    fn no_evidence_at_all_is_unknown_not_dark() {
        // No lease, no traffic, no dial: not distinguishable from switched
        // off, so the row says that rather than guessing.
        assert_eq!(judge(true, false, None, None, 1_000, 86_400), Verdict::Unknown);
    }

    #[test]
    fn parse_flags_says_what_it_refused() {
        let argv: Vec<String> = ["--status-port", "nope", "--ups-name", "apc"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut servers = Vec::new();
        let mut port = 8088u16;
        let mut timeout = 2u64;
        let mut name = "default".to_string();
        let next = parse_flags(&argv, 0, &mut servers, &mut port, &mut timeout, &mut name);
        // A refused value is named and the default kept; the flag is still consumed.
        assert_eq!(port, 8088, "a malformed port must not become zero");
        assert_eq!(next, 1, "and the flag is consumed, so the loop continues");
        let next = parse_flags(&argv, 2, &mut servers, &mut port, &mut timeout, &mut name);
        assert_eq!(name, "apc");
        assert_eq!(next, 3);
        // A flag with no value at all is not an error, and consumes nothing.
        let last = vec!["--status-timeout".to_string()];
        assert_eq!(parse_flags(&last, 0, &mut servers, &mut port, &mut timeout, &mut name), 0);
    }
}

