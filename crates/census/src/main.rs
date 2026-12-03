//! census — the network's declared facts, asked of the wire.
//!
//! `common/hosts.nix`, `common/dns-records.nix`, `common/vlans.nix`,
//! `common/int-dns.nix`, `common/front-door.nix` and `common/ssh-known-hosts.nix` are the
//! flake's statement of what the network is: which name answers where, which address is
//! reserved to which MAC, which vhost the door serves, which key a box's key is pinned
//! to. The tree guards them exhaustively at **evaluation** time
//! (`machines/gw/lib/check-network-tables.nix`, `machines/gw/int-dns.nix`,
//! `machines/services1/int-dns.nix`, `common/check-machine-lists.nix`) and, per AGENTS.md
//! rule 31, *"a build cannot ask and an eval must not"* — so the one thing none of them
//! can state is whether the running box agrees. `common/dns-records.nix` says so of its
//! own IPv6 field: *"'inside the prefix but owned by nobody' it cannot, and the test for
//! that is `ip -6 neigh show` on the router: `INCOMPLETE` means the address is unowned"*.
//!
//! This crate is that missing half, run from the client's seat instead of the router's:
//! a timer asks the router its own names, the door its own vhosts, the boxes their own
//! pinned keys, and reports every fact whose answer contradicts the table — with the
//! answer, the address it was asked at, and how old it is.
//!
//! It runs on `services4` (`machines/services4/census.nix`), the box with no service role
//! yet: 12 threads for a pass of ~250 parallel dials, 414 GiB of NVMe for a year of
//! history, a gigabit port, and nothing on it to disturb. It writes nothing anywhere: no
//! switch NVRAM (rule 16), no DNS record, no file on another box. Every address it dials
//! is inside a prefix `common/vlans.nix` declares (`rows::may_dial`), which is what makes
//! the units' `IPAddressDeny=any` a restatement of the code rather than a hope.
//!
//! Four modes, because the two jobs fail differently and one process would mix them
//! (the `llm-hub` shape):
//!
//! * `--once` — one pass: ask everything due, merge with the previous state, write the
//!   state file atomically, append to today's history, prune old days, print one line,
//!   exit 0. It exits 0 with red rows on purpose: it runs from a timer, and a non-zero
//!   exit there is a failed unit whose only effect is to hide the line that says *which*
//!   fact is red. What the network answered **is** the output.
//! * `--serve` — answer `GET /` (the page), `/api/state`, `/api/report`, `/api/rows`,
//!   `/api/history` and `/metrics`, reading the state file per request so a wedged pass
//!   cannot take the page down.
//! * `--status` — print `--once`'s line from the state file, without asking anyone: for
//!   `just census-status`, or for a person standing on the box.
//! * `--jobs` — print the pass's job list as JSON and dial nothing: the read-only check
//!   that the flake rendered the rows file this version reads (`just census-jobs`).
//!
//! `crates/census/README.md` owns the design: the three verdict states and why there are
//! only three, what a red row does and does not mean, the per-family semantics, and what
//! this crate cannot prove.

mod check;
mod dial;
mod dns;
mod history;
mod metrics;
mod page;
mod pass;
mod rows;
mod serve;
mod state;
mod verdict;

