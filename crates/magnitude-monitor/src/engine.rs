//! Asking the engine, from the box that runs it.
//!
//! ## Why this crate has to discover a port instead of dialling 10100
//!
//! The app's *inference* port (`10.3.1.21:10100`, the one the front door's
//! `magnitude.int` row proxies) does not serve the app API: `GET /api/v1/hardware`
//! there answers `200` with the SPA's `index.html`, because that listener's router
//! falls through to the web bundle for any path it does not own (measured 2026-12-09,
//! with `Accept: application/json` too — the HTML is the fallback, not a redirect).
//! The real app API is the **supervisor's** own listener, which `magnitude serve`
//! starts with `--bind 127.0.0.1:0` — a *random* port each start — and it requires the
//! `MAGNITUDE_ICN_AUTH_TOKEN` the parent hands the child.
//!
//! So both halves are read out of `/proc` rather than guessed or configured: the pid is
//! the process whose `cmdline` is `…/bin/magnitude-inference serve --bind 127.0.0.1:0`,
//! the token is in its `environ`, and the port is the loopback socket that pid owns
//! (`ss -ltnp`, a child path the unit names absolutely, like `llm-hub` names `curl`).
//! Nothing here is a fact the flake could write down: the port changes every start and
//! the token is generated per session, so hardcoding either would be the drift this
//! fleet keeps being told not to introduce (AGENTS.md rule 31 — ask the socket).
//!
//! ## The token never goes in `argv`
//!
//! `/proc/<pid>/cmdline` is world-readable, so `curl -H "Authorization: Bearer <token>"`
//! would publish the app's internal key to every user on the box — the same exposure
//! class rule 13 is about. The credential therefore rides the child's **stdin** as a
//! `curl -K -` config (`header = "Authorization: Bearer …"`): never in `argv`, never on
//! disk, never in the log. The two lines this crate prints name the URL and the HTTP
//! status, never the header.
//!
//! ## Which of the two answers is being served
//!
//! Every block carries `asked_unix` and `http_status`, and `snapshot.rs` keeps the last
//! good block when a read fails — so the page can say "asked 40 s ago" against a live
//! read or "last reported 12 min ago" against a carried one, and never present the
//! second as the first.

use std::io::Write;
use std::process::{Command, Stdio};

/// The supervisor's loopback port and the token that authorises the app API.
pub struct Endpoint {
    pub port: u16,
    pub token: String,
}

/// The two things the app API answers with, parsed from the two `curl`s.
#[derive(Debug, Clone)]
pub struct Reading {
    pub http_status: u16,
    pub body: String,
}

fn read_cmdline(proc_root: &str, pid: &str) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("{proc_root}/{pid}/cmdline")).ok()?;
    let args: Vec<String> = raw
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    Some(args)
}

fn read_environ(proc_root: &str, pid: &str, key: &str) -> Option<String> {
    let raw = std::fs::read(format!("{proc_root}/{pid}/environ")).ok()?;
    for entry in raw.split(|b| *b == 0) {
        let s = String::from_utf8_lossy(entry).into_owned();
        if let Some(v) = s.strip_prefix(&format!("{key}=")) {
            return Some(v.to_string());
        }
    }
    None
}

/// The pid whose `cmdline` is the *supervisor* (`magnitude-inference serve --bind`),
/// which is not the same process as the `inference-worker` that computes.
fn find_supervisor(proc_root: &str) -> Option<String> {
    let entries = std::fs::read_dir(proc_root).ok()?;
    let mut found: Vec<String> = Vec::new();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.parse::<u32>().is_err() {
            continue;
        }
        let args = read_cmdline(proc_root, &name)?;
        let exe = args.first().map(|a| a.rsplit('/').next().unwrap_or(a)).unwrap_or("");
        if exe == "magnitude-inference"
            && args.iter().any(|a| a == "serve")
            && args.iter().any(|a| a.starts_with("--bind"))
        {
            found.push(name);
        }
    }
    // Two supervisors would mean two instances; the newest one (the highest pid) is the
    // one a `models load` reaches, and saying so is better than picking at random.
    found.sort_by(|a, b| a.parse::<u32>().unwrap_or(0).cmp(&b.parse::<u32>().unwrap_or(0)));
    found.pop()
}

