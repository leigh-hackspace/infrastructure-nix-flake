//! Running a pass: a bounded thread pool over the job list, and the rows it produces.
//!
//! The box this runs on has 12 threads and a gigabit port (`machines/services4/README.md`),
//! and a full pass is ~250 dials — enough that serialising them would make a pass longer
//! than the timer that starts it. So the jobs are dispatched to `--threads` workers and
//! each one is individually bounded (`dial.rs`'s connect and read timeouts, `--max-time`
//! on curl, `timeout` around the two subprocesses). There is **no global pass deadline**,
//! because a deadline that abandons in-flight jobs would produce a pass whose missing
//! rows look like rows nobody asked about; instead every job either returns or reports
//! its own timeout, and the oneshot unit's `TimeoutStartSec` is the outer backstop (in
//! which case the state file on disk is simply the previous pass's, and the page's age is
//! what says so — see `state.rs`).
//!
//! A worker that panics yields an `unknown` row naming the panic rather than killing the
//! pass: one family's bug cannot be allowed to take the other seven families' answers
//! with it, and a pass that writes nothing leaves the page silently stale.

use crate::check::Action;
use crate::check::Job;
use crate::check::Outcome;
use crate::check::Row;
use crate::dial;
use crate::dns;
use crate::rows::Rows;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

/// What to dial with, and for how long. Every field is a flag on the unit, so a
/// deployed timeout is readable in the rendered service file rather than compiled in.
#[derive(Debug, Clone)]
pub struct Config {
    /// Per-socket timeout for a DNS query and a TCP connect.
    pub timeout: Duration,
    /// DNS attempts. Two, so one lost UDP datagram does not read as an outage.
    pub dns_attempts: u32,
    /// `curl`'s `--max-time` for an HTTPS GET through the door.
    pub curl: String,
    pub curl_timeout: Duration,
    pub openssl: String,
    pub ssh_keyscan: String,
    /// The coreutils `timeout` wrapping each subprocess (rule 11).
    pub timeout_bin: String,
    pub subprocess_timeout: Duration,
    /// Worker threads. 0 means "as many as the box has cores".
    pub threads: usize,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            timeout: Duration::from_secs(2),
            dns_attempts: 2,
            curl: "curl".into(),
            curl_timeout: Duration::from_secs(8),
            openssl: "openssl".into(),
            ssh_keyscan: "ssh-keyscan".into(),
            timeout_bin: "timeout".into(),
            subprocess_timeout: Duration::from_secs(8),
            threads: 0,
        }
    }
}

/// Ask everything in `jobs` and return one row per job (in `jobs`' order) plus the wall
/// time the pass took — so the state file's `durationMs` is measured, not inferred from
/// the gap between two timer firings, which is a different number.
pub fn run(rows: &Arc<Rows>, jobs: Vec<Job>, cfg: &Config) -> (Vec<Row>, u64) {
    let now = crate::epoch();
    if jobs.is_empty() {
        return (Vec::new(), 0);
    }
    let started = Instant::now();
    let threads = cfg.threads.max(1).min(jobs.len());
    let cursor = Arc::new(AtomicUsize::new(0));
    let jobs = Arc::new(jobs);
    let (tx, rx) = mpsc::channel::<(usize, Outcome)>();

    let mut handles = Vec::with_capacity(threads);
    for _ in 0..threads {
        let cursor = Arc::clone(&cursor);
        let jobs = Arc::clone(&jobs);
        let rows = Arc::clone(rows);
        let cfg = cfg.clone();
        let tx = tx.clone();
        handles.push(thread::spawn(move || {
            loop {
                let i = cursor.fetch_add(1, Ordering::Relaxed);
                let job = match jobs.get(i) {
                    Some(job) => job.clone(),
                    None => break,
                };
                if tx.send((i, guarded(&job, &rows, &cfg))).is_err() {
                    // The collector is gone, so nobody is reading: stop asking.
                    break;
                }
            }
        }));
    }
    drop(tx);

    let total = jobs.len();
    let mut outcomes: Vec<Option<Outcome>> = (0..total).map(|_| None).collect();
    for (i, outcome) in rx.iter() {
        if i < outcomes.len() {
            outcomes[i] = Some(outcome);
        }
    }
    for h in handles {
        let _ = h.join();
    }

    let mut fresh = Vec::with_capacity(total);
    for (i, job) in jobs.iter().enumerate() {
        // `None` means the collector saw fewer messages than there were jobs, which the
        // loop above can only produce if a worker died without sending — and `guarded`
        // catches panics, so it cannot. Rather than invent an answer, name the gap.
        let outcome = outcomes[i].clone().unwrap_or_else(|| Outcome::Unavailable {
            why: "the runner produced no outcome for this job".into(),
        });
        fresh.push(crate::verdict::verdict(job, &outcome, now));
    }
    (fresh, started.elapsed().as_millis() as u64)
}

