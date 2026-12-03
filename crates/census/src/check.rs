//! What each fact means: the job list, and the verdict an answer earns.
//!
//! This is the crate's decision code, and it is a **pure function of (rows, answer)** so
//! the semantics are testable without a socket — the same split `crates/netd` documents
//! for its DHCP decision code (`dhcp/decision.rs`), for the same reason: the interesting
//! bugs are all "which of these three states does this answer put the row in?", and none
//! of them need a network to prove.
//!
//! ## The three states, and why there are only three
//!
//! * `Ok` — the answer matches the declaration.
//! * `Fail` — the answer **contradicts** it. Something was asked and something replied,
//!   and the two disagree: DNS answers `10.3.1.191` for a name the router's hosts file
//!   gives `10.3.1.23`, `:1883` sends an RST for a name the table says has a broker, an
//!   `ssh-ed25519` key does not match the pin.
//! * `Unknown` — nothing to compare. The socket never answered, `curl` could not start,
//!   the reply was truncated so the set is incomplete, `ssh-keyscan` saw nothing.
//!
//! There is no fourth `warn` state, and no `stale` state either. A certificate expiring
//! next week is not a *contradiction* of a declaration, so it is a `Fail` with the days
//! remaining in its evidence rather than a new colour nobody defined; and "this value is
//! carried from an older answer" is a property of the row's age (`Row::value_since_unix`,
//! rendered as *carried*), not a verdict — see `state.rs`.
//!
//! The `Fail`/`Unknown` line is the whole point of the crate, and it is drawn where
//! `machines/gw/README.md` and `common/hosts.nix` draw it: an address that answers
//! nothing is **indistinguishable from an outage**, and an invented address that answers
//! nothing was reported as an outage in 2026-11-30 for exactly that reason. So `Unknown`
//! is grey, never red, and a red row always names the reply that contradicts the table.
//! The one place a silence *is* the answer is `v6/reach` (`Action::V6`), where a timeout
//! is the fault `common/dns-records.nix` says its evaluation cannot see; the arm below
//! says why.

use crate::dial::Tcp;
use crate::rows::Rows;
use std::collections::BTreeMap;

/// How often each family is asked, in passes. `--interval` is the pass length, so the
/// default `300 s` cadence means host keys every 15 min and the certificate hourly —
/// which is what bounds the *noise* a scan makes (each `ssh-keyscan` is a preauth
/// connection every box logs), while the rows whose answer changes when a deploy lands
/// are asked every pass.
pub const HOSTKEY_EVERY: u64 = 3;
pub const CERT_EVERY: u64 = 12;

/// The port an IPv6-ownership check connects to, and the reason it is that port: every
/// `common/hosts.nix` machine runs sshd, so an address that is owned either answers or
/// refuses, and only an address that nobody owns stays silent. A device the flake does
/// not run has no such port — which is why `v6/reach` rows are built from `hosts.nix`
/// and `common/dns-records.nix`'s answer for a device nobody here runs is an empty
/// `ipv6` list (the 2026-10-26 emptying that file records).
pub const V6_PORT: u16 = 22;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Family {
    /// A structural fact about the rows file itself: no socket, no age.
    Rows,
    /// `A` and `AAAA` for a declared name, from the router.
    Dns,
    /// `PTR` for a reserved address.
    Ptr,
    /// An HTTPS GET to a name the front door serves.
    Vhost,
    /// A TCP connect to a socket a name is dialled through (rule 24's third class).
    Socket,
    /// Whether an IPv6 address is owned.
    V6,
    /// A pinned host key, as `ssh-keyscan` sees it.
    HostKey,
    /// The leaf certificate the door presents.
    Cert,
}

impl Family {
    pub fn id(self) -> &'static str {
        match self {
            Family::Rows => "rows",
            Family::Dns => "dns",
            Family::Ptr => "ptr",
            Family::Vhost => "vhost",
            Family::Socket => "socket",
            Family::V6 => "v6",
            Family::HostKey => "hostkey",
            Family::Cert => "cert",
        }
    }

    /// How many passes between asking this family, given the pass length.
    pub fn every(self) -> u64 {
        match self {
            Family::HostKey => HOSTKEY_EVERY,
            Family::Cert => CERT_EVERY,
            _ => 1,
        }
    }
}

/// What a job will do. Deliberately a closed set: nothing here can be "run this
/// command", which would make the census an arbitrary-subprocess runner with a
/// `IPAddressDeny` line as its only guard.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// The rows file says this name has this set of IPv4 lines; no dial.
    IPv4 { fqdn: String },
    DnsA { fqdn: String },
    DnsAaaa { fqdn: String },
    DnsPtr { address: String },
    Https { url: String },
    Tcp { address: String, port: u16 },
    SshKey { address: String, key_type: String },
    Cert { address: String, sni: String },
}

