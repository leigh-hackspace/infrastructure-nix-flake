//! llm-node: one inference engine at a time, owned by this process, on a GPU box.
//!
//! ## What this is for
//!
//! `llm-hub` (on `gw`) presents one OpenAI-compatible endpoint whose model list is a join
//! of *(box, pack)* — `services2/inkling-2-mini`, `services2/qwen3.8-flash-next-coder-iq1m`.
//! A card can only run one of those at a time, because a pack that fills 12 GiB of VRAM
//! cannot share it with another pack that fills 12 GiB of VRAM; this was measured, not
//! assumed (`machines/services2/STRATA.md`, and the Inkling run recorded in
//! `docs/llm-hub.md`). So asking for the other one has to *move the card*, and the move
//! has to happen on the box, as the user that owns the engine, without a port and without
//! root. That is this program.
//!
//! Three verbs, all of which print JSON on stdout and a reason on stderr:
//!
//! * `status` — what is loaded now, is the process still there, and whether a switch is in
//!   flight. Never asks the engine anything: a model that is loading answers slowly, and a
//!   controller that timed out on it would report the box as broken.
//! * `packs` — what this box declares it *can* load. The router-side table
//!   (`common/llm-plans.nix`) is checked against this file's ids by
//!   `common/check-llm-plans.nix`, so the two cannot drift silently (AGENTS.md rule 31's
//!   "keep the last known value and say which of the two you are serving" applies to a
//!   *declaration* too: `packs` is the box's own words, not the flake's).
//! * `ensure PACK` — start it, or say it is already running. This is the only verb that
//!   changes anything, and it is idempotent by state rather than by argument.
//!
//! ## Why units, with a child fallback
//!
//! services2 declares a systemd unit for every command pack. The unit owns the engine,
//! its environment, its log, and its memory limits. A later load never inherits an ssh
//! session's cgroup. The controller still supports a child for a box that declares no
//! unit: that fallback is supervised by `status`, not by init. A child that dies is
//! reported as `dead`, next to `loaded` and `idle`, because "this box has nothing" and
//! "this box had something and lost it" are different facts.
//!
//! ## Why lazy
//!
//! `llm-node-warm.service` loads the box's declared default pack at boot, and *only* that.
//! Loading a pack is not cheap in the way a unit start is not cheap: the Coder pack takes
//! about three minutes on services2 (that number is why
//! `machines/services2/strata-package.nix` has a build-time contract guard — a service that
//! takes minutes to load cannot be debugged by crash-looping) and Inkling about two
//! seconds. Pre-emptively loading a pack nobody asked for would hold a card against a
//! choice the human has not made yet.
//!
//! ## The lock, and what it is for
//!
//! Two requests naming two different packs can arrive together, and two switches running
//! at once on one GPU is a card with two half-loaded models. `ensure` therefore takes an
//! exclusive `O_EXCL` lock file for its whole duration and refuses to wait: the *queue* is
//! the router's business (depth, then deny — `crates/llm-hub/src/queue.rs`), and a node
//! that queues would be a second queue nobody configured. A held lock is reported as
//! `switching` by `status` and as a refusal by `ensure`, and a lock whose pid is gone is
//! stolen, because the whole point of the lock is that the process that took it can die
//! half-way through a kill.

use common_json::array;
use common_json::emit;
use common_json::null;
use common_json::number_from_int;
use common_json::object;
use common_json::parse;
use common_json::string;
use common_service::arg;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// One pack this box can load, exactly as `/etc/llm-node/packs.json` declares it.
#[derive(Debug)]
struct Pack {
    id: String,
    /// The engine command, argv. Built by the machine's module from the *same* attrs the
    /// systemd unit uses, so a flag someone tuned cannot drift into a copy here — which is
    /// the entire reason the pack file is rendered by the module rather than written by
    /// hand (AGENTS.md rule 2, one fact one place, second caller).
    argv: Vec<String>,
    /// The engine's own log, for the human who has to read why a load failed.
    log: String,
    /// Cold-load cost in milliseconds, measured on this box. Advisory: the router renders
    /// it for the human choosing a row and never routes on it.
    load_ms: u64,
    /// A systemd unit that *provides* this pack instead of a child process. services2
    /// declares one for every command pack; the Coder pack uses `strata.service`, with its
    /// own state dir, `Restart = always`, and a `ConditionPathExists` on the pack index.
    /// The node **yields** to these units: it stops the current unit to load another pack,
    /// and starts the requested unit to hand the card back. The child path remains for a
    /// box that declares no unit, and is supervised by `status`, not by init.
    unit: String,
    /// Units to stop before starting this pack — the inverse half of `unit`.
    stop_units: Vec<String>,
    /// Environment for the pack's **serve** process (not the engine it spawns: the serve
    /// layer inherits `env` from its config itself). Needed because the serve layer is what
    /// reads `STRATA_REQUEST_LINES` / `STRATA_DEBUG` / `STRATA_Q4S_DUMP`, and a row this
    /// controller starts has no unit to put them in — so without this the only way to turn a
    /// request log on was to export the variable in whatever shell typed `ensure`, which is
    /// not a fact about the box and does not survive the next `ensure` from anywhere else.
    env: Vec<(String, String)>,
}