/// The loopback port that pid is listening on, from `ss -ltnp`.
fn listening_port(ss: &str, pid: &str) -> Option<u16> {
    let out = Command::new(ss).args(["-ltnp"]).output().ok()?;
    let needle = format!("pid={pid}");
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if line.contains(&needle) {
            // `LISTEN 0 128 127.0.0.1:43941 0.0.0.0:* users:(("magnitude-infer",pid=441992,fd=39))`
            // Columns: State Recv-Q Send-Q Local:Port Peer:Port Process — the local address
            // is field 3, not 2. Reading Send-Q (`128`) as a port yields a listener that
            // refuses every connection and a page that reports "nothing to report", which
            // is at least an honest failure — but a wrong port is the bug this comment stops.
            let local = line.split_whitespace().nth(3)?;
            let port = local.rsplit(':').next()?.parse::<u16>().ok()?;
            if port > 0 {
                return Some(port);
            }
        }
    }
    None
}

pub fn discover(ss: &str, proc_root: &str) -> Result<Endpoint, String> {
    let pid = find_supervisor(proc_root)
        .ok_or_else(|| "no `magnitude-inference serve --bind` process is running".to_string())?;
    let token = read_environ(proc_root, &pid, "MAGNITUDE_ICN_AUTH_TOKEN")
        .ok_or_else(|| format!("pid {pid} has no MAGNITUDE_ICN_AUTH_TOKEN in its environ"))?;
    let port = listening_port(ss, &pid)
        .ok_or_else(|| format!("pid {pid} has no loopback listener in `ss -ltnp`"))?;
    Ok(Endpoint { port, token })
}

/// One GET against the app API, with the credential on the child's stdin.
///
/// `curl -K -` reads its options from stdin, which is what keeps the token out of
/// `argv`. `-w '\n%{http_code}'` appends the status on the last line, so a `200` with an
/// empty body is distinguishable from a `403` with the SPA's HTML — and the status is
/// what the page shows next to each block.
pub fn get(curl: &str, ep: &Endpoint, path: &str, timeout_s: u64) -> Result<Reading, String> {
    let mut child = Command::new(curl)
        .args([
            "-sS",
            "-m",
            &timeout_s.to_string(),
            "-K",
            "-",
            "-H",
            "Accept: application/json",
            "-w",
            "\n%{http_code}",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start {curl}: {e}"))?;

    let config = format!(
        "url = \"http://127.0.0.1:{}{}\"\nheader = \"Authorization: Bearer {}\"\n",
        ep.port, path, ep.token
    );
    child
        .stdin
        .take()
        .expect("stdin was piped")
        .write_all(config.as_bytes())
        .map_err(|e| format!("writing curl's config: {e}"))?;

    let out = child.wait_with_output().map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("curl {path}: {}", if err.is_empty() { "exit status" } else { &err }));
    }
    let body = String::from_utf8_lossy(&out.stdout).into_owned();
    let (json, status) = match body.rsplit_once('\n') {
        Some((j, code)) => (j.to_string(), code.trim().parse::<u16>().unwrap_or(0)),
        None => (body, 0),
    };
    Ok(Reading { http_status: status, body: json })
}

/// `instances` → the expert bank, and `hardware` → memory and its diagnostics.
///
/// Field names are the engine's own (`streaming.host.slots`, `streaming.diskBytes`,
/// `physical_devices[].executors[].availability.stable_capacity_bytes`,
/// `backend_diagnostics[].message`) so a future reader can grep them out of a raw
/// response; `crates/llm-hub` follows the same rule about naming what was asked.
pub struct Engine {
    pub instances: common_json::Json,
    pub hardware: common_json::Json,
    pub instances_status: u16,
    pub hardware_status: u16,
    pub asked_unix: u64,
}

// ## Why the walker is hand-written rather than `at(&["instances", "0", …])`
//
// `common_json::Json::get` answers for objects only — `match self { Obj => …, _ => None }`
// — so `at(&["instances", "0", …])` returns `None` on the array and every number
// silently becomes `0.0`. The path below walks `as_array()?.first()` explicitly. That
// failure mode is the reason this comment exists: a zeroed dashboard looks healthy.
impl Engine {
    fn instance0(&self) -> Option<&common_json::Json> {
        self.instances.get("instances")?.as_array()?.first()
    }

    fn allocation(&self) -> Option<&common_json::Json> {
        self.instance0()?.get("lifecycle")?.get("allocation")
    }

    fn streaming(&self) -> Option<&common_json::Json> {
        self.allocation()?.get("streaming")
    }

    pub fn expert(&self, key: &str) -> f64 {
        self.streaming().and_then(|s| s.get(key)).and_then(|v| v.as_f64()).unwrap_or(0.0)
    }

    pub fn host(&self, key: &str) -> f64 {
        self.streaming()
            .and_then(|s| s.get("host"))
            .and_then(|h| h.get(key))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
    }