/// One job, with a panic turned into an answer: one family's bug may not take the other
/// seven families' answers with it, because a pass that writes nothing leaves every page
/// on the network silently stale.
fn guarded(job: &Job, rows: &Rows, cfg: &Config) -> Outcome {
    match catch_unwind(AssertUnwindSafe(|| execute(job, rows, cfg))) {
        Ok(outcome) => outcome,
        Err(_) => Outcome::Unavailable {
            why: format!("the {} job panicked", job.family.id()),
        },
    }
}

/// Ask one job. The only place a socket or a subprocess is touched for a job.
pub fn execute(job: &Job, rows: &Rows, cfg: &Config) -> Outcome {
    match &job.action {
        Action::IPv4 { fqdn } => {
            let addrs = rows.expected_addrs(fqdn);
            let v4s: Vec<&String> = addrs.iter().filter(|a| !a.contains(':')).collect();
            if v4s.len() == 1 {
                Outcome::Structural {
                    detail: String::new(),
                }
            } else {
                Outcome::Structural {
                    detail: format!(
                        "the router's hosts files list {} IPv4 line(s) for this name: {}",
                        v4s.len(),
                        v4s.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" ")
                    ),
                }
            }
        }
        Action::DnsA { fqdn } => ask(rows.dns.as_str(), fqdn, dns::TYPE_A, cfg),
        Action::DnsAaaa { fqdn } => ask(rows.dns.as_str(), fqdn, dns::TYPE_AAAA, cfg),
        Action::DnsPtr { address } => {
            let name = reverse_name(address);
            match name {
                Some(n) => ask(rows.dns.as_str(), &n, dns::TYPE_PTR, cfg),
                None => Outcome::Dns {
                    addrs: Vec::new(),
                    rcode: 0,
                    tc: false,
                    attempts: 0,
                    error: Some(format!("{address} is not an IPv4 address, so it has no in-addr.arpa name")),
                },
            }
        }
        Action::Https { url } => {
            let h = dial::https(&cfg.curl, url, cfg.curl_timeout);
            Outcome::Http {
                code: h.code,
                error: h.error,
            }
        }
        Action::Tcp { address, port } => Outcome::Tcp {
            state: dial::connect(address, *port, cfg.timeout),
        },
        Action::SshKey { address, key_type } => {
            let s = dial::ssh_keyscan(
                &cfg.ssh_keyscan,
                &cfg.timeout_bin,
                address,
                key_type,
                cfg.subprocess_timeout,
            );
            Outcome::Keys {
                offered: s.keys,
                error: s.error,
            }
        }
        Action::Cert { address, sni } => {
            let c = dial::cert(
                &cfg.openssl,
                &cfg.timeout_bin,
                address,
                sni,
                443,
                cfg.subprocess_timeout,
            );
            // The `sni` the row's evidence names comes from the *job*, so the outcome
            // carries only what was measured.
            Outcome::Cert {
                not_after_unix: c.not_after_unix,
                error: c.error,
            }
        }
    }
}

fn ask(server: &str, name: &str, qtype: u16, cfg: &Config) -> Outcome {
    match dns::ask(server, name, qtype, cfg.timeout, cfg.dns_attempts) {
        Ok(a) => Outcome::Dns {
            addrs: a.addrs,
            rcode: a.rcode,
            tc: a.tc,
            attempts: a.attempts,
            error: None,
        },
        Err(e) => Outcome::Dns {
            addrs: Vec::new(),
            rcode: 0,
            tc: false,
            attempts: cfg.dns_attempts,
            error: Some(e),
        },
    }
}