/// The controller's state: which pack, which process, since when, and what it has done.
#[derive(Default, Clone)]
struct State {
    loaded: String,
    pid: u64,
    started_unix: u64,
    /// Total switches since the state file began — a cheap answer to "does this box thrash
    /// between packs", which is the failure mode of a queue with the wrong depth.
    switches: u64,
}

impl State {
    fn to_json(&self) -> Json {
        object(vec![
            ("loaded".into(), string(&self.loaded)),
            ("pid".into(), number_from_int(self.pid)),
            ("startedUnix".into(), number_from_int(self.started_unix)),
            ("switches".into(), number_from_int(self.switches)),
        ])
    }
}

use common_json::Json;

fn read_json(path: &str) -> Result<Json, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    parse(&text).map_err(|e| format!("{path}: {e}"))
}

fn state_path(args: &[String]) -> String {
    arg(args, "--state", Some("/var/lib/llm-node/state.json"))
}

fn packs_path(args: &[String]) -> String {
    arg(args, "--packs", Some("/etc/llm-node/packs.json"))
}

/// `/proc/<pid>` existing is the whole of "is it alive" that `std` allows, and it is
/// enough: this program is the only writer of the pid, so a live `/proc/<pid>` is our
/// child, and a missing one is a dead one. (`waitpid`-style reaping is not available for a
/// child we detached into its own group, and a zombie of a direct child is harmless here —
/// the pid is gone from the process table's point of view for exactly as long as nobody
/// reaps it, and `ensure` reaps before it decides anything.)
/// Reap finished children, once per verb. Without this a killed model stays a zombie, a
/// zombie keeps its `/proc/<pid>`, `alive()` reports it as running, and the router goes on
/// sending a box's traffic to a card that holds nothing — the one class of lie this module
/// exists to prevent. `WNOHANG`, so a healthy engine never blocks a status check.
fn reap() {
    unsafe {
        loop {
            let mut status: libc::c_int = 0;
            match libc::waitpid(-1, &mut status, libc::WNOHANG) {
                0 | -1 => break,
                _ => continue,
            }
        }
    }
}

fn alive(pid: u64) -> bool {
    pid > 0 && Path::new(&format!("/proc/{pid}")).exists()
}