    /// The device tier's bytes (`streaming.tiers[0].bytes` — the VRAM slot total).
    pub fn device_tier_bytes(&self) -> u64 {
        self.streaming()
            .and_then(|s| s.get("tiers"))
            .and_then(|t| t.as_array())
            .and_then(|a| a.first())
            .and_then(|t| t.get("bytes"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
    }

    /// The bank's `lastResize` as `Grew 84→104` / `Shrunk 104→90` / `?`.
    pub fn last_resize(&self) -> String {
        let Some(lr) = self.streaming().and_then(|s| s.get("lastResize")) else {
            return "?".to_string();
        };
        let tag = lr.get("_tag").and_then(|t| t.as_str()).unwrap_or("?");
        let from = lr.get("from").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let by = lr.get("by").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if tag == "?" || (from == 0.0 && by == 0.0) {
            return tag.to_string();
        }
        format!("{tag} {from:.0}→{:.0}", from + by)
    }

    pub fn context_tokens(&self) -> u64 {
        self.allocation()
            .and_then(|a| a.get("contextWindowTokens"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
    }

    pub fn model_id(&self) -> String {
        self.instance0()
            .and_then(|i| i.get("modelId"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    }

    /// The GPU's capacity, from `physical_devices[].executors[].availability.stable_capacity_bytes`.
    ///
    /// There is **no `used_bytes` on this endpoint** (measured: `availability` is `{type,
    /// stable_capacity_bytes}` for both the host and the GPU), so this card shows capacity
    /// only and the *held* number comes from the log's `vram_held` per request. A "0.0 GB
    /// used" card read from a field that does not exist is the failure this function's
    /// first version shipped.
    pub fn gpu_capacity_bytes(&self) -> u64 {
        self.hardware
            .get("physical_devices")
            .and_then(|d| d.as_array())
            .and_then(|a| {
                a.iter()
                    .find(|d| d.get("kind").and_then(|k| k.as_str()) == Some("gpu"))
            })
            .and_then(|d| d.get("executors"))
            .and_then(|e| e.as_array())
            .and_then(|a| a.first())
            .and_then(|e| e.get("availability"))
            .and_then(|a| a.get("stable_capacity_bytes"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
    }

    pub fn host_capacity_bytes(&self) -> u64 {
        // Same array-index trap as `instance0`: `physical_devices` is a list, so `at()`
        // cannot reach into it.
        self.hardware
            .get("physical_devices")
            .and_then(|d| d.as_array())
            .and_then(|a| a.first())
            .and_then(|d| d.get("executors"))
            .and_then(|e| e.as_array())
            .and_then(|a| a.first())
            .and_then(|e| e.get("availability"))
            .and_then(|a| a.get("stable_capacity_bytes"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
    }

    pub fn cpu(&self) -> String {
        let model = self.hardware.get("cpu_model").and_then(|v| v.as_str()).unwrap_or("?");
        let cores = self.hardware.get("chip_cores").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let logical = self.hardware.get("logical_cpus").and_then(|v| v.as_f64()).unwrap_or(0.0);
        format!("{model} · {cores:.0} cores · {logical:.0} logical")
    }

    pub fn diagnostics(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(list) = self.hardware.get("backend_diagnostics").and_then(|d| d.as_array()) {
            for m in list {
                if let Some(msg) = m.get("message").and_then(|v| v.as_str()) {
                    out.push(msg.to_string());
                }
            }
        }
        out
    }
}

/// Ask both endpoints. A failure of one is returned as an `Err` for the *caller* to
/// carry, never as a zeroed block: `snapshot.rs` decides what "last known" means.
pub fn ask(curl: &str, ss: &str, proc_root: &str, timeout_s: u64, now: u64) -> Result<Engine, String> {
    let ep = discover(ss, proc_root)?;
    let instances = get(curl, &ep, "/api/v1/instances", timeout_s)?;
    let hardware = get(curl, &ep, "/api/v1/hardware", timeout_s)?;
    let parse = |r: &Reading, what: &str| -> Result<common_json::Json, String> {
        if r.http_status != 200 {
            return Err(format!("{what} answered {}/{}", r.http_status, what));
        }
        common_json::parse(&r.body).map_err(|e| format!("{what}: {e}"))
    };
    Ok(Engine {
        instances: parse(&instances, "instances")?,
        hardware: parse(&hardware, "hardware")?,
        instances_status: instances.http_status,
        hardware_status: hardware.http_status,
        asked_unix: now,
    })
}