/// One unit of work: what to ask, and what the answer will be compared against.
#[derive(Debug, Clone)]
pub struct Job {
    pub id: String,
    pub family: Family,
    /// What the row is *about*, as a person would type it: a name, an address, a label.
    pub subject: String,
    /// The flake's claim, verbatim, so a red row can be checked by hand.
    pub declared: String,
    /// How `declared` was produced — `dns 10.3.1.1 A x.int.leighhack.org`,
    /// `rows network-tables`, `front-door acl=lan sso=1`.
    pub source: String,
    pub action: Action,
}

/// What an answer was. `error` is set only when there is no answer to compare (rule 31's
/// "say which of the two you are serving" applies to a measurement as much as a cache).
#[derive(Debug, Clone)]
pub enum Outcome {
    /// Nothing arrived at all — a runner that lost the job's answer, or a panic caught
    /// in `pass::guarded`. Never a state of its own: it becomes `unknown` with the
    /// reason, so an absent answer can never be read as a matching one.
    Unavailable {
        why: String,
    },
    Dns {
        addrs: Vec<String>,
        rcode: u8,
        tc: bool,
        attempts: u32,
        error: Option<String>,
    },
    Http {
        code: u16,
        error: Option<String>,
    },
    Tcp {
        state: Tcp,
    },
    Keys {
        offered: Vec<(String, String)>,
        error: Option<String>,
    },
    Cert {
        not_after_unix: u64,
        error: Option<String>,
    },
    Structural {
        detail: String,
    },
}

/// One fact's current verdict.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: String,
    pub family: Family,
    pub subject: String,
    pub declared: String,
    /// What the wire said, rendered for a person. Empty when there was nothing to say.
    pub measured: String,
    pub state: State,
    pub evidence: String,
    pub source: String,
    /// When this row was last asked.
    pub asked_unix: u64,
    /// When *this value* was last measured. It differs from `asked_unix` on a row whose
    /// value is carried over from an earlier, good answer — the difference is the row
    /// saying which of the two it is serving (rule 31).
    pub value_since_unix: u64,
    /// Why there is no fresh answer, when there is none.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ok,
    Fail,
    Unknown,
}

impl State {
    pub fn id(self) -> &'static str {
        match self {
            State::Ok => "ok",
            State::Fail => "fail",
            State::Unknown => "unknown",
        }
    }
    pub fn rank(self) -> u8 {
        match self {
            State::Ok => 0,
            State::Unknown => 1,
            State::Fail => 2,
        }
    }
}