/// Is a systemd unit providing the pack right now? `is-active --quiet` answers by exit
/// code, which is the same question the state file answers for a child, so the two sources
/// of "loaded" collapse into one word for the router.
fn unit_active(systemctl: &str, unit: &str) -> bool {
    Command::new(systemctl)
        .args(["is-active", "--quiet", unit])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn unitctl(systemctl: &str, verb: &str, unit: &str) -> Result<(), String> {
    // Not `--no-block`: the point is that when `ensure` returns, the card is in the state
    // the name asked for. A non-blocking start would let the router forward a completion to
    // a port nothing listens on yet, which reads as a dead engine.
    let status = Command::new(systemctl)
        .args([verb, unit])
        .status()
        .map_err(|e| format!("systemctl {verb} {unit}: {e}"))?;
    if !status.success() {
        return Err(format!("systemctl {verb} {unit} failed with {status}"));
    }
    let active = unit_active(systemctl, unit);
    if (verb == "start" && !active) || (verb == "stop" && active) {
        return Err(format!(
            "systemctl {verb} {unit} did not change the unit state"
        ));
    }
    Ok(())
}

fn load_packs(path: &str) -> Result<Vec<Pack>, String> {
    let doc = read_json(path)?;
    let rows = doc
        .get("packs")
        .and_then(|j| j.as_array())
        .ok_or_else(|| format!("{path}: no `packs` array"))?
        .to_vec();
    let mut out = Vec::new();
    for row in rows.iter() {
        let id = row.get("id").and_then(|j| j.as_str()).unwrap_or("").to_string();
        let argv: Vec<String> = row
            .get("argv")
            .and_then(|j| j.as_array())
            .map(|a| a.iter().filter_map(|j| j.as_str().map(String::from)).collect())
            .unwrap_or_default();
        let unit = row.get("unit").and_then(|j| j.as_str()).unwrap_or("").to_string();
        // A row is kept if it can be loaded **somehow**: a command of its own, or a unit that
        // provides it. Dropping a unit-provided row for having no argv was a real bug, caught
        // on the box and not in the tests: it removed the pack this box boots with from
        // `packs`, and so from `ensure` — which would have stranded the card on the other
        // model with no way back except a human with `systemctl`.
        if id.is_empty() || (argv.is_empty() && unit.is_empty()) {
            continue;
        }
        out.push(Pack {
            log: row.get("log").and_then(|j| j.as_str()).unwrap_or("").to_string(),
            load_ms: row.get("loadMs").and_then(|j| j.as_u64()).unwrap_or(0),
            unit: row.get("unit").and_then(|j| j.as_str()).unwrap_or("").to_string(),
            stop_units: row
                .get("stopUnits")
                .and_then(|j| j.as_array())
                .map(|a| a.iter().filter_map(|j| j.as_str().map(String::from)).collect())
                .unwrap_or_default(),
            env: row
                .get("env")
                .and_then(|j| j.as_object())
                .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
                .unwrap_or_default(),
            id,
            argv,
        });
    }
    Ok(out)
}

fn read_state(path: &str) -> State {
    let Ok(doc) = read_json(path) else { return State::default() };
    let get = |k: &str| doc.get(k).and_then(|j| j.as_u64()).unwrap_or(0);
    State {
        loaded: doc.get("loaded").and_then(|j| j.as_str()).unwrap_or("").to_string(),
        pid: get("pid"),
        started_unix: get("startedUnix"),
        switches: get("switches"),
    }
}

/// Temp + rename. `llm-hub` parses this file over ssh on a request path, so a half-written
/// one would be a router that cannot tell which pack the box is running.
fn write_state(path: &str, st: &State) -> Result<(), String> {
    if let Some(dir) = Path::new(path).parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{path}: {e}"))?;
    }
    let tmp = format!("{path}.tmp-{}", std::process::id());
    {
        let mut f = std::fs::File::create(&tmp).map_err(|e| format!("{tmp}: {e}"))?;
        f.write_all(emit(&st.to_json(), 0).as_bytes()).map_err(|e| format!("{tmp}: {e}"))?;
        f.flush().ok();
        f.sync_all().ok();
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("{path}: {e}"))
}

/// The exclusive switch lock. `O_EXCL` create, pid inside, and a steal path for a pid that
/// no longer exists.
#[derive(Debug)]
struct Lock {
    path: String,
}

impl Lock {
    fn take(state_file: &str) -> Result<Lock, String> {
        let path = format!("{state_file}.lock");
        for attempt in 0..2 {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut f) => {
                    let _ = writeln!(f, "{}", std::process::id());
                    let _ = f.sync_all();
                    return Ok(Lock { path });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    // Who holds it, and are they still here?
                    let holder = std::fs::read_to_string(&path).ok().and_then(|t| {
                        t.trim().parse::<u64>().ok()
                    }).unwrap_or(0);
                    if holder == 0 || !alive(holder) || attempt == 1 {
                        if alive(holder) {
                            return Err(format!(
                                "another switch is in flight (pid {holder}); status says how long"
                            ));
                        }
                        std::fs::remove_file(&path).ok();
                        continue;
                    }
                    return Err(format!(
                        "another switch is in flight (pid {holder}); status says how long"
                    ));
                }
                Err(e) => return Err(format!("{path}: {e}")),
            }
        }
        Err(format!("{path}: could not take the lock"))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        std::fs::remove_file(&self.path).ok();
    }
}

fn lock_holder(state_file: &str) -> Option<u64> {
    let text = std::fs::read_to_string(format!("{state_file}.lock")).ok()?;
    let pid = text.trim().parse::<u64>().ok()?;
    if alive(pid) {
        Some(pid)
    } else {
        None
    }
}

fn kill_group(kill: &str, pid: u64, sig: &str) {
    // `-- -PGID` so the whole group goes: `strata-server` is a Python parent that spawns
    // the C++ engine, and killing only the parent leaves the engine holding the GPU, which
    // is the one failure that makes the *next* load fail in a way that reads as a bad
    // model file. `kill` is named absolutely by the module (the unit's PATH is minimal),
    // for the reason `llm-hub` names `curl` absolutely: a tool that fails to start must
    // not be reported as a box that is down.
    let _ = Command::new(kill).args([sig, "--", &format!("-{pid}")]).status();
}

