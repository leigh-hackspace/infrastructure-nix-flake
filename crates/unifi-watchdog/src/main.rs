//! `unifi-watchdog` — the guard for the one UniFi failure that never recovers.
//!
//! Ubiquiti's Network Application runs inside the UniFi OS appliance container,
//! where the JVM supervises its own MongoDB on port 27117. When that `mongod`
//! dies — and it dies on `ENOSPC`, `docs/unifi-os-server.md` §the 27117 wedge —
//! one `mongo-db` driver thread can end up wedged inside the driver's
//! server-discovery retry path **while holding the application's own MongoDB
//! lock**. It then spins at ~100 % of a core forever, and every worker the pool
//! spawns queues behind that lock and never runs. Nothing about the box looks
//! broken from outside: devices inform and get `HTTP 200` in a millisecond, the
//! UI loads, `mongod` answers `ping`, and one core is simply gone. It is not
//! slow, not deadlocked in the classic sense, and never self-clears — measured
//! on 2026-12-04 at 97.9 % of a core for 23.5 h with 228 workers `BLOCKED`.
//!
//! So this is a *narrow* guard, not a general "is the controller healthy" probe.
//! Other failures are already covered by the alert board: the container dying is
//! `HostDown`/`ServiceFailed`, the UI answering badly is a gatus endpoint, and
//! the disk that caused it is `DiskSpaceLow`. This binary covers the one state
//! the rest of the stack is structurally blind to — a thread that is neither up
//! nor down — and the only repair that clears it, which is restarting the
//! in-container unit.
//!
//! Three modes, and the exit code is the interface, because the timer is the
//! only thing running this and the journal is the only record:
//!
//! * `check` — sample and decide. `0` healthy, `10` wedged, `20` unknown.
//! * `heal` — decide, and if wedged run the restart the unit supplies, unless
//!   the rate limit defers it. Same codes, plus `30` the restart failed and
//!   `40` deferred. A non-zero exit makes the oneshot land in `failed`, which
//!   the existing `ServiceFailed` rule already alerts on — so "the guard had to
//!   intervene" needs no new exporter, no new scrape row and no new alert rule.
//! * `status` — print one window's reading and exit 0 regardless. For a human
//!   asking "is it wedged *right now*", where a non-zero code would be a lie
//!   about a question that was never a check.
//!
//! What this program deliberately does **not** do:
//!
//! * **It does not know the container.** It is given a program and arguments
//!   (`--restart-command` / `--restart-arg`) and runs them, so `podman`, the
//!   container's name and the unit's name all live in
//!   `machines/services1/services/unifi-os-server.nix` next to the rest of the
//!   appliance contract. This binary has no `podman` in it and cannot restart
//!   the wrong thing.
//! * **It does not diagnose.** It never reads a log, a thread dump or `mongod`'s
//!   port. Recognising *why* the wedge happened is a human's job with
//!   `docs/unifi-os-server.md`; this only recognises *that* it is happening.
//! * **It does not print secrets.** No log line, no file it reads and no argv it
//!   takes can contain a credential: the wedge is a thread name and a number,
//!   and the restart command is a store path the unit already knows.
//!
//! The four modules are four jobs: [`cli`] reads argv, [`plan`] decides,
//! [`proc`] reads `/proc`, and this file is the sequence and the one external
//! command.

mod cli;
mod plan;
mod proc;

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cli::{Config, Mode, USAGE};
use plan::{heal_gate, verdict, HealGate, Interval, Policy, Verdict};

/// The one line the journal gets per run: verdict, numbers, and which arm fired.
/// Everything a reader needs to agree or disagree, and nothing else.
fn report(v: &Verdict, pid: u64) -> String {
    match v {
        Verdict::Wedged {
            tid,
            name,
            pct,
            thread_count,
            intervals,
        } => format!(
            "WEDGED java pid={pid} thread '{name}' tid={tid} {pct:.1}% of a core in all \
             {intervals} intervals, with {thread_count} live threads of that name"
        ),
        Verdict::Healthy {
            hottest,
            thread_count,
        } => match hottest {
            Some(h) => format!(
                "healthy java pid={pid} hottest '{name}' tid={tid} {pct:.1}% of a core, \
                 {thread_count} live threads of the watched name",
                name = h.name,
                tid = h.tid,
                pct = h.pct
            ),
            None => format!(
                "healthy java pid={pid} watched thread class absent, {thread_count} live threads"
            ),
        },
        Verdict::Unknown(why) => format!("unknown java pid={pid}: {why}"),
    }
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.iter().any(|a| a == "--help" || a == "-h") {
        print!("{USAGE}");
        std::process::exit(0);
    }
    let c = match cli::parse(&argv) {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("unifi-watchdog: {msg}");
            std::process::exit(2);
        }
    };

    // One PID resolution per run. The controller restarts far more slowly than
    // the timer fires, so a PID that changed mid-window means the app came back
    // on its own — and `plan::verdict` reports the class disappearing as
    // `Unknown`, which the timer re-checks next tick rather than healing.
    let pid = match c.java_pid {
        Some(p) => p,
        None => match proc::discover_java_pid() {
            Ok(p) => p,
            Err(proc::Discover::None) => {
                println!("unknown: no java process — the controller is not running");
                std::process::exit(20);
            }
            Err(proc::Discover::Ambiguous(v)) => {
                eprintln!(
                    "unifi-watchdog: {} java processes ({}); pass --java-pid rather than guess",
                    v.len(),
                    v.iter()
                        .map(|p| p.to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                std::process::exit(2);
            }
            Err(proc::Discover::Unreadable(e)) => {
                eprintln!("unifi-watchdog: {e}");
                std::process::exit(20);
            }
        },
    };

    let policy = Policy {
        thread_name: c.thread_name.clone(),
        thread_pct: c.thread_pct,
        max_threads: c.max_threads,
        ticks_per_second: proc::CLK_TCK,
    };

    let window = match sample_window(pid, c.samples, c.interval_secs) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("unifi-watchdog: {e}");
            std::process::exit(20);
        }
    };

    let v = verdict(&policy, &window);
    println!("{}", report(&v, pid));

    match c.mode {
        Mode::Status => std::process::exit(0),
        Mode::Check => std::process::exit(v.exit_code()),
        Mode::Heal => std::process::exit(heal(&c, &v, pid)),
    }
}