use check::State;
use common_service::arg;
use common_service::arg_opt;
use rows::Rows;
use std::sync::Arc;
use std::time::Duration;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Whole seconds since the epoch. A formatted timestamp would need a date library or a
/// `date` subprocess and a file a machine reads needs neither; the renderer is where
/// seconds become "12 min" (`page::ago`, the crate's only age formatter).
pub fn epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The static hostname, read from `/etc/hostname` rather than from `uname -n`: the
/// kernel's nodename keeps the *old* name after a `nixos-rebuild switch` until a boot
/// (`machines/services4/README.md` step 7 measured exactly that on this box), and a page
/// that labels its answers with a hostname the box no longer has is a fact written twice,
/// in two dialects, one of them stale.
fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn usage() -> ! {
    println!(
        "census {VERSION} — the network's declared facts, asked of the wire.

  --once                 run one pass, write --state, append --history-dir, print one line, exit 0
  --serve                answer GET / (the page), /api/state, /api/report, /api/rows, /api/history, /metrics
  --status               print --once's line from --state, without asking anyone
  --jobs                 print the pass's job list as JSON and dial nothing

  --rows PATH            the flake-rendered rows file (required; see the module)
  --state PATH           state file (required; written by --once, read by the others)
  --history-dir DIR      where to append history-<date>.jsonl (default alongside --state)
  --bind ADDR            --serve bind (default 127.0.0.1; the module opens it to the LAN)
  --port N               --serve port (default 8087)
  --interval SECONDS     the probe timer's pass length (default 300; recorded on the state file)
  --threads N            worker threads for a pass (default: the box's core count)
  --timeout SECONDS      per DNS query and TCP connect (default 2)
  --dns-retries N        DNS attempts before giving up on a name (default 2)
  --curl PATH            curl for an HTTPS GET through the door (default curl)
  --curl-timeout N       curl's --max-time (default 8)
  --openssl PATH         openssl for a certificate read (default openssl)
  --ssh-keyscan PATH     ssh-keyscan for a host-key read (default ssh-keyscan)
  --timeout-bin PATH     coreutils timeout wrapping the subprocesses (default timeout)
  --subprocess-timeout N  seconds a subprocess may run (default 8)
  --history-days N       keep day files this long (default 400)
  --help
"
    );
    std::process::exit(0);
}

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    if argv.iter().any(|a| a == "--help") {
        usage();
    }
    let mode = if argv.iter().any(|a| a == "--once") {
        Mode::Once
    } else if argv.iter().any(|a| a == "--serve") {
        Mode::Serve
    } else if argv.iter().any(|a| a == "--status") {
        Mode::Status
    } else {
        Mode::Jobs
    };

    let rows_path = arg(&argv, "--rows", None);
    let state_path = arg(&argv, "--state", None);
    if rows_path.is_empty() || state_path.is_empty() {
        eprintln!("census: --rows and --state are both required (rendered by the flake)");
        std::process::exit(2);
    }
    let history_dir = arg_opt(&argv, "--history-dir").unwrap_or_else(|| {
        // The default is the state file's own directory, so one `StateDirectory=` covers
        // both and a unit cannot point the history at a path it has no write to.
        std::path::Path::new(&state_path)
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| ".".to_string())
    });
    let bind = arg(&argv, "--bind", Some("127.0.0.1"));
    let port: u16 = arg(&argv, "--port", Some("8087")).parse().unwrap_or(8087);
    let interval: u64 = arg(&argv, "--interval", Some("300")).parse().unwrap_or(300);
    let threads: usize = arg(&argv, "--threads", Some("0")).parse().unwrap_or(0);
    let history_days: u64 = arg(&argv, "--history-days", Some("400")).parse().unwrap_or(400);

    let cfg = pass::Config {
        timeout: Duration::from_secs(arg(&argv, "--timeout", Some("2")).parse().unwrap_or(2)),
        dns_attempts: arg(&argv, "--dns-retries", Some("2")).parse().unwrap_or(2),
        curl: arg(&argv, "--curl", Some("curl")),
        curl_timeout: Duration::from_secs(
            arg(&argv, "--curl-timeout", Some("8")).parse().unwrap_or(8),
        ),
        openssl: arg(&argv, "--openssl", Some("openssl")),
        ssh_keyscan: arg(&argv, "--ssh-keyscan", Some("ssh-keyscan")),
        timeout_bin: arg(&argv, "--timeout-bin", Some("timeout")),
        subprocess_timeout: Duration::from_secs(
            arg(&argv, "--subprocess-timeout", Some("8")).parse().unwrap_or(8),
        ),
        threads: threads.max(default_threads()),
    };

    let result = match mode {
        Mode::Once => run_once(&rows_path, &state_path, &history_dir, interval, history_days, &cfg),
        Mode::Serve => serve(&bind, port, &state_path, &rows_path, &history_dir),
        Mode::Status => status(&state_path),
        Mode::Jobs => list_jobs(&rows_path, interval),
    };
    if let Err(e) = result {
        eprintln!("census: {e}");
        std::process::exit(1);
    }
}

enum Mode {
    Once,
    Serve,
    Status,
    Jobs,
}

fn default_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
}