/// The pass's job list.
///
/// Order is deterministic (family, then subject) so two passes of the same rows file
/// produce the same ids in the same order and a diff of two `/api/report` answers means
/// something.
///
/// `asked_before` is the previous pass's `id → asked_unix`, which is all the cadence
/// logic needs: a family whose last ask is younger than `every * interval` is skipped
/// rather than re-asked, and a row that has never been asked is always asked (so a first
/// pass after a state-file loss is a full pass, not an empty one).
pub fn jobs(rows: &Rows, asked_before: &BTreeMap<String, u64>, now: u64, interval: u64) -> Vec<Job> {
    let mut out = Vec::new();

    // Every declared name, both answers it should give, and its one-IPv4 fact.
    for fqdn in rows.fqdns() {
        let addrs = rows.expected_addrs(&fqdn);
        let v6s: Vec<&String> = addrs.iter().filter(|a| a.contains(':')).collect();
        let v4s: Vec<&String> = addrs.iter().filter(|a| !a.contains(':')).collect();

        out.push(Job {
            id: format!("rows/ipv4/{fqdn}"),
            family: Family::Rows,
            subject: fqdn.clone(),
            declared: v4s.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" "),
            source: "rows common/../gw/lib/network-tables.nix".into(),
            action: Action::IPv4 { fqdn: fqdn.clone() },
        });
        out.push(Job {
            id: format!("dns/a/{fqdn}"),
            family: Family::Dns,
            subject: fqdn.clone(),
            declared: match rows.expected_a(&fqdn) {
                Some(a) => a.to_string(),
                // No single IPv4: the `rows/ipv4` row above is the red one that says
                // why, and this row refuses to guess which of the two it means.
                None => String::new(),
            },
            source: format!("dns {} A {fqdn}", rows.dns),
            action: Action::DnsA { fqdn: fqdn.clone() },
        });
        if !v6s.is_empty() {
            out.push(Job {
                id: format!("dns/aaaa/{fqdn}"),
                family: Family::Dns,
                subject: fqdn.clone(),
                declared: v6s.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" "),
                source: format!("dns {} AAAA {fqdn}", rows.dns),
                action: Action::DnsAaaa { fqdn },
            });
        }
    }

    // Every reserved address's PTR: the half of a lease table a name cannot tell you.
    for r in rows.reservations.iter() {
        out.push(Job {
            id: format!("dns/ptr/{}", r.ipv4),
            family: Family::Ptr,
            subject: r.ipv4.clone(),
            declared: format!("{}.{}", r.name, rows.zone),
            source: format!("dns {} PTR {}", rows.dns, r.ipv4),
            action: Action::DnsPtr {
                address: r.ipv4.clone(),
            },
        });
    }

    // Every name the front door's own table says it serves.
    for row in rows.door_rows.iter() {
        out.push(Job {
            id: format!("vhost/https/{}", row.fqdn),
            family: Family::Vhost,
            subject: row.fqdn.clone(),
            declared: expect_for(row.sso, row.anubis),
            source: format!(
                "front-door acl={} sso={} anubis={} upstream={}",
                row.acl,
                row.sso as u8,
                row.anubis as u8,
                row.upstream
            ),
            action: Action::Https {
                url: format!("https://{}/", row.fqdn),
            },
        });
    }

    // Rule 24's third class: the name whose client dials a socket, not a browser.
    for s in rows.sockets.iter() {
        out.push(Job {
            id: format!("socket/tcp/{}:{}", s.fqdn, s.port),
            family: Family::Socket,
            subject: s.fqdn.clone(),
            declared: format!("{}:{}", s.address, s.port),
            source: format!("int-dns answeredBy via={}, port {}", s.address, s.port),
            action: Action::Tcp {
                address: s.address.clone(),
                port: s.port,
            },
        });
    }

    // Whether each flake machine's declared IPv6 is owned by anybody.
    for r in rows.reservations.iter() {
        for addr in r.ipv6.iter() {
            if !rows.may_dial(addr) {
                continue;
            }
            out.push(Job {
                id: format!("v6/reach/{addr}"),
                family: Family::V6,
                subject: format!("{} {addr}", r.name),
                declared: addr.clone(),
                source: format!("dns-records ipv6, connect [{addr}]:{V6_PORT}"),
                action: Action::Tcp {
                    address: addr.clone(),
                    port: V6_PORT,
                },
            });
        }
    }

    // Every pinned key inside the network's own blocks. A pin for an address outside
    // them (github.com's published list) is never scanned: the census dials only what
    // `networks` declares, which is what the units' `IPAddressDeny=any` restates.
    for k in rows.host_keys.iter() {
        if !rows.may_dial(&k.address) {
            continue;
        }
        out.push(Job {
            id: format!("ssh/hostkey/{}", k.label),
            family: Family::HostKey,
            subject: k.label.clone(),
            declared: format!("{} {}", k.key_type, k.blob),
            source: format!("ssh-known-hosts {}", k.address),
            action: Action::SshKey {
                address: k.address.clone(),
                key_type: k.key_type.clone(),
            },
        });
    }

    // One certificate row per address the door answers on. The door holds one wildcard
    // leaf (`docs/router-and-dns.md`), so 37 handshakes would return one leaf 37 times;
    // the row names the SNI it used so the answer is checkable by hand.
    for addr in rows.door_addresses.iter() {
        let sni = rows
            .door_rows
            .first()
            .map(|r| r.fqdn.clone())
            .unwrap_or_else(|| format!("bar.{}", rows.zone));
        out.push(Job {
            id: format!("cert/notafter/{addr}"),
            family: Family::Cert,
            subject: addr.clone(),
            declared: format!("valid for more than {CERT_WARN_DAYS} d (SNI {sni})"),
            source: format!("openssl {addr}:443 sni={sni}"),
            action: Action::Cert {
                address: addr.clone(),
                sni,
            },
        });
    }

    // Drop anything the cadence says is not due yet.
    out.retain(|j| due(asked_before, &j.id, j.family.every(), now, interval));
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// Is this row due? A row never asked is always due; a row asked within its family's
/// window is not.
fn due(asked: &BTreeMap<String, u64>, id: &str, every: u64, now: u64, interval: u64) -> bool {
    match asked.get(id) {
        Some(at) => now.saturating_sub(*at) >= every.saturating_mul(interval).max(1),
        None => true,
    }
}

/// The statuses a door row's own fields say are acceptable.
///
/// A name behind `sso` is *supposed* to answer `401`/`302` to an unauthenticated
/// request — that is the gate doing its job, and calling it a failure would make every
/// gated vhost red by design (the "check that is red by design" fault
/// `common/monitoring-endpoints.nix` names). `anubis` answers `403`/`503` while it
/// challenges, and `503` is also what a saturated upstream yields, so the row reports
/// the code and the reader decides: this is "did the door answer as its row says", not
/// "is the app healthy" (see the README's "What a red row does and does not mean").
fn expect_for(sso: bool, anubis: bool) -> String {
    let mut codes = vec!["2xx", "3xx"];
    if sso {
        codes.push("401");
        codes.push("403");
    }
    if anubis {
        codes.push("403");
        codes.push("503");
    }
    codes.join(" ")
}

