//! What an answer **means**: the pure mapping from a probe's reply to a row's verdict.
//!
//! Split out of `check.rs` (AGENTS.md rule 26) at the seam that was already there:
//! `check.rs` decides *what to ask* — the job list, its cadence, the families — and this
//! file decides *what the reply proves*. They are different jobs because they fail
//! differently: a wrong job list asks the wrong question of the right box, and a wrong
//! verdict calls the right answer red. The one place they touch is the types, which stay
//! in `check.rs` so both sides read the same `Job`, `Outcome`, `Row` and `State`.
//!
//! It is a **pure function of (job, answer)**, so every semantic claim in the crate is
//! testable without a socket — the same split `crates/netd` documents for its DHCP
//! decision code (`dhcp/decision.rs`), for the same reason: the interesting bugs are all
//! "which of these three states does this answer put the row in?".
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
//!
//! ## What the first pass corrected, and why every correction is a test
//!
//! Run for the first time on 2026-12-03: 343 facts, 308 ok, 35 not-ok — and **all 35 were
//! defects here, not in the network.** Each is pinned by a test below, and what they share
//! is the lesson: each was an expectation this file invented rather than one the tables
//! state.
//!
//! * 17 `dns/ptr` rows were red on `Henry-iDrac.int.leighhack.org` versus the same name
//!   lowercase. DNS names are case-insensitive (RFC 1035 §2.3.3, RFC 4343); comparing
//!   bytes had invented a rule the protocol does not have.
//! * 1 `dns/ptr` row was red because `10.3.1.20` is named twice by design (`services1`,
//!   and `mqtt` through `int-dns.nix`'s `answeredBy`) while a PTR reply carries one name.
//!   The declaration is a **set**; `Rows::names_for_addr` is what makes that visible.
//! * 15 `vhost` rows were `unknown` on a `404`, because `common-rs/llm::fetch` reports any
//!   non-2xx as an error — right for its other callers, wrong here, where the question is
//!   "did the door route this name to something that answered". A 404 proves it did, and an
//!   unconfigured `*.int` name does not 404 at all, it never resolves.
//! * 2 `cert` rows were red because an IPv6 literal reached `openssl -connect` unbracketed;
//!   see `dial::connect_target`.
//!
//! None of that is a fact about the network, which is the argument for treating a first
//! run of any new checker as a hypothesis rather than a result: the tool is wrong until
//! its answer has been read back against something independent — here, a browser, an
//! `openssl` by hand, and `dig` against the same router.

