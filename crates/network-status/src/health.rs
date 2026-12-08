//! The Servers tab's health channel: load and RAM per row, from each box's own
//! node_exporter on `:9100` (`common/exporters.nix`).
//!
//! Why the exporter and not Prometheus's answers: Prometheus names a scrape
//! interval (30 s plus latency) instead of this box's meter at this second, and
//! Prometheus lives on one box's loopback. The exporter is the same socket
//! `machines/services1/services/observability.nix` already scrapes per box, so
//! the page and the alert board read one number, and the thresholds they judge
//! it by are `common/health-thresholds.nix` — the one table both read, so a row
//! the page colours amber is a row the alert board would already have called
//! amber.
//!
//! Rule 31 is the shape of the cache: keep the last known value while the socket
//! is down, and say which of the two you are serving. A fetch therefore never
//! blocks the answer — the handler serves the cache and refreshes *behind* it,
//! on `--health-refresh` seconds, because five boxes' ~200 KB every 5 s is
//! ~200 KB/s of LAN for a number that moves on the minute. The row carries
//! `asked` (when this box last dialled), `age` (when the reading was taken) and
//! `kept` (true when the page is serving a reading from an earlier window).
//!
//! The parse is exacting on purpose, and the reasons are measurements
//! (`docs/follow-ups.md`, 2026-12-01):
//!
//!   * names are compared on the half before the first space (and before any
//!     `{`), so `node_load1` cannot match `node_load15`;
//!   * the CPU count is a **count** of `node_cpu_seconds_total` lines with
//!     `mode="idle"` — this exporter version prints no `node_cpu_count`, and
//!     aarch64's `mode="idle_nick"` must not join the count, so the mode value
//!     is matched exactly, not by substring;
//!   * memory is `node_memory_MemAvailable_bytes` over `node_memory_MemTotal_bytes`
//!     — what the box can still get, deliberately not `MemFree`: the page cache
//!     and dirty buffers are reclaimable, so an alert built on `MemFree` lies.
//!
//! The `tone` list is closed and the page translates it rather than deriving it:
//! `ok`/`warn`/`unreadable`/`no-route`/`off`/`pending`. Amber-only — red in that
//! table belongs to the reachability verdict, which is a different question
//! (`judge()` in `servers.rs`), and one answer must not borrow the other's colour.

use crate::json::{jopt_num, opt_str};
use common_json::quoted;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

/// The dial's body budget. node_exporter prints ~174–258 KB on the fleet boxes
/// (measured 2026-12-01), but the metrics this module reads — load, memory, the
/// CPU-mode counters — are all inside the first few hundred KB of exposition
/// order in practice; a box printing more gets the head of its own file rather
/// than an unanswered question, and `ncpu: null` says so on the row.
const BODY_BUDGET: usize = 512 * 1024;

/// What this dashboard was told about the health channel: the exporter's port
/// (0 disables it), the cache window, and the two thresholds — the same pair
/// `common/health-thresholds.nix` gives the Prometheus alert rules.
#[derive(Clone, Debug)]
pub struct HealthCfg {
    pub port: u16,
    pub refresh_secs: u64,
    pub load_factor: f64,
    pub mem_pct: f64,
}

/// One row's health as the wire and the page see it. `kept` is rule 31's
/// sentence as a boolean: the numbers are real, and they are not from this
/// window.
#[derive(Clone, Debug)]
pub struct HealthRow {
    pub load1: Option<f64>,
    pub load5: Option<f64>,
    pub load15: Option<f64>,
    /// Counted `mode="idle"` lines of `node_cpu_seconds_total`; null when the
    /// body did not carry the counter at all. Zero is a different fact and is
    /// printed as zero.
    pub ncpu: Option<u64>,
    pub mem_avail: Option<u64>,
    pub mem_total: Option<u64>,
    /// `mem_avail / mem_total * 100` — the share of RAM still available, the
    /// shape the `LowMemory` alert reads.
    pub avail_pct: Option<f64>,
    /// One of `ok`/`warn`/`unreadable`/`no-route`/`pending`. `off` is never
    /// emitted per row: a disabled channel nulls the whole cell instead.
    pub tone: &'static str,
    /// Why there is no reading, in the OS's or this dial's own words.
    pub error: Option<String>,
    /// When this box last dialled the exporter (unix seconds).
    pub asked: i64,
    /// When the reading was taken (unix seconds).
    pub age: i64,
    /// True when the served reading is from an earlier window than `asked`.
    pub kept: bool,
}

/// A cached reading and the moment it was taken.
#[derive(Clone)]
pub struct Reading {
    row: HealthRow,
    at: i64,
}