fn stop_child(kill: &str, st: &State, settle_ms: u64) -> bool {
    if !alive(st.pid) {
        return false;
    }
    kill_group(kill, st.pid, "-TERM");
    // The engine tears its CUDA context down on its own clock; SIGKILL after a grace, and
    // then a short settle before the next load, because a card that is still releasing the
    // previous model's memory answers the next load with an out-of-memory that looks like a
    // broken pack.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(45);
    while alive(st.pid) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    if alive(st.pid) {
        kill_group(kill, st.pid, "-KILL");
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    std::thread::sleep(std::time::Duration::from_millis(settle_ms));
    true
}

/// Start a pack's engine, detached into its own process group, with its output appended to
/// the pack's own log. The parent does not wait: supervision is `status`, and a controller
/// that stayed alive to babysit would add a second thing that can die.
/// Both halves of the child's output, from the same path. `Stdio` is not cloneable, so the
/// two descriptors are opened separately rather than derived from each other; a log that
/// only carries stdout is the one that leaves out the line explaining the failure.
fn log_stdio(path: &str) -> Result<(Stdio, Stdio), String> {
    if path.is_empty() {
        return Ok((Stdio::null(), Stdio::null()));
    }
    if let Some(dir) = Path::new(path).parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{path}: {e}"))?;
    }
    let open = || -> Result<std::fs::File, String> {
        std::fs::OpenOptions::new().create(true).append(true).open(path).map_err(|e| format!("{path}: {e}"))
    };
    Ok((Stdio::from(open()?), Stdio::from(open()?)))
}

fn start_pack(p: &Pack) -> Result<u64, String> {
    let (out, err) = log_stdio(&p.log)?;
    let mut cmd = Command::new(&p.argv[0]);
    cmd.args(&p.argv[1..]);
    // Prepend, never replace: the pack's own directory first (so an engine can find the
    // sibling binaries and `.so` files it expects beside it), and whatever PATH the unit
    // had still behind it. Replacing it is how `sh -c "sleep 600"` starts and dies with
    // "sleep: not found", which is what this line was wrong about.
    if let Some(dir) = Path::new(&p.argv[0]).parent() {
        let before = std::env::var("PATH").unwrap_or_default();
        cmd.env("PATH", format!("{}:{}", dir.display(), before));
    }
    // The pack's own environment, for the serve layer's own switches (request logging).
    for (k, v) in &p.env {
        cmd.env(k, v);
    }
    // Own group, so `kill -- -PID` is exactly "this model and everything it started".
    cmd.process_group(0);
    let child = cmd
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .spawn()
        .map_err(|e| format!("{}: {e}", p.argv[0]))?;
    Ok(child.id() as u64)
}

fn usage() -> i32 {
    println!(
        "llm-node {VERSION} — one inference engine at a time on this box.

  status                 what is loaded now (JSON on stdout)
  packs                  what this box can load (JSON on stdout)
  ensure PACK            load PACK, or report that it is already loaded
  stop                   stop the engine and keep the record of what ran

  --packs PATH           pack file (default /etc/llm-node/packs.json; rendered by the module)
  --state PATH           state file (default /var/lib/llm-node/state.json)
  --kill PATH            absolute path to `kill` (default /run/current-system/sw/bin/kill)
  --settle-ms N          pause after a stop before starting the next pack (default 5000)
  --help                 this text"
    );
    0
}

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    let verb = argv.get(1).map(|s| s.as_str()).unwrap_or("");
    if verb.is_empty() || verb == "--help" || verb == "-h" {
        std::process::exit(usage());
    }
    let packs = packs_path(&argv);
    let state_file = state_path(&argv);
    // Absolute, and the module passes the real path: the unit's PATH is minimal and a
    // `kill` that fails to start would leave the previous model holding the GPU while the
    // next load is attempted — which reads as a broken pack file.
    let kill = arg(&argv, "--kill", Some("/run/current-system/sw/bin/kill"));
    let settle: u64 = arg(&argv, "--settle-ms", Some("5000")).parse().unwrap_or(5000);
    let systemctl = arg(&argv, "--systemctl", Some("/run/current-system/sw/bin/systemctl"));

    let code = match verb {
        "status" => cmd_status(&packs, &state_file, &systemctl),
        "packs" => cmd_packs(&packs),
        "ensure" => match argv.get(2) {
            Some(p) => cmd_ensure(&packs, &state_file, &kill, &systemctl, settle, p),
            None => {
                eprintln!("llm-node: ensure needs a pack id (`packs` lists them)");
                2
            }
        },
        "stop" => cmd_stop(&state_file, &kill, &systemctl, &packs),
        other => {
            eprintln!("llm-node: unknown verb {other:?} (`--help`)");
            2
        }
    };
    std::process::exit(code);
}