use crate::check::{Action, Family, Job, Outcome, Row, State};
use crate::dial::Tcp;
/// The statuses a door row's own fields say are acceptable.
///
/// A name behind `sso` is *supposed* to answer `401`/`302` to an unauthenticated
/// request — that is the gate doing its job, and calling it a failure would make every
/// gated vhost red by design (the "check that is red by design" fault
/// `common/monitoring-endpoints.nix` names). `anubis` answers `403`/`503` while it
/// challenges, and `503` is also what a saturated upstream yields, so the row reports
/// the code and the reader decides: this is "did the door answer as its row says", not
/// "is the app healthy" (see the README's "What a red row does and does not mean").
pub(crate) fn expect_for(sso: bool, anubis: bool) -> String {
    // `2xx 3xx 4xx`, not `2xx 3xx`: the fact the census can prove about a door row is that
    // the name resolved, TLS completed and the **upstream answered** — which is what
    // `common/front-door.nix` declares, an upstream address. A 404 from the app is that
    // fact holding (measured: `access-api.int` really does 404 at `/` from a browser too,
    // and an unconfigured `*.int` name does not 404 at all, it never resolves — so 404
    // carries real information and silence does not). What contradicts the row is a 5xx
    // from the door, which means it has no working upstream, and that stays red.
    //
    // `sso` is therefore already covered: a 401/403 is a 4xx, and the upstream answering
    // "not without a session" is the door routing correctly. It is kept explicit rather
    // than dropped because `anubis` genuinely needs an exception *inside* 5xx — a challenge
    // page is a 503 — and the list is the sentence that says so.
    let mut codes = vec!["2xx", "3xx", "4xx"];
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
            // Names are compared case-insensitively (RFC 1035 §2.3.3, RFC 4343) and
            // against the whole declared set. Both halves of this were learned from the
            // first pass, which turned 17 correct rows red on the difference between
            // `Henry-iDrac.int.leighhack.org` in the table and the same name lowercase on
            // the wire — a byte comparison of two strings a DNS client must treat as equal.
            // `measured` keeps the wire's case, because that is the fact being reported.
            let want: Vec<String> = job.declared.split_whitespace().map(|n| n.to_ascii_lowercase()).collect();
            if seen.is_empty() {
                fail(String::new(), format!("NOERROR with no PTR record ({tried})"))
            } else if seen.iter().any(|n| want.iter().any(|w| w == &n.to_ascii_lowercase())) {
                ok(seen.join(" "), tried)
            } else {
                fail(seen.join(" "), format!("the address points elsewhere; the tables name {} ({tried})", job.declared))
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
            } else if (400..500).contains(code) {
                "4xx"
            } else if (500..600).contains(code) {
                "5xx"
            } else {
                ""
            };
            let accepted = job.declared.split_whitespace().any(|c| c == cls || c == code.to_string());
            if accepted {
                ok(code.to_string(), format!("{url} answered as the row expects"))
            } else {
                // `code == 0` cannot reach here: `dial::https` reports a missing status as
                // an error, and an error became `unknown` above. So every `fail` from this
                // family is a status the door really served.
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
        let j = job("v6/reach/2001:8b0:1d14:225::23", Family::V6, "2001:8b0:1d14:225::23", Action::Tcp { address: "2001:8b0:1d14:225::23".into(), port: crate::check::V6_PORT });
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
    fn an_anubis_row_accepts_a_challenge_and_an_sso_row_does_not_admit_503() {
        // `4xx` is in every row because the provable fact is "the upstream answered", not
        // "the app served a page" — see `expect_for`. 503 stays an anubis-only exception.
        assert_eq!(expect_for(false, true), "2xx 3xx 4xx 403 503");
        assert_eq!(expect_for(true, false), "2xx 3xx 4xx 401 403");
        assert_eq!(expect_for(false, false), "2xx 3xx 4xx");
    }

    #[test]
    fn an_upstream_answer_is_ok_and_only_the_door_failing_to_reach_one_is_red() {
        let plain = expect_for(false, false);
        let j = job("vhost/https/x", Family::Vhost, &plain, Action::Https { url: "https://x/".into() });
        // Measured on the network, not invented: `access-api.int` answers 404 at `/` from a
        // browser too, while an unconfigured `*.int` name never resolves at all. So a 404
        // distinguishes "the door routed this" from "nothing owns this name" and 2xx does not.
        for code in [200_u16, 301, 307, 401, 403, 404] {
            let r = verdict(&j, &Outcome::Http { code, error: None }, 1);
            assert_eq!(r.state, State::Ok, "{code} is the upstream answering");
            assert_eq!(r.measured, code.to_string(), "the status stays visible on the page");
        }
        // The door could not serve its upstream. This is the red the family exists for.
        for code in [500_u16, 502, 504] {
            assert_eq!(
                verdict(&j, &Outcome::Http { code, error: None }, 1).state,
                State::Fail,
                "{code} is the door with no working upstream"
            );
        }
        // Anubis may answer 503 as its challenge; the same code is red on every other row.
        let may_challenge = expect_for(false, true);
        let anubis = job("vhost/https/a", Family::Vhost, &may_challenge, Action::Https { url: "https://a/".into() });
        assert_eq!(verdict(&anubis, &Outcome::Http { code: 503, error: None }, 1).state, State::Ok);
        // No status at all is a failure to ask, never a verdict about the network.
        let r = verdict(&j, &Outcome::Http { code: 0, error: Some("connection refused".into()) }, 1);
        assert_eq!(r.state, State::Unknown);
    }

    #[test]
    fn a_ptr_name_is_compared_case_insensitively_and_against_every_declared_name() {
        // Both halves were the difference between a correct router and 18 red rows on the
        // first pass: DNS names are case-insensitive (RFC 1035 §2.3.3, RFC 4343), and one
        // address may be named twice by design — `10.3.1.20` is `services1` (a reservation)
        // and `mqtt` (an `answeredBy` row), while a PTR reply carries one name.
        let j = job(
            "dns/ptr/10.3.1.16",
            Family::Ptr,
            "Henry-iDrac.int.leighhack.org",
            Action::DnsPtr { address: "10.3.1.16".into() },
        );
        let r = verdict(&j, &dns(&["henry-idrac.int.leighhack.org"], 0, false), 1);
        assert_eq!(r.state, State::Ok, "a name's case is not a fact about the network");
        assert_eq!(r.measured, "henry-idrac.int.leighhack.org", "the wire's case is what is reported");

        let shared = job(
            "dns/ptr/10.3.1.20",
            Family::Ptr,
            "mqtt.int.leighhack.org services1.int.leighhack.org",
            Action::DnsPtr { address: "10.3.1.20".into() },
        );
        assert_eq!(verdict(&shared, &dns(&["services1.int.leighhack.org"], 0, false), 1).state, State::Ok);
        assert_eq!(verdict(&shared, &dns(&["mqtt.int.leighhack.org"], 0, false), 1).state, State::Ok);

        // A name outside the declared set is still the finding it always was.
        let r = verdict(&shared, &dns(&["someone-else.int.leighhack.org"], 0, false), 1);
        assert_eq!(r.state, State::Fail);
        assert!(r.evidence.contains("points elsewhere"), "{}", r.evidence);
    }

    // The real rows file, if the tree has rendered one, is the best fixture there is:
    // this asserts the *shape* the module is expected to produce, and skips silently
    // when there is no build result to read.
}