/// `10.3.1.23` → `23.1.4.10.in-addr.arpa`. Only IPv4: an IPv6 PTR would need the
/// nibble-form `ip6.arpa` spelling, and no reservation's IPv6 has a PTR record to
/// check (`common/dns-records.nix`'s `ipv6` list is what the *device* configures, and
/// dnsmasq's `--add-reverse-records` covers the A records the hosts file declares).
pub fn reverse_name(address: &str) -> Option<String> {
    let octets: Vec<u8> = address
        .split('.')
        .map(|p| p.parse::<u8>().ok())
        .collect::<Option<_>>()?;
    if octets.len() != 4 {
        return None;
    }
    Some(format!(
        "{}.{}.{}.{}.in-addr.arpa",
        octets[3], octets[2], octets[1], octets[0]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverse_name_is_the_in_addr_arpa_spelling() {
        assert_eq!(reverse_name("10.3.1.23"), Some("23.1.3.10.in-addr.arpa".into()));
        assert_eq!(reverse_name("10.3.1.1"), Some("1.1.3.10.in-addr.arpa".into()));
        assert_eq!(reverse_name("2001:8b0::1"), None, "no ip6.arpa here, and no need for one");
        assert_eq!(reverse_name("10.3.1"), None);
        assert_eq!(reverse_name("10.3.1.999"), None, "an octet out of range is not an address");
    }

    #[test]
    fn an_empty_job_list_is_a_pass_that_asks_nothing() {
        let rows = test_rows(
            r#"{ "zone":"z","dns":"10.3.1.1","doorName":"gw","doorAddresses":["10.3.1.1"],
                "networks":["10.3.1.0/24"],"recordsHosts":"","intVhostHosts":"",
                "reservations":[],"doorRows":[],"hostKeys":[],"sockets":[] }"#,
        );
        assert!(run(&rows, Vec::new(), &Config::default()).0.is_empty());
    }

    #[test]
    fn a_structural_job_reports_the_hosts_files_own_inconsistency() {
        let rows = test_rows(
            r#"{ "zone":"z","dns":"10.3.1.1","doorName":"gw","doorAddresses":["10.3.1.1"],
                "networks":["10.3.1.0/24"],
                "recordsHosts":"10.3.1.2 a.z a\n10.3.1.3 a.z a\n",
                "intVhostHosts":"","reservations":[],"doorRows":[],"hostKeys":[],"sockets":[] }"#,
        );
        let job = Job {
            id: "rows/ipv4/a.z".into(),
            family: crate::check::Family::Rows,
            subject: "a.z".into(),
            declared: "10.3.1.2 10.3.1.3".into(),
            source: "rows".into(),
            action: Action::IPv4 { fqdn: "a.z".into() },
        };
        let out = execute(&job, &rows, &Config::default());
        let row = crate::verdict::verdict(&job, &out, 1);
        assert_eq!(row.state, crate::check::State::Fail);
        assert!(row.evidence.contains("2 IPv4 line(s)"), "{}", row.evidence);
    }

    #[test]
    fn a_lost_outcome_says_so_instead_of_inventing_a_state() {
        let rows = test_rows(
            r#"{ "zone":"z","dns":"10.3.1.1","doorName":"gw","doorAddresses":["10.3.1.1"],
                "networks":["10.3.1.0/24"],"recordsHosts":"10.3.1.2 a.z a","intVhostHosts":"",
                "reservations":[],"doorRows":[],"hostKeys":[],"sockets":[] }"#,
        );
        let job = crate::check::jobs(&rows, &std::collections::BTreeMap::new(), 1, 300)
            .into_iter()
            .find(|j| j.family == crate::check::Family::Dns)
            .expect("a dns job");
        let row = crate::verdict::verdict(
            &job,
            &Outcome::Unavailable {
                why: "the runner produced no outcome for this job".into(),
            },
            1,
        );
        assert_eq!(row.state, crate::check::State::Unknown);
        assert!(row.evidence.contains("no outcome"), "{}", row.evidence);
    }

    fn test_rows(text: &str) -> Arc<Rows> {
        Arc::new(Rows::from_json(&common_json::parse(text).expect("fixture")).expect("rows"))
    }
}