/// Is the pack named by `state` actually up? Two sources, one word: a pack provided by a
/// unit is up when systemd says so, and a pack the node started is up when its process
/// group exists. The router cannot tell them apart and must not have to.
fn running(systemctl: &str, declared: &[Pack], st: &State) -> bool {
    match declared.iter().find(|p| p.id == st.loaded) {
        Some(p) if !p.unit.is_empty() => unit_active(systemctl, &p.unit),
        _ => alive(st.pid),
    }
}

/// A state object, and the `state` field that is the whole reason the router asks:
/// `loaded` / `dead` / `idle`. Three values because "nothing has ever been loaded here"
/// and "the engine died" are different facts, and the second one is an incident.
fn cmd_status(packs: &str, state_file: &str, systemctl: &str) -> i32 {
    reap();
    let st = read_state(state_file);
    let declared = load_packs(packs).unwrap_or_default();
    let known = declared.iter().any(|p| p.id == st.loaded);
    let up = known && running(systemctl, &declared, &st);
    let now = epoch();
    let out = object(vec![
        ("program".into(), string("llm-node")),
        ("version".into(), string(VERSION)),
        ("nowUnix".into(), number_from_int(now)),
        ("loaded".into(), string(&st.loaded)),
        ("state".into(), string(if !known { "idle" } else if up { "loaded" } else { "dead" })),
        ("pid".into(), number_from_int(if up { st.pid } else { 0 })),
        ("sinceUnix".into(), number_from_int(st.started_unix)),
        (
            "upSeconds".into(),
            number_from_int(if up && st.started_unix > 0 && now >= st.started_unix {
                now - st.started_unix
            } else {
                0
            }),
        ),
        ("switches".into(), number_from_int(st.switches)),
        (
            "switching".into(),
            match lock_holder(state_file) {
                Some(pid) => object(vec![("pid".into(), number_from_int(pid))]),
                None => null(),
            },
        ),
        (
            "packs".into(),
            array(declared.iter().map(|p| {
                object(vec![
                    ("id".into(), string(&p.id)),
                    ("loadMs".into(), number_from_int(p.load_ms)),
                ])
            })),
        ),
    ]);
    println!("{}", emit(&out, 0));
    0
}

fn cmd_packs(packs: &str) -> i32 {
    match load_packs(packs) {
        Ok(list) => {
            let out = object(vec![("packs".into(), array(list.iter().map(|p| {
                object(vec![
                    ("id".into(), string(&p.id)),
                    ("log".into(), string(&p.log)),
                    ("loadMs".into(), number_from_int(p.load_ms)),
                ])
            })))]);
            println!("{}", emit(&out, 0));
            0
        }
        Err(e) => {
            eprintln!("llm-node: {e}");
            1
        }
    }
}