/// The process-wide cache, keyed by address. Lives in `State` so a restart
/// starts honest: the first page after a deploy says `pending`, which is the
/// truth about a channel this box has not asked yet.
pub type Cache = Mutex<HashMap<IpAddr, Reading>>;

pub fn new_cache() -> Cache {
    Mutex::new(HashMap::new())
}

/// Serve the cache for one row: `kept`/`age` are computed here rather than
/// stored, so a cache entry cannot serve its own age as fresh. `no_route` is
/// the reachability verdict bleeding into the tone list on purpose — §8's rule
/// that `unreachable` is read before `dark` applies to the health column too,
/// and the fetch is not made for a box this router cannot reach.
pub fn serve(cache: &Cache, ip: IpAddr, reachable: bool, now: i64) -> HealthRow {
    if !reachable {
        return HealthRow {
            load1: None,
            load5: None,
            load15: None,
            ncpu: None,
            mem_avail: None,
            mem_total: None,
            avail_pct: None,
            tone: "no-route",
            error: Some("this router has no route to the address".into()),
            asked: now,
            age: now,
            kept: false,
        };
    }
    let g = cache.lock().unwrap_or_else(|e| e.into_inner());
    match g.get(&ip) {
        None => HealthRow {
            load1: None,
            load5: None,
            load15: None,
            ncpu: None,
            mem_avail: None,
            mem_total: None,
            avail_pct: None,
            tone: "pending",
            error: None,
            asked: now,
            age: now,
            kept: false,
        },
        Some(r) => HealthRow {
            load1: r.row.load1,
            load5: r.row.load5,
            load15: r.row.load15,
            ncpu: r.row.ncpu,
            mem_avail: r.row.mem_avail,
            mem_total: r.row.mem_total,
            avail_pct: r.row.avail_pct,
            tone: r.row.tone,
            error: r.row.error.clone(),
            asked: now,
            age: now - r.at,
            kept: r.at != now,
        },
    }
}

/// One target's dial result, as the fetcher stores it.
struct Fetched {
    row: HealthRow,
    at: i64,
}