/// `samples` snapshots, `interval_secs` apart, paired into `samples - 1`
/// intervals.
///
/// Each pair carries its *own* measured wall-clock duration, never the
/// requested interval: a scheduler hiccup that makes one gap 5.4 s instead of
/// 5.0 s would otherwise inflate that interval's percentage, and a false `Wedged`
/// is a controller restarted for no reason. The clock is read per sample, so
/// every interval divides by the seconds it actually covered.
fn sample_window(pid: u64, samples: usize, interval_secs: u64) -> Result<Vec<Interval>, String> {
    let mut out = Vec::with_capacity(samples.saturating_sub(1));
    let mut prev = proc::threads(pid)?;
    let mut prev_at = Instant::now();
    for _ in 1..samples {
        std::thread::sleep(Duration::from_secs(interval_secs));
        let now = proc::threads(pid)?;
        let at = Instant::now();
        out.push(Interval {
            seconds: at.duration_since(prev_at).as_secs_f64(),
            before: prev,
            after: now.clone(),
        });
        prev = now;
        prev_at = at;
    }
    Ok(out)
}

/// The repair, and the only thing here with a side effect.
fn heal(c: &Config, v: &Verdict, pid: u64) -> i32 {
    if !v.is_wedged() {
        return v.exit_code();
    }
    let now = epoch_now();
    let last = read_state(&c.state_file);
    match heal_gate(last, now, c.min_interval) {
        HealGate::Deferred { last, remaining } => {
            // The wedge is real and the rate limit is the reason nothing ran. That
            // is exit 40 rather than 0, because "wedged, doing nothing" is exactly
            // the finding a human needs to see on the alert board.
            println!(
                "DEFERRED java pid={pid} is wedged but the last heal was {last}; \
                 {remaining}s of the {}s minimum remains",
                c.min_interval
            );
            return 40;
        }
        HealGate::Never | HealGate::Proceed => {}
    }

    let cmd = c
        .restart_command
        .as_ref()
        .expect("cli::parse refuses heal without --restart-command");
    if c.dry_run {
        // argv, never a shell string: what `heal` would run is what `--dry-run`
        // prints, so a drill cannot disagree with the real thing.
        println!(
            "DRY-RUN would heal java pid={pid}: {cmd} {}",
            c.restart_args.join(" ")
        );
        return 10;
    }

    // Record the attempt *before* running it. A heal that got as far as sending
    // the restart and then lost the box (the container's own shutdown path can
    // take the host's systemd with it under load) would otherwise leave no
    // record, and the next tick would start a second restart while the first is
    // still in flight — two restarts of a live controller in one minute.
    write_state(&c.state_file, now);

    println!("HEALING java pid={pid}: running {cmd} {}", c.restart_args.join(" "));
    match run_bounded(cmd, &c.restart_args, c.restart_timeout) {
        Ok(true) => {
            println!("healed java pid={pid}: the restart command exited 0");
            10
        }
        Ok(false) => {
            eprintln!("unifi-watchdog: the restart command failed; {cmd} is what to look at");
            30
        }
        Err(e) => {
            eprintln!("unifi-watchdog: {e}");
            30
        }
    }
}

/// Run a program and wait for it, giving up at `timeout_secs`.
///
/// Bounded inside the program rather than left to the unit's `TimeoutStartSec`,
/// for the reason `crates/ups-watchdog` keeps: when the deadline kills the unit,
/// the *child* it spawned is not necessarily reaped with it, and a `systemctl
/// restart` left running after the watchdog "failed" is a controller being
/// bounced by a process nobody is watching. `Ok(true)`/`Ok(false)` is the exit
/// status; `Err` is the timeout or a failure to spawn at all.
fn run_bounded(cmd: &str, args: &[String], timeout_secs: u64) -> Result<bool, String> {
    let mut child = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot run {cmd}: {e}"))?;

    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        match child.try_wait().map_err(|e| format!("cannot wait on {cmd}: {e}"))? {
            Some(status) => return Ok(status.success()),
            None => {
                if Instant::now() >= deadline {
                    // Killing the direct child is all that can be done without a
                    // process group, and it is why the unit also carries its own
                    // TimeoutStartSec as the backstop for a wedged grandchild.
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{cmd} exceeded {timeout_secs}s and was killed"));
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
}

fn epoch_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The last heal's epoch, or `None` when there is no usable record.
///
/// A missing, empty, corrupt or unreadable file is `None` — "never healed" —
/// which errs toward *allowing* a heal. That direction is deliberate: a wedged
/// controller burns a core and stalls its worker pool indefinitely, so a
/// spurious extra restart after a filesystem hiccup is the cheaper mistake.
fn read_state(path: &Path) -> Option<u64> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
}

fn write_state(path: &Path, when: u64) {
    // Best effort: a failed write must not abort a heal that is already needed,
    // and the next `read_state` of an absent file is "never healed".
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(mut f) = fs::File::create(path) {
        let _ = writeln!(f, "{when}");
    }
}