fn cmd_ensure(packs: &str, state_file: &str, kill: &str, systemctl: &str, settle: u64, want: &str) -> i32 {
    let declared = match load_packs(packs) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("llm-node: {e}");
            return 1;
        }
    };
    let Some(pack) = declared.iter().find(|p| p.id == want) else {
        // Name what *is* here: a refusal that lists the options turns a typo in a client
        // into one round trip instead of a bug report.
        let mut ids: Vec<&str> = declared.iter().map(|p| p.id.as_str()).collect();
        ids.sort();
        eprintln!("llm-node: this box cannot load {want:?} — it offers {}", ids.join(", "));
        return 2;
    };
    // Reap before asking "is it running", or a zombie answers that question wrongly in the
    // direction that sends work to a dead model.
    reap();
    let st = read_state(state_file);
    if st.loaded == want && running(systemctl, &declared, &st) {
        println!(
            "{}",
            emit(
                &object(vec![
                    ("action".into(), string("noop")),
                    ("loaded".into(), string(want)),
                    ("pid".into(), number_from_int(st.pid)),
                    ("sinceUnix".into(), number_from_int(st.started_unix)),
                ]),
                0
            )
        );
        return 0;
    }
    let _lock = match Lock::take(state_file) {        Ok(l) => l,
        Err(e) => {
            eprintln!("llm-node: {e}");
            return 3;
        }
    };
    // Re-read under the lock: the state may have moved while this call was waiting for it.
    let st = read_state(state_file);
    if st.loaded == want && running(systemctl, &declared, &st) {
        println!("{}", emit(&object(vec![("action".into(), string("noop")), ("loaded".into(), string(want))]), 0));
        return 0;
    }
    let from = if st.loaded.is_empty() {
        "nothing".to_string()
    } else if running(systemctl, &declared, &st) {
        st.loaded.clone()
    } else {
        format!("{} (dead)", st.loaded)
    };
    let t0 = std::time::Instant::now();
    // Free the card before claiming it, from both directions: this process's own child, and
    // any unit another pack is provided by. Neither is optional — a GPU with two half-loaded
    // models answers the second load with an out-of-memory that reads as a bad pack file.
    stop_child(kill, &st, 0);
    reap();
    for other in declared.iter().filter(|p| p.id != want) {
        if !other.unit.is_empty() && unit_active(systemctl, &other.unit) {
            if let Err(e) = unitctl(systemctl, "stop", &other.unit) {
                eprintln!("llm-node: {e}");
                return 1;
            }
        }
    }
    for u in pack.stop_units.iter() {
        if unit_active(systemctl, u) {
            if let Err(e) = unitctl(systemctl, "stop", u) {
                eprintln!("llm-node: {e}");
                return 1;
            }
        }
    }
    if settle > 0 {
        std::thread::sleep(std::time::Duration::from_millis(settle));
    }
    // A pack provided by a unit is *handed back*, not started: the unit keeps its own user,
    // state dir, restart policy and conditions, and this process records only that it moved
    // the card.
    let pid = if !pack.unit.is_empty() {
        if let Err(e) = unitctl(systemctl, "start", &pack.unit) {
            write_state(state_file, &State { loaded: String::new(), pid: 0, ..Default::default() }).ok();
            eprintln!("llm-node: cannot start {want}: {e}");
            return 1;
        }
        0
    } else {
        match start_pack(pack) {
            Ok(p) => p,
            Err(e) => {
                // The box now runs nothing. Say so in the state rather than leaving the old
                // pack recorded as loaded, which is the lie that makes a router send traffic
                // to a card that holds nothing.
                write_state(state_file, &State { loaded: String::new(), pid: 0, ..Default::default() }).ok();
                eprintln!("llm-node: cannot start {want}: {e}");
                return 1;
            }
        }
    };
    let now = epoch();
    let next = State {
        loaded: want.to_string(),
        pid,
        started_unix: now,
        switches: st.switches + 1,
    };
    if let Err(e) = write_state(state_file, &next) {
        eprintln!("llm-node: started {want} (pid {pid}) but cannot record it: {e}");
        return 1;
    }
    println!(
        "{}",
        emit(
            &object(vec![
                ("action".into(), string("loaded")),
                ("from".into(), string(&from)),
                ("loaded".into(), string(want)),
                ("pid".into(), number_from_int(pid)),
                ("switchMs".into(), number_from_int((t0.elapsed().as_millis()) as u64)),
                ("declaredLoadMs".into(), number_from_int(pack.load_ms)),
                ("log".into(), string(&pack.log)),
            ]),
            0
        )
    );
    0
}

fn cmd_stop(state_file: &str, kill: &str, systemctl: &str, packs: &str) -> i32 {
    let _lock = match Lock::take(state_file) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("llm-node: {e}");
            return 3;
        }
    };
    let st = read_state(state_file);
    let declared = load_packs(packs).unwrap_or_default();
    let stopped = stop_child(kill, &st, 0);
    // A pack handed back to a unit is stopped by asking the unit, not by killing a pid we
    // never owned: `stop` that left `strata.service` running would report a card as free
    // while it was fully occupied.
    let unit_stopped = match declared.iter().find(|p| p.id == st.loaded) {
        Some(p) if !p.unit.is_empty() && unit_active(systemctl, &p.unit) => {
            if let Err(e) = unitctl(systemctl, "stop", &p.unit) {
                eprintln!("llm-node: {e}");
                return 1;
            }
            true
        }
        _ => false,
    };
    write_state(state_file, &State { loaded: String::new(), pid: 0, ..Default::default() }).ok();
    println!(
        "{}",
        emit(
            &object(vec![
                (
                    "action".into(),
                    string(if stopped || unit_stopped { "stopped" } else { "noop" })
                ),
                ("was".into(), string(&st.loaded)),
            ]),
            0
        )
    );
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// The real `kill`, and the reason these arms skip rather than pretend inside a nix
    /// sandbox: `stop_child` signals a process *group*, which needs util-linux `kill`, and a
    /// sandbox has neither that binary nor a `/bin/sh` whose `sleep` survives 600 s. A
    /// skipped arm says so, so a green run on the builder is never read as "group killing
    /// was exercised here".
    const KILL: &str = "/run/current-system/sw/bin/kill";

    fn have_kill() -> bool {
        Path::new(KILL).exists()
    }

    fn dir(name: &str) -> String {
        let d = std::env::temp_dir().join(format!("llmnode-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&d).ok();
        d.to_string_lossy().to_string()
    }

    /// A pack file with one pack the node starts as a child and one provided by a unit, with
    /// `systemctl` pointed at a stub that answers from a marker file — because what is under
    /// test is "does the node believe systemd and yield to it", not systemd itself.
    fn fixture(which: &str) -> (String, String, String, String) {
        // Unique per arm: these run on threads of one process, and a shared temp dir means
        // two arms racing on one state file — which fails the *test*, not the code.
        let d = dir(which);
        let packs = format!("{d}/packs.json");
        let state = format!("{d}/state.json");
        let systemctl = format!("{d}/systemctl");
        std::fs::write(
            &packs,
            format!(
                "{{\"packs\":[{{\"id\":\"qwen\",\"argv\":[\"/bin/sh\",\"-c\",\"sleep 600\"],\"log\":\"{d}/q.log\",\"loadMs\":55000}},{{\"id\":\"ink\",\"argv\":[\"/bin/sh\",\"-c\",\"sleep 600\"],\"log\":\"{d}/i.log\",\"loadMs\":2000,\"unit\":\"strata.service\"}}]}}"
            ),
        )
        .expect("writable");
        std::fs::write(
            &systemctl,
            format!(
                "#!/bin/sh\ncase \"$1\" in\n  is-active) test -e {d}/unit-active ;;\n  start) touch {d}/unit-active ;;\n  stop) rm -f {d}/unit-active ;;\nesac\n"
            ),
        )
        .expect("writable");
        std::fs::set_permissions(&systemctl, std::fs::Permissions::from_mode(0o755)).ok();
        (packs, state, systemctl, d)
    }

    #[test]
    fn an_unknown_pack_is_refused_naming_the_ones_that_exist() {
        if !have_kill() {
            eprintln!("skipping: no {KILL} in this sandbox");
            return;
        }
        let (packs, state, systemctl, _d) = fixture("fx-1");
        assert_eq!(cmd_ensure(&packs, &state, KILL, &systemctl, 0, "nope"), 2);
    }

    #[test]
    fn ensuring_the_loaded_pack_twice_starts_nothing_second_time() {
        // Idempotence by state, not by argument: this is what stops a burst of requests for
        // the same pack from reloading a card. The measured cost of getting it wrong on
        // services2 is 55 s and a dropped model.
        if !have_kill() {
            eprintln!("skipping: no {KILL} in this sandbox");
            return;
        }
        let (packs, state, systemctl, _d) = fixture("fx-2");
        assert_eq!(cmd_ensure(&packs, &state, KILL, &systemctl, 0, "qwen"), 0);
        let first = read_state(&state);
        assert!(alive(first.pid), "the child must be running");
        assert_eq!(cmd_ensure(&packs, &state, KILL, &systemctl, 0, "qwen"), 0);
        let again = read_state(&state);
        assert_eq!(again.pid, first.pid, "same process, not a second one");
        assert_eq!(again.switches, 1, "a noop must not count as a switch");
    }

    #[test]
    fn switching_to_a_pack_provided_by_a_unit_yields_the_card_to_that_unit() {
        // The node never *owns* the other pack's supervision: it frees the card, hands it
        // back, and records the move. Both directions are asserted, because the direction
        // that is easy to forget is stopping the unit again.
        if !have_kill() {
            eprintln!("skipping: no {KILL} in this sandbox");
            return;
        }
        let (packs, state, systemctl, d) = fixture("fx-d");
        assert_eq!(cmd_ensure(&packs, &state, KILL, &systemctl, 0, "qwen"), 0);
        let child = read_state(&state).pid;
        assert_eq!(cmd_ensure(&packs, &state, KILL, &systemctl, 0, "ink"), 0);
        let st = read_state(&state);
        assert_eq!(st.loaded, "ink");
        assert_eq!(st.pid, 0, "no child for a unit-provided pack");
        assert!(!alive(child), "the previous model's process group must be gone");
        assert!(Path::new(&format!("{d}/unit-active")).exists(), "the unit was started");
        assert!(running(&systemctl, &load_packs(&packs).unwrap(), &st));
        assert_eq!(cmd_ensure(&packs, &state, KILL, &systemctl, 0, "qwen"), 0);
        assert!(!Path::new(&format!("{d}/unit-active")).exists(), "the unit was stopped");
        assert!(alive(read_state(&state).pid));
    }

    #[test]
    fn a_failed_unit_start_is_not_recorded_as_loaded() {
        if !have_kill() {
            eprintln!("skipping: no {KILL} in this sandbox");
            return;
        }
        let (packs, state, systemctl, _d) = fixture("fx-fail-start");
        std::fs::write(&systemctl, "#!/bin/sh\nexit 1\n").expect("writable");
        std::fs::set_permissions(&systemctl, std::fs::Permissions::from_mode(0o755)).ok();
        assert_eq!(cmd_ensure(&packs, &state, KILL, &systemctl, 0, "ink"), 1);
        assert_eq!(read_state(&state).loaded, "", "a failed start must stay idle");
    }

    #[test]
    fn a_failed_unit_stop_keeps_the_last_known_state() {
        if !have_kill() {
            eprintln!("skipping: no {KILL} in this sandbox");
            return;
        }
        let (packs, state, systemctl, d) = fixture("fx-fail-stop");
        write_state(
            &state,
            &State { loaded: "ink".into(), pid: 0, started_unix: epoch(), switches: 1 },
        )
        .expect("writable");
        std::fs::write(format!("{d}/unit-active"), "").expect("writable");
        std::fs::write(
            &systemctl,
            format!("#!/bin/sh\ncase \"$1\" in\n  is-active) test -e {d}/unit-active ;;\n  stop) exit 1 ;;\nesac\n"),
        )
        .expect("writable");
        std::fs::set_permissions(&systemctl, std::fs::Permissions::from_mode(0o755)).ok();
        assert_eq!(cmd_stop(&state, KILL, &systemctl, &packs), 1);
        assert_eq!(read_state(&state).loaded, "ink", "a failed stop must not clear the state");
    }

    #[test]
    fn a_box_that_lost_its_engine_reads_as_dead_and_not_idle() {
        // "Nothing has ever been loaded here" and "this box had something and lost it" are
        // different facts, and only the second is an incident.
        let (packs, state, systemctl, _d) = fixture("fx-3");
        write_state(
            &state,
            &State { loaded: "qwen".into(), pid: 999_999_999, started_unix: epoch() - 60, switches: 3 },
        )
        .expect("writable");
        let st = read_state(&state);
        assert!(!running(&systemctl, &load_packs(&packs).unwrap(), &st));
        // The record survives a dead process, so the router can still name which pack this
        // box last ran rather than reporting it as blank.
        assert_eq!(st.loaded, "qwen");
        assert_eq!(st.switches, 3);
    }

    #[test]
    fn a_pack_with_no_command_but_a_unit_survives_the_loader() {
        // The bug this pins: the loader treated "no argv" as "cannot load", which silently
        // deleted the box's boot pack from `packs` and from `ensure`.
        let d = dir("loader");
        let p = format!("{d}/packs.json");
        std::fs::write(
            &p,
            r#"{"packs":[{"id":"unitpack","argv":[],"unit":"strata.service"},{"id":"ghost","argv":[]},{"id":"named","argv":[],"unit":"x.service"}]}"#,
        )
        .expect("writable");
        let list = load_packs(&p).expect("loads");
        let ids: Vec<&str> = list.iter().map(|x| x.id.as_str()).collect();
        // `unitpack` stays (a unit is a way to load), `ghost` goes (neither command nor unit
        // could ever be loaded, and a row like that is a menu entry that always fails), and
        assert_eq!(ids, vec!["unitpack", "named"], "{list:?}");
        // `ghost` is the only row that goes: neither a command nor a unit means nothing can
        // load it, and such a row on the menu is an entry that always fails.
        assert_eq!(list[0].unit, "strata.service");
        assert!(list[0].argv.is_empty(), "a unit pack legitimately has no command");
    }

    #[test]
    fn both_packs_the_box_declares_are_offered_by_packs_and_ensure() {
        // The same rule, end to end against the fixture the other arms use: the boot pack is
        // present even though it is provided by a unit.
        let (packs, _state, _systemctl, _d) = fixture("fx-units");
        let ids: Vec<String> = load_packs(&packs).expect("loads").iter().map(|p| p.id.clone()).collect();
        assert_eq!(ids, vec!["qwen", "ink"], "both rows survive the loader");
    }

    #[test]
    fn a_lock_held_by_a_live_pid_is_refused_and_a_stale_one_is_taken() {
        // Two switches at once on one GPU is a card with two half-loaded models; a lock whose
        // holder died mid-kill must never wedge the box.
        let d = dir("lock");
        let state = format!("{d}/state.json");
        let held = Lock::take(&state).expect("first lock");
        std::fs::write(format!("{state}.lock"), format!("{}\n", std::process::id())).expect("writable");
        let err = Lock::take(&state).expect_err("must refuse while the holder lives");
        assert!(err.contains("in flight"), "{err}");
        drop(held);
        std::fs::write(format!("{state}.lock"), "999999999\n").expect("writable");
        let _stale = Lock::take(&state).expect("a stale lock is stolen");
    }
}