/// Refresh every target that is due, concurrently, **without holding the cache
/// lock across a dial**: the handler serves the cache and this runs behind it,
/// so a slow box delays its own next reading and nobody's answer.
pub fn fetch_all(
    cache: &Cache,
    targets: &[Arc<(String, IpAddr)>],
    cfg: &HealthCfg,
    now: i64,
) {
    let timeout = std::time::Duration::from_secs(2);
    // Which targets are due. Computed under the lock, acted on after it is
    // dropped: the dial is the slow half and the lock is the page's.
    let due: Vec<Arc<(String, IpAddr)>> = {
        let g = cache.lock().unwrap_or_else(|e| e.into_inner());
        targets
            .iter()
            .filter(|t| match g.get(&t.1) {
                None => true,
                Some(r) => now - r.at >= cfg.refresh_secs.max(1) as i64,
            })
            .cloned()
            .collect()
    };
    if due.is_empty() {
        return;
    }
    let fresh = std::thread::scope(|s| {
        let handles: Vec<_> = due
            .iter()
            .map(|t| {
                let ip = t.1;
                s.spawn(move || (ip, fetch_one(ip, cfg, now, timeout)))
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|h| h.join().ok())
            .collect::<Vec<(IpAddr, Fetched)>>()
    });
    let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
    for (ip, f) in fresh {
        g.insert(ip, Reading { row: f.row, at: f.at });
    }
}

fn fetch_one(ip: IpAddr, cfg: &HealthCfg, now: i64, timeout: std::time::Duration) -> Fetched {
    let got = crate::net::get(ip, cfg.port, "/metrics", timeout, BODY_BUDGET);
    if !got.dial.ok {
        // A refused dial is this router's measurement, not a dead box — the
        // same rule the status dial follows (`docs/ups-and-fleet-shutdown.md`
        // §8). The row prints the OS's words and the tone says "unreadable",
        // never "off".
        let err = got
            .dial
            .error
            .clone()
            .unwrap_or_else(|| "no usable answer from the exporter".into());
        return Fetched {
            row: blank("unreadable", Some(err), now),
            at: now,
        };
    }
    let body = String::from_utf8_lossy(&got.body).into_owned();
    let mut row = parse(&body, cfg);
    row.asked = now;
    Fetched { row, at: now }
}

fn blank(tone: &'static str, error: Option<String>, now: i64) -> HealthRow {
    HealthRow {
        load1: None,
        load5: None,
        load15: None,
        ncpu: None,
        mem_avail: None,
        mem_total: None,
        avail_pct: None,
        tone,
        error,
        asked: now,
        age: 0,
        kept: false,
    }
}

/// The parse: exact names, exact mode values, no invention.
fn parse(body: &str, cfg: &HealthCfg) -> HealthRow {
    let mut load1: Option<f64> = None;
    let mut load5: Option<f64> = None;
    let mut load15: Option<f64> = None;
    let mut mem_avail: Option<u64> = None;
    let mut mem_total: Option<u64> = None;
    let mut ncpu: Option<u64> = None;
    for line in body.lines() {
        let line = line.trim_start();
        if line.starts_with('#') {
            continue;
        }
        let mut it = line.split_whitespace();
        let Some(name) = it.next() else { continue };
        let Some(value) = it.next() else { continue };
        // The half before the first space or `{`, so `node_load1` cannot match
        // `node_load15` and a labelled sample's braces cannot ride along.
        let bare = name.split([' ', '{']).next().unwrap_or(name);
        match bare {
            "node_load1" => load1 = value.parse().ok(),
            "node_load5" => load5 = value.parse().ok(),
            "node_load15" => load15 = value.parse().ok(),
            "node_memory_MemAvailable_bytes" =>
                // The fleet's exporter prints some values in Go's %g form
                // (`8.201834496e+09`, measured on services1 2026-12-08), which
                // `u64::from_str` rejects: parse as a float, then truncate. A
                // byte count has no fractional part worth keeping.
                mem_avail = value.parse::<f64>().ok().map(|v| v as u64),
            "node_memory_MemTotal_bytes" =>
                mem_total = value.parse::<f64>().ok().map(|v| v as u64),
            // The count, and the mode is matched with its **closing quote**:
            // aarch64's `mode="idle_nick"` is not an idle line for this
            // purpose, and `mode="idle"` cannot match inside it.
            "node_cpu_seconds_total"
                if line.contains(r#"mode="idle""#) =>
            {
                *ncpu.get_or_insert(0) += 1;
            }
            _ => {}
        }
    }
    let avail_pct = match (mem_avail, mem_total) {
        (Some(a), Some(t)) if t > 0 => Some((a as f64 / t as f64) * 100.0),
        _ => None,
    };
    let tone = judge(&load5, ncpu, avail_pct, cfg);
    HealthRow {
        load1,
        load5,
        load15,
        ncpu,
        mem_avail,
        mem_total,
        avail_pct,
        tone,
        error: None,
        asked: 0,
        age: 0,
        kept: false,
    }
}

/// `ok` or `warn`, on the two numbers the alert board judges on: load per CPU
/// above `load_factor`, or less than `mem_pct` of RAM still available. Either
/// missing is `pending`/`unreadable` territory rather than a verdict, and a box
/// whose body carried no CPU counter at all is `unreadable` — the load has no
/// denominator here, and guessing one is how a page lies.
fn judge(load5: &Option<f64>, ncpu: Option<u64>, avail_pct: Option<f64>, cfg: &HealthCfg) -> &'static str {
    let (Some(l), Some(n), Some(p)) = (load5, ncpu, avail_pct) else {
        return "unreadable";
    };
    if *l > cfg.load_factor * n as f64 || p < cfg.mem_pct {
        "warn"
    } else {
        "ok"
    }
}

/// The row's `health` object, or `null` — the disabled channel, the same shape
/// rule as the status URL: a null says "not asked", where `{}` would say
/// "asked, nothing there", which are different facts.
pub fn row_json(h: Option<&HealthRow>) -> String {
    let Some(h) = h else {
        return "null".into();
    };
    format!(
        "{{\"load1\":{},\"load5\":{},\"load15\":{},\"ncpu\":{},\"mem_avail\":{},\"mem_total\":{},\"avail_pct\":{},\"tone\":{},\"error\":{},\"asked\":{},\"age\":{},\"kept\":{}}}",
        jopt_num(h.load1),
        jopt_num(h.load5),
        jopt_num(h.load15),
        h.ncpu.map(|n| n.to_string()).unwrap_or_else(|| "null".into()),
        h.mem_avail.map(|n| n.to_string()).unwrap_or_else(|| "null".into()),
        h.mem_total.map(|n| n.to_string()).unwrap_or_else(|| "null".into()),
        jopt_num(h.avail_pct),
        quoted(h.tone),
        opt_str(h.error.as_deref()),
        h.asked,
        h.age,
        h.kept,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> HealthCfg {
        HealthCfg {
            port: 9100,
            refresh_secs: 30,
            load_factor: 2.0,
            mem_pct: 10.0,
        }
    }

    #[test]
    fn the_parse_reads_the_four_facts_and_ignores_the_rest() {
        // The exactness rules as a test: node_load1 must not match node_load15,
        // idle_nick must not join the count, and a comment line is not a sample.
        let body = concat!(
            "# HELP node_load1 1m load average.\n",
            "node_load1{cpu=\"0\"} 2.83\n",
            "node_load5 2.96\n",
            "node_load15 3.10\n",
            "node_cpu_seconds_total{cpu=\"0\",mode=\"idle\"} 12345.6\n",
            "node_cpu_seconds_total{cpu=\"1\",mode=\"idle\"} 12340.1\n",
            "node_cpu_seconds_total{cpu=\"2\",mode=\"idle\"} 12299.7\n",
            "node_cpu_seconds_total{cpu=\"3\",mode=\"idle\"} 12301.2\n",
            "node_cpu_seconds_total{cpu=\"0\",mode=\"user\"} 999.9\n",
            "node_cpu_seconds_total{cpu=\"1\",mode=\"idle_nick\"} 42.0\n",
            "node_memory_MemAvailable_bytes 7.7e9\n",
            "node_memory_MemTotal_bytes 1.66e10\n",
        );
        let row = parse(body, &cfg());
        assert_eq!(row.load1, Some(2.83), "node_load1, not node_load15");
        assert_eq!(row.load5, Some(2.96));
        assert_eq!(row.load15, Some(3.10));
        assert_eq!(row.ncpu, Some(4), "idle_nick is not an idle line, and there are four idle CPUs");
        assert_eq!(row.mem_avail, Some(7_700_000_000), "Go's %g form parses: the fleet's exporter prints it");
        assert_eq!(row.mem_total, Some(16_600_000_000));
        assert!((row.avail_pct.unwrap() - 46.38).abs() < 0.1);
        assert_eq!(row.tone, "ok", "services1's measured day: healthy on the fleet's own rules");
    }

    #[test]
    fn warn_when_load_is_over_the_factor_or_memory_is_low() {
        let c = cfg();
        // load 9 on 4 CPUs: over 2× the count.
        let body = "node_load5 9.0\nnode_cpu_seconds_total{cpu=\"0\",mode=\"idle\"} 1\n\
node_memory_MemAvailable_bytes 10000000000\nnode_memory_MemTotal_bytes 16000000000\n";
        assert_eq!(parse(body, &c).tone, "warn");
        // 6% of RAM still available: under the 10% rule.
        let body = "node_load5 1.0\nnode_cpu_seconds_total{cpu=\"0\",mode=\"idle\"} 4\n\
node_memory_MemAvailable_bytes 1000000000\nnode_memory_MemTotal_bytes 16000000000\n";
        assert_eq!(parse(body, &c).tone, "warn");
        // A body with no CPU counter has no denominator: not a verdict.
        let body = "node_load5 1.0\nnode_memory_MemAvailable_bytes 16000000000\nnode_memory_MemTotal_bytes 16000000000\n";
        assert_eq!(parse(body, &c).tone, "unreadable");
    }

    #[test]
    fn the_cache_serves_what_is_there_and_says_when_it_is_old() {
        let cache = new_cache();
        let now = 1_000_000;
        // Nothing asked yet: pending, and the page says so.
        let h = serve(&cache, "10.3.1.20".parse().unwrap(), true, now);
        assert_eq!(h.tone, "pending");
        assert!(!h.kept);
        // A stored reading: the age is computed from when it was taken, and a
        // reading taken this instant is not "kept".
        {
            let mut g = cache.lock().unwrap();
            g.insert(
                "10.3.1.20".parse().unwrap(),
                Reading {
                    row: HealthRow {
                        load5: Some(1.5),
                        tone: "ok",
                        ..blank("ok", None, now - 65)
                    },
                    at: now - 65,
                },
            );
        }
        let h = serve(&cache, "10.3.1.20".parse().unwrap(), true, now);
        assert_eq!(h.tone, "ok");
        assert_eq!(h.age, 65);
        assert!(h.kept, "a reading from an earlier window is kept, and says so");
        // No route: the fetch is not made and the tone says the router is the
        // broken part — §8's ordering rule, one column over.
        let h = serve(&cache, "10.3.1.21".parse().unwrap(), false, now);
        assert_eq!(h.tone, "no-route");
    }

    #[test]
    fn a_disabled_port_nulls_the_cell_rather_than_answering_empty() {
        // `row_json` on None is the wire's "not asked"; the handler passes None
        // when `--health-port 0`, exactly as it passes no status URL when the
        // status port is off.
        assert_eq!(row_json(None), "null");
    }
}