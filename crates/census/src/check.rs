//! What to ask: the job list, its families and its cadence.
//!
//! The other half of the decision code — what a reply *proves* — is `verdict.rs`; the
//! types both halves read (`Job`, `Outcome`, `Row`, `State`) live here, so a change to
//! what a row *is* is one change.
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
    //
    // `declared` is the **set** of names the tables map to that address, not one name. An
    // address may legally carry several (`10.3.1.20` is both `services1` and `mqtt`, the
    // latter by `int-dns.nix`'s `answeredBy`, whose design is to aim a second name at a box
    // that already has one) while a PTR reply is a single name, so demanding a specific one
    // makes a correct router look broken. `Rows::names_for_addr` is the reverse of the
    // hosts files for exactly this.
    for r in rows.reservations.iter() {
        let names = rows.names_for_addr(&r.ipv4);
        out.push(Job {
            id: format!("dns/ptr/{}", r.ipv4),
            family: Family::Ptr,
            subject: r.ipv4.clone(),
            declared: if names.is_empty() {
                format!("{}.{}", r.name, rows.zone)
            } else {
                names.join(" ")
            },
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
            declared: crate::verdict::expect_for(row.sso, row.anubis),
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
        let warn_days = crate::verdict::CERT_WARN_DAYS;
        out.push(Job {
            id: format!("cert/notafter/{addr}"),
            family: Family::Cert,
            subject: addr.clone(),
            // Bound rather than inlined: a `::` path cannot be an inline format argument,
            // because the first `:` is read as the format-spec separator.
            declared: format!("valid for more than {warn_days} d (SNI {sni})"),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cadence_skips_a_family_that_was_just_asked() {
        let mut asked = BTreeMap::new();
        asked.insert("ssh/hostkey/services1-ed25519".to_string(), 1_000_u64);
        assert!(!due(&asked, "ssh/hostkey/services1-ed25519", Family::HostKey.every(), 1_000 + 2 * 300, 300), "2 of 3 passes");
        assert!(due(&asked, "ssh/hostkey/services1-ed25519", Family::HostKey.every(), 1_000 + 3 * 300, 300));
        assert!(due(&asked, "dns/a/never.asked", 1, 999_999, 300), "a row with no history is always due");
    }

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