/// One pass, and the one line the journal gets.
fn run_once(
    rows_path: &str,
    state_path: &str,
    history_dir: &str,
    interval: u64,
    history_days: u64,
    cfg: &pass::Config,
) -> Result<(), String> {
    let rows = Arc::new(Rows::load(rows_path)?);
    let previous = state::Store::load(state_path)?;
    let now = epoch();
    let asked = previous.asked_map();
    let jobs = check::jobs(&rows, &asked, now, interval);
    let (fresh, duration_ms) = pass::run(&rows, jobs, cfg);
    let merged = previous.merge(fresh.clone(), now, duration_ms, interval);
    let store = state::Store {
        hostname: hostname(),
        rows_path: rows_path.to_string(),
        ..merged
    };
    store.save(state_path)?;
    history::append(history_dir, &fresh, &store.pass)?;
    let pruned = history::prune(history_dir, history_days, now)?;

    // The journal line: what the network answered, in the order an operator scans.
    let counts = store.counts();
    let n = |k: &str| counts.get(k).and_then(|j| j.as_u64()).unwrap_or(0);
    println!(
        "census: {} facts, {} asked, {} ok, {} fail, {} unknown, {} carried in {} ms; {} day file(s) pruned",
        n("total"),
        store.pass.jobs_run,
        n("ok"),
        n("fail"),
        n("unknown"),
        n("carried"),
        store.pass.duration_ms,
        pruned.len(),
    );
    if n("fail") > 0 {
        // Which facts, not just how many: a count a person has to go and expand is a
        // count that gets ignored. Ids are short and stable, so the journal is greppable
        // by fact (`journalctl -u census-probe | grep fail`).
        let mut ids: Vec<&str> = store
            .rows
            .values()
            .filter(|r| r.state == State::Fail)
            .map(|r| r.id.as_str())
            .collect();
        ids.sort_unstable();
        println!("census: failing: {}", ids.join(" "));
    }
    Ok(())
}

/// The serving process: no sockets dialed, no state held in memory.
fn serve(bind: &str, port: u16, state_path: &str, rows_path: &str, history_dir: &str) -> Result<(), String> {
    let addr = format!(
        "{}:{}",
        if bind.contains(':') {
            format!("[{bind}]")
        } else {
            bind.to_string()
        },
        port
    );
    let served = serve::Served {
        state_path: state_path.to_string(),
        rows_path: rows_path.to_string(),
        history_dir: history_dir.to_string(),
    };
    serve::serve(&addr, served).map_err(|e| format!("cannot bind {addr}: {e}"))
}

/// The status line, from the file — the read-only verb `just census-status` uses.
fn status(state_path: &str) -> Result<(), String> {
    let store = state::Store::load(state_path)?;
    let now = epoch();
    if store.generated_unix == 0 {
        println!("census: no pass yet ({state_path} is absent or empty)");
        return Ok(());
    }
    let counts = store.counts();
    let n = |k: &str| counts.get(k).and_then(|j| j.as_u64()).unwrap_or(0);
    println!(
        "census on {}: {} facts, pass {} ago, {} ok, {} fail, {} unknown, {} carried",
        if store.hostname.is_empty() {
            "?"
        } else {
            &store.hostname
        },
        n("total"),
        page::ago(store.generated_unix, now),
        n("ok"),
        n("fail"),
        n("unknown"),
        n("carried"),
    );
    let mut ids: Vec<&str> = store
        .rows
        .values()
        .filter(|r| r.state == State::Fail)
        .map(|r| r.id.as_str())
        .collect();
    ids.sort_unstable();
    for id in ids {
        let r = &store.rows[id];
        println!(
            "  fail {id}: declared `{}` measured `{}` — {}",
            r.declared, r.measured, r.evidence
        );
    }
    Ok(())
}

/// The planned pass, as JSON: what would be asked, of whom, and against what. No
/// sockets, so it is safe on a box that builds nothing (AGENTS.md rule 22) and it is the
/// shortest way to see whether the rendered rows file is the one this version expects.
fn list_jobs(rows_path: &str, interval: u64) -> Result<(), String> {
    let rows = Rows::load(rows_path)?;
    let now = epoch();
    let jobs = check::jobs(&rows, &std::collections::BTreeMap::new(), now, interval);
    let items = jobs.iter().map(|j| {
        common_json::object(vec![
            ("id".into(), common_json::string(j.id.clone())),
            ("family".into(), common_json::string(j.family.id().to_string())),
            ("subject".into(), common_json::string(j.subject.clone())),
            ("declared".into(), common_json::string(j.declared.clone())),
            ("source".into(), common_json::string(j.source.clone())),
            ("action".into(), common_json::string(format!("{:?}", j.action))),
        ])
    });
    println!(
        "{}",
        common_json::emit(&common_json::object(vec![
            ("rowsPath".into(), common_json::string(rows_path.to_string())),
            ("zone".into(), common_json::string(rows.zone.clone())),
            ("dns".into(), common_json::string(rows.dns.clone())),
            ("networks".into(), common_json::string_array(rows.networks.clone())),
            ("jobs".into(), common_json::array(items)),
        ]), 2)
    );
    Ok(())
}