/// The certificate's warning threshold, in days: the number a red row compares against,
/// and the number `census_cert_days_remaining` is measured against on the Grafana side.
pub const CERT_WARN_DAYS: i64 = 14;

/// Turn one answer into one row. Pure, and the function every semantic claim below is
/// tested against.
pub fn verdict(job: &Job, outcome: &Outcome, now: u64) -> Row {
    let base = || Row {
        id: job.id.clone(),
        family: job.family,
        subject: job.subject.clone(),
        declared: job.declared.clone(),
        measured: String::new(),
        state: State::Unknown,
        evidence: String::new(),
        source: job.source.clone(),
        asked_unix: now,
        value_since_unix: now,
        error: None,
    };
    let ok = |measured: String, evidence: String| {
        let mut r = base();
        r.state = State::Ok;
        r.measured = measured;
        r.evidence = evidence;
        r
    };
    let fail = |measured: String, evidence: String| {
        let mut r = base();
        r.state = State::Fail;
        r.measured = measured;
        r.evidence = evidence;
        r
    };
    // A closure, so `error` is moved twice: `Some(error.clone())` and the same text as
    // the evidence. An `Fn` closure cannot move its argument at all, which is the
    // signature the arms below need.
    let unknown = |error: String| {
        let mut r = base();
        r.state = State::Unknown;
        r.error = Some(error.clone());
        r.evidence = error;
        r
    };

    match (&job.action, outcome) {
        // Checked before the family arms because it can arrive for *any* job.
        (_, Outcome::Unavailable { why }) => unknown(why.clone()),

        (Action::IPv4 { .. }, Outcome::Structural { detail }) => {
            if detail.is_empty() {
                ok(job.declared.clone(), "exactly one IPv4 line".into())
            } else {
                fail(String::new(), detail.clone())
            }
        }

        // A name the router's hosts file says has one IPv4, asked of the router.
        (Action::DnsA { fqdn }, Outcome::Dns { addrs, rcode, tc, attempts, error }) => {
            if let Some(e) = error {
                return unknown(e.clone());
            }
            if *tc {
                return unknown(format!("truncated reply (TC): the address set is incomplete ({attempts} attempts)"));
            }
            let tried = format!("{attempts} attempt(s), rcode {rcode}");
            if *rcode == crate::dns::RCODE_NXDOMAIN {
                return fail(String::new(), format!("NXDOMAIN: the router says this name does not exist ({tried})"));
            }
            if job.declared.is_empty() {
                return unknown(format!("no single declared IPv4 for {fqdn} (see rows/ipv4/{fqdn})"));
            }
            let seen = crate::dial::set_of(crate::dial::normalise_addrs(addrs));
            if seen.iter().any(|a| a == &job.declared) {
                ok(seen.join(" "), tried)
            } else if seen.is_empty() {
                fail(String::new(), format!("NOERROR with no A record — NODATA ({tried})"))
            } else {
                fail(
                    seen.join(" "),
                    format!("answers a different address than the hosts file declares ({tried})"),
                )
            }
        }

        // The IPv6 halves. A *subset* is a PARTIAL fault and a superset is an address
        // nobody declared, so the comparison is set equality — and a truncated reply
        // cannot support either claim, which is the exact fault
        // `docs/router-and-dns.md` documents.
        (Action::DnsAaaa { .. }, Outcome::Dns { addrs, rcode, tc, attempts, error }) => {
            if let Some(e) = error {
                return unknown(e.clone());
            }
            if *tc {
                return unknown(format!("truncated reply (TC): the address set is incomplete ({attempts} attempts)"));
            }
            let tried = format!("{attempts} attempt(s), rcode {rcode}");
            if *rcode == crate::dns::RCODE_NXDOMAIN {
                return fail(String::new(), format!("NXDOMAIN: the router says this name does not exist ({tried})"));
            }
            let seen = crate::dial::set_of(crate::dial::normalise_addrs(addrs));
            let want = crate::dial::set_of(crate::dial::normalise_addrs(
                &job.declared.split_whitespace().map(|s| s.to_string()).collect::<Vec<_>>(),
            ));
            if seen == want {
                ok(seen.join(" "), tried)
            } else if seen.is_empty() {
                fail(String::new(), format!("NOERROR with no AAAA record — the name lost its IPv6 half ({tried})"))
            } else {
                fail(seen.join(" "), format!("the declared set is {} ({tried})", want.join(" ")))
            }
        }

        (Action::DnsPtr { address }, Outcome::Dns { addrs, rcode, tc, attempts, error }) => {
            if let Some(e) = error {
                return unknown(e.clone());
            }
            if *tc {
                return unknown(format!("truncated reply (TC) ({attempts} attempts)"));
            }
            let tried = format!("{attempts} attempt(s), rcode {rcode}");
            if *rcode == crate::dns::RCODE_NXDOMAIN {
                return fail(String::new(), format!("no PTR for {address}: NXDOMAIN ({tried})"));
            }
            let seen = crate::dial::set_of(addrs.clone());
            if seen.is_empty() {
                fail(String::new(), format!("NOERROR with no PTR record ({tried})"))
            } else if seen.iter().any(|n| n == &job.declared) {
                ok(seen.join(" "), tried)
            } else {
                fail(seen.join(" "), format!("the address points elsewhere ({tried})"))
            }
        }

        (Action::Https { url }, Outcome::Http { code, error }) => {
            if let Some(e) = error {
                // `000` with an error is curl failing to connect or start, not a status.
                return unknown(format!("{url}: {e}"));
            }
            let cls = if (200..300).contains(code) {
                "2xx"
            } else if (300..400).contains(code) {
                "3xx"
            } else {
                ""
            };
            let accepted = job.declared.split_whitespace().any(|c| c == cls || c == code.to_string());
            if accepted {
                ok(code.to_string(), format!("{url} answered as the row expects"))
            } else {
                fail(code.to_string(), format!("{url} answered outside {}", job.declared))
            }
        }

        // Whether anybody owns the address. A refusal counts as *owned*: the stack
        // replied, which is the difference between "no service" and "no host" — and the
        // fault `common/dns-records.nix` names is a client that prefers IPv6 and then
        // hangs, which is what a timeout is. This is the only family where a silence is
        // the finding, and it is the half `check-network-tables.nix` says it cannot
        // state ("'inside the prefix but owned by nobody' it cannot, and the test for
        // that is `ip -6 neigh show` on the router") — measured here from the client's
        // seat. Guarded *before* the socket arm, because both match the same action.
        (Action::Tcp { address, port }, Outcome::Tcp { state }) if job.family == Family::V6 => {
            match state {
                Tcp::Connected => ok(format!("{address}:{port}"), "owned (and listening)".into()),
                Tcp::Refused => ok(
                    format!("{address}:{port}"),
                    "owned: nothing on this port, but the stack answered".into(),
                ),
                Tcp::TimedOut => fail(
                    format!("{address}:{port}"),
                    "no reply: a client that prefers IPv6 hangs on this address".into(),
                ),
                Tcp::Failed(e) => unknown(format!("cannot ask {address}:{port}: {e}")),
            }
        }

        // The socket a name is dialled *through*. This is the row that would have caught
        // the 2026-11-02 MQTT fault from the outside: `nc -z 10.3.1.1 1883` timed out,
        // and three clients sat inside their own timeout. An RST here is a red row —
        // nothing listens — and a timeout is grey, because it says only that nobody
        // answered, which the docs insist is not the same claim.
        (Action::Tcp { address, port }, Outcome::Tcp { state }) => match state {
            Tcp::Connected => ok(
                format!("{address}:{port}"),
                "the socket answered (SYN, SYN-ACK)".into(),
            ),
            Tcp::Refused => fail(
                format!("{address}:{port}"),
                "RST: the host is up and nothing listens on this port".into(),
            ),
            Tcp::TimedOut => unknown(format!("no reply from {address}:{port} within the timeout")),
            Tcp::Failed(e) => unknown(format!("cannot reach {address}:{port}: {e}")),
        },

        (Action::SshKey { address, key_type }, Outcome::Keys { offered, error }) => {
            if let Some(e) = error {
                if offered.is_empty() {
                    return unknown(e.clone());
                }
            }
            let pinned = job
                .declared
                .split_once(' ')
                .map(|(_, b)| b.to_string())
                .unwrap_or_default();
            let names = offered
                .iter()
                .filter(|(t, _)| t == key_type)
                .map(|(_, b)| b.clone())
                .collect::<Vec<_>>();
            if names.contains(&pinned) {
                ok(format!("{key_type} {}", short(&pinned)), "the pinned key is offered".into())
            } else if names.is_empty() {
                // Nothing of *this* type answered — including the case where the box
                // answered with its other key type. A mismatch is a different type
                // presenting the *same* algorithm; silence about this one is silence.
                unknown(format!("no {key_type} key offered by {address}"))
            } else {
                fail(
                    names.join(" "),
                    format!("{address} offers {} and not the pin {}", names.join(", "), short(&pinned)),
                )
            }
        }

        (Action::Cert { address, sni }, Outcome::Cert { not_after_unix, error, .. }) => {
            if let Some(e) = error {
                return unknown(format!("{address}: {e}"));
            }
            let days = ((*not_after_unix as i64) - (now as i64)) / 86_400;
            let when = format!("{sni} leaf valid until {}", crate::dial::epoch_date(*not_after_unix));
            if days >= CERT_WARN_DAYS {
                ok(format!("{days} d"), when)
            } else if days >= 0 {
                fail(format!("{days} d"), format!("{when} — inside the {CERT_WARN_DAYS} d warning"))
            } else {
                fail(format!("{days} d"), format!("{when} — EXPIRED"))
            }
        }

        // A job and an answer that cannot belong together: a bug in the runner, so it
        // says which pair it saw rather than guessing a state for it.
        _ => unknown(format!(
            "internal: {}-family job {} got an answer of a different kind",
            job.family.id(),
            job.id
        )),
    }
}

/// A base64 blob, shortened to what identifies it in a sentence.
fn short(blob: &str) -> String {
    let head: String = blob.chars().take(12).collect();
    format!("{head}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str, family: Family, declared: &str, action: Action) -> Job {
        Job {
            id: id.into(),
            family,
            subject: id.into(),
            declared: declared.into(),
            source: "test".into(),
            action,
        }
    }

    fn dns(addrs: &[&str], rcode: u8, tc: bool) -> Outcome {
        Outcome::Dns {
            addrs: addrs.iter().map(|s| s.to_string()).collect(),
            rcode,
            tc,
            attempts: 1,
            error: None,
        }
    }

    #[test]
    fn a_matching_a_answer_is_ok() {
        let j = job("dns/a/x", Family::Dns, "10.3.1.23", Action::DnsA { fqdn: "x".into() });
        let r = verdict(&j, &dns(&["10.3.1.23"], 0, false), 100);
        assert_eq!(r.state, State::Ok);
        assert_eq!(r.measured, "10.3.1.23");
        assert_eq!(r.value_since_unix, 100, "a fresh answer is its own value's age");
    }

    #[test]
    fn a_different_address_is_a_fail_naming_the_reply() {
        let j = job("dns/a/x", Family::Dns, "10.3.1.23", Action::DnsA { fqdn: "x".into() });
        let r = verdict(&j, &dns(&["10.3.1.191"], 0, false), 100);
        assert_eq!(r.state, State::Fail);
        assert_eq!(r.measured, "10.3.1.191");
        assert!(r.evidence.contains("different address"), "{}", r.evidence);
    }

    #[test]
    fn nxdomain_is_a_fail_and_a_silence_is_unknown() {
        let j = job("dns/a/x", Family::Dns, "10.3.1.23", Action::DnsA { fqdn: "x".into() });
        assert_eq!(verdict(&j, &dns(&[], 3, false), 1).state, State::Fail, "the router says the name does not exist");
        let silent = Outcome::Dns {
            addrs: vec![],
            rcode: 0,
            tc: false,
            attempts: 2,
            error: Some("no reply from 10.3.1.1 within 2000 ms".into()),
        };
        let r = verdict(&j, &silent, 1);
        assert_eq!(r.state, State::Unknown, "nothing answered is not a contradiction");
        assert!(r.error.is_some(), "the row has to say why it has no answer");
    }

    #[test]
    fn nodata_is_a_fail_because_the_name_really_has_no_a_record() {
        let j = job("dns/a/x", Family::Dns, "10.3.1.23", Action::DnsA { fqdn: "x".into() });
        let r = verdict(&j, &dns(&[], 0, false), 1);
        assert_eq!(r.state, State::Fail);
        assert!(r.evidence.contains("NODATA"), "{}", r.evidence);
    }

    #[test]
    fn a_truncated_reply_never_fails_a_name() {
        let j = job("dns/aaaa/x", Family::Dns, "a b", Action::DnsAaaa { fqdn: "x".into() });
        let r = verdict(&j, &dns(&["a"], 0, true), 1);
        assert_eq!(r.state, State::Unknown, "an incomplete set cannot support 'wrong set'");
        assert!(r.evidence.contains("truncated"), "{}", r.evidence);
    }

    #[test]
    fn an_aaaa_subset_is_a_partial_fault() {
        let j = job("dns/aaaa/x", Family::Dns, "2001:8b0:1d14:225::1 fd99:dead:beef:225d::1", Action::DnsAaaa { fqdn: "x".into() });
        let r = verdict(&j, &dns(&["2001:8b0:1d14:225::1"], 0, false), 1);
        assert_eq!(r.state, State::Fail);
        assert!(r.evidence.contains("declared set is"), "{}", r.evidence);
        // Both halves, in the other order: the set is equal, so the row is green.
        let both = dns(&["fd99:dead:beef:225d::1", "2001:8b0:1d14:225::1"], 0, false);
        assert_eq!(verdict(&j, &both, 1).state, State::Ok);
    }

    #[test]
    fn a_name_with_no_single_ipv4_is_not_guessed_at() {
        let j = job("dns/a/x", Family::Dns, "", Action::DnsA { fqdn: "x".into() });
        let r = verdict(&j, &dns(&["10.3.1.2"], 0, false), 1);
        assert_eq!(r.state, State::Unknown, "the rows/ipv4 row is the one that goes red");
        assert!(r.evidence.contains("rows/ipv4"), "{}", r.evidence);
    }

    #[test]
    fn ptr_semantics() {
        let j = job("dns/ptr/10.3.1.23", Family::Ptr, "services4.int.leighhack.org", Action::DnsPtr { address: "10.3.1.23".into() });
        let r = verdict(&j, &dns(&[], 0, false), 1);
        assert_eq!(r.state, State::Fail, "an empty PTR set contradicts the declared hostname");
        assert!(r.evidence.contains("no PTR record"), "{}", r.evidence);
        let named = Outcome::Dns {
            addrs: vec![],
            rcode: 0,
            tc: false,
            attempts: 1,
            error: None,
        };
        let mut named = named;
        if let Outcome::Dns { addrs, .. } = &mut named {
            *addrs = vec!["services4.int.leighhack.org".into()];
        }
        assert_eq!(verdict(&j, &named, 1).state, State::Ok);
        let mut other = named;
        if let Outcome::Dns { addrs, .. } = &mut other {
            *addrs = vec!["nixos.int.leighhack.org".into()];
        }
        let r = verdict(&j, &other, 1);
        assert_eq!(r.state, State::Fail, "the arrival hostname, not the reserved one");
        assert!(r.evidence.contains("points elsewhere"), "{}", r.evidence);
    }

    #[test]
    fn a_gated_vhosts_401_is_the_gate_answering() {
        let j = job("vhost/https/x", Family::Vhost, "2xx 3xx 401 403", Action::Https { url: "https://x/".into() });
        for code in [200u16, 301, 302, 401, 403] {
            let o = Outcome::Http { code, error: None };
            assert_eq!(verdict(&j, &o, 1).state, State::Ok, "{code} is what sso=1 declares");
        }
        for code in [404u16, 500, 502] {
            let o = Outcome::Http { code, error: None };
            assert_eq!(verdict(&j, &o, 1).state, State::Fail, "{code} is not a gate");
        }
        let o = Outcome::Http { code: 0, error: Some("curl: (7) Failed to connect".into()) };
        assert_eq!(verdict(&j, &o, 1).state, State::Unknown);
    }

    #[test]
    fn an_ungated_vhost_does_not_accept_a_401() {
        let j = job("vhost/https/y", Family::Vhost, "2xx 3xx", Action::Https { url: "https://y/".into() });
        assert_eq!(verdict(&j, &Outcome::Http { code: 401, error: None }, 1).state, State::Fail);
        assert_eq!(verdict(&j, &Outcome::Http { code: 302, error: None }, 1).state, State::Ok);
    }

    #[test]
    fn a_refused_socket_is_red_and_a_timeout_is_grey() {
        let j = job("socket/tcp/mqtt:1883", Family::Socket, "10.3.1.20:1883", Action::Tcp { address: "10.3.1.20".into(), port: 1883 });
        assert_eq!(verdict(&j, &Outcome::Tcp { state: Tcp::Connected }, 1).state, State::Ok);
        let r = verdict(&j, &Outcome::Tcp { state: Tcp::Refused }, 1);
        assert_eq!(r.state, State::Fail, "nothing listens on a name three clients dial");
        assert!(r.evidence.contains("RST"), "{}", r.evidence);
        let r = verdict(&j, &Outcome::Tcp { state: Tcp::TimedOut }, 1);
        assert_eq!(r.state, State::Unknown, "a silence is not an RST");
    }

    #[test]
    fn an_ipv6_refusal_is_owned_and_an_ipv6_timeout_is_the_fault() {
        let j = job("v6/reach/2001:8b0:1d14:225::23", Family::V6, "2001:8b0:1d14:225::23", Action::Tcp { address: "2001:8b0:1d14:225::23".into(), port: V6_PORT });
        assert_eq!(verdict(&j, &Outcome::Tcp { state: Tcp::Connected }, 1).state, State::Ok);
        let r = verdict(&j, &Outcome::Tcp { state: Tcp::Refused }, 1);
        assert_eq!(r.state, State::Ok, "an RST proves somebody owns the address");
        assert!(r.evidence.contains("owned"), "{}", r.evidence);
        let r = verdict(&j, &Outcome::Tcp { state: Tcp::TimedOut }, 1);
        assert_eq!(r.state, State::Fail, "this is the only family where a silence is the finding");
        assert!(r.evidence.contains("hangs"), "{}", r.evidence);
    }

    #[test]
    fn a_host_key_is_compared_against_the_pin_and_never_replaced_by_it() {
        let j = job(
            "ssh/hostkey/services1-ed25519",
            Family::HostKey,
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIpin",
            Action::SshKey { address: "10.3.1.20".into(), key_type: "ssh-ed25519".into() },
        );
        let offered = |keys: &[(&str, &str)]| Outcome::Keys {
            offered: keys.iter().map(|(t, b)| (t.to_string(), b.to_string())).collect(),
            error: None,
        };
        assert_eq!(verdict(&j, &offered(&[("ssh-ed25519", "AAAAC3NzaC1lZDI1NTE5AAAAIpin")]), 1).state, State::Ok);
        let r = verdict(&j, &offered(&[("ssh-ed25519", "AAAAC3NzaC1lZDI1NTE5AAAAIother")]), 1);
        assert_eq!(r.state, State::Fail, "a reinstalled box, or something between us and it");
        assert!(r.evidence.contains("not the pin"), "{}", r.evidence);
        // The *other* key type answering is not this key answering.
        assert_eq!(verdict(&j, &offered(&[("ssh-rsa", "AAAAB")]), 1).state, State::Unknown);
        assert_eq!(verdict(&j, &offered(&[]), 1).state, State::Unknown, "nothing offered is not a mismatch");
    }

    #[test]
    fn a_cert_fails_only_inside_its_warning_window() {
        let j = job("cert/notafter/10.3.1.1", Family::Cert, "valid for more than 14 d (SNI bar.int.leighhack.org)", Action::Cert { address: "10.3.1.1".into(), sni: "bar.int.leighhack.org".into() });
        // Signed arithmetic, then saturating at 0: `days as u64` for `at(-1)` wraps to a
        // huge value and the multiply overflows before `verdict` ever sees a date.
        let at = |days: i64| Outcome::Cert {
            not_after_unix: (100_000_i64 + days * 86_400).max(0) as u64,
            error: None,
        };
        assert_eq!(verdict(&j, &at(40), 100_000).state, State::Ok);
        let r = verdict(&j, &at(3), 100_000);
        assert_eq!(r.state, State::Fail);
        assert!(r.evidence.contains("warning"), "{}", r.evidence);
        let r = verdict(&j, &at(-1), 100_000);
        assert_eq!(r.state, State::Fail);
        assert!(r.evidence.contains("EXPIRED"), "{}", r.evidence);
        let o = Outcome::Cert { not_after_unix: 0, error: Some("s_client printed no certificate".into()) };
        assert_eq!(verdict(&j, &o, 1).state, State::Unknown);
    }

    #[test]
    fn a_mismatched_job_and_answer_reports_itself() {
        let j = job("x", Family::Dns, "", Action::SshKey { address: "10.3.1.1".into(), key_type: "ssh-ed25519".into() });
        let r = verdict(&j, &Outcome::Structural { detail: String::new() }, 1);
        assert_eq!(r.state, State::Unknown);
        assert!(r.evidence.contains("internal"), "{}", r.evidence);
    }

    #[test]
    fn cadence_skips_a_family_that_was_just_asked() {
        let mut asked = BTreeMap::new();
        asked.insert("ssh/hostkey/services1-ed25519".to_string(), 1_000_u64);
        assert!(!due(&asked, "ssh/hostkey/services1-ed25519", Family::HostKey.every(), 1_000 + 2 * 300, 300), "2 of 3 passes");
        assert!(due(&asked, "ssh/hostkey/services1-ed25519", Family::HostKey.every(), 1_000 + 3 * 300, 300));
        assert!(due(&asked, "dns/a/never.asked", 1, 999_999, 300), "a row with no history is always due");
    }

    #[test]
    fn an_anubis_row_accepts_a_challenge_and_an_sso_row_does_not_admit_503() {
        assert_eq!(expect_for(false, true), "2xx 3xx 403 503");
        assert_eq!(expect_for(true, false), "2xx 3xx 401 403");
        assert_eq!(expect_for(false, false), "2xx 3xx");
    }

    // The real rows file, if the tree has rendered one, is the best fixture there is:
    // this asserts the *shape* the module is expected to produce, and skips silently
    // when there is no build result to read.
    #[test]
    fn a_rendered_rows_file_loads_when_present() {
        let path = std::env::var("CENSUS_ROWS").unwrap_or_default();
        if path.is_empty() {
            return;
        }
        let rows = crate::rows::Rows::load(&path).expect("a rendered rows file loads");
        assert!(!rows.fqdns().is_empty());
        let jobs = jobs(&rows, &BTreeMap::new(), 1, 300);
        assert!(!jobs.is_empty());
        // No job dials outside the declared blocks. That is the blast-radius rule,
        // checked against the real table rather than a fixture.
        for j in jobs.iter() {
            let addr = match &j.action {
                Action::Tcp { address, .. } | Action::SshKey { address, .. } | Action::Cert { address, .. } => address,
                _ => continue,
            };
            assert!(rows.may_dial(addr), "{} dials {addr}, outside every declared prefix", j.id);
        }
    }
}
