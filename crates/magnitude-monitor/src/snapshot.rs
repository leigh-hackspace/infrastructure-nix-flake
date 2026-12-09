//! The snapshot: what was asked, when, and what is being carried.
//!
//! The file on disk is the whole story of one probe pass, and `--serve` renders it
//! without asking anyone — the same split `crates/llm-hub` uses, for the same reason: a
//! page that re-asks on every request can only show what the engine says *right now*, so
//! a restart, a slow load or a dead supervisor becomes a blank page rather than a dated
//! answer.
//!
//! Each block carries its own `asked_unix` and its HTTP status. When a read fails, the
//! previous block is copied forward **with its original stamp** and the page labels it
//! `last reported`; the two are never merged into one number (AGENTS.md rule 31 — keep
//! the last known value while the socket is down, and say which of the two you are
//! serving). `generated_unix` is when the pass ran, which is not the same fact.

use crate::engine::Engine;
use crate::requests::Request;

#[derive(Debug, Clone)]
pub struct Bank {
    pub host_slots: u64,
    pub host_ceiling: u64,
    pub host_bytes: u64,
    pub device_slots: u64,
    pub device_ceiling: u64,
    pub device_bytes: u64,
    pub disk_bytes: u64,
    pub last_resize: String,
    pub context_tokens: u64,
    pub model_id: String,
    pub http_status: u16,
    pub asked_unix: u64,
}

#[derive(Debug, Clone)]
pub struct Memory {
    pub cpu: String,
    /// The GPU's `stable_capacity_bytes` — **capacity only**. That endpoint carries no
    /// `used_bytes` (`engine.rs` explains), so "held" is the log's per-request `vram_held`.
    pub gpu_capacity_bytes: u64,
    /// The host executor's `stable_capacity_bytes`, which **is the unit's `memory.max`** —
    /// the number `magnitude hardware` prints a diagnostic about when it sits below
    /// `MemTotal` (`machines/services2/magnitude.nix`).
    pub host_capacity_bytes: u64,
    pub diagnostics: Vec<String>,
    pub http_status: u16,
    pub asked_unix: u64,
}

/// `/proc/meminfo`, the three numbers that decide whether the RAM tier can grow.
#[derive(Debug, Clone, Default)]
pub struct Meminfo {
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub free_bytes: u64,
    pub cached_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub generated_unix: u64,
    pub bank: Bank,
    pub memory: Memory,
    pub meminfo: Meminfo,
    pub requests: Vec<Request>,
    /// When the *log* was last read successfully — the requests table's own provenance,
    /// separate from the engine reads because it can fail independently.
    pub requests_asked_unix: u64,
    pub log_path: String,
    /// The probed prefill rate, or the last known one with `error` explaining the pass
    /// that could not refresh it (rule 31: keep the last known value and say which you
    /// are serving).
    pub prefill: Prefill,
}

/// The probed prefill rate — see `prefill.rs` for why this is measured rather than
/// derived from `input.tokens ÷ prompt.ms` (which spread 741–472,918 tok/s).
#[derive(Debug, Clone, Default)]
pub struct Prefill {
    /// When the probe ran; `0` means no probe has ever completed, which the page renders
    /// as a dash rather than as `0 tok/s`.
    pub asked_unix: u64,
    /// `usage.prompt_tokens` — the engine's own count for the prompt it processed.
    pub tokens: u64,
    pub elapsed_ms: u64,
    /// `tokens ÷ elapsed`, the headline number.
    pub tokps: u64,
    pub completion_id: String,
    /// The last probe's failure, kept so the page says *why* the number is stale instead
    /// of silently showing an older one.
    pub error: String,
}

impl Snapshot {
    pub fn from_engine(e: &Engine, meminfo: Meminfo, requests: Vec<Request>, log_path: &str, now: u64) -> Snapshot {
        Snapshot {
            generated_unix: now,
            bank: Bank {
                host_slots: e.host("slots") as u64,
                host_ceiling: e.host("ceilingSlots") as u64,
                host_bytes: e.host("bytes") as u64,
                device_slots: e.expert("slots") as u64,
                device_ceiling: e.expert("ceilingSlots") as u64,
                device_bytes: e.device_tier_bytes(),
                disk_bytes: e.expert("diskBytes") as u64,
                last_resize: e.last_resize(),
                context_tokens: e.context_tokens(),
                model_id: e.model_id(),
                http_status: e.instances_status,
                asked_unix: e.asked_unix,
            },
            memory: Memory {
                cpu: e.cpu(),
                gpu_capacity_bytes: e.gpu_capacity_bytes(),
                host_capacity_bytes: e.host_capacity_bytes(),
                diagnostics: e.diagnostics(),
                http_status: e.hardware_status,
                asked_unix: e.asked_unix,
            },
            meminfo,
            requests,
            requests_asked_unix: now,
            log_path: log_path.to_string(),
            prefill: Prefill::default(),
        }
    }

    /// The row `--probe` prints: what the bank holds, not how the pass felt.
    pub fn one_line(&self) -> String {
        // `—` when no probe has ever completed, never `0 tok/s`: a zero would read as a
        // measured rate of zero, which is a different claim.
        let prefill = if self.prefill.asked_unix == 0 {
            "—".to_string()
        } else {
            format!("{} tok/s", self.prefill.tokps)
        };
        format!(
            "host {:.0}/{} slots ({:.1} GB) · device {:.0}/{} ({:.1} GB) · disk {:.2} GB · prefill {prefill} · {} · {} requests",
            self.bank.host_slots,
            self.bank.host_ceiling,
            self.bank.host_bytes as f64 / 1e9,
            self.bank.device_slots,
            self.bank.device_ceiling,
            self.bank.device_bytes as f64 / 1e9,
            self.bank.disk_bytes as f64 / 1e9,
            self.bank.last_resize,
            self.requests.len()
        )
    }
}

/// `/proc/meminfo` in bytes. A `kB` field times 1024; nothing else.
pub fn meminfo() -> Meminfo {
    let mut out = Meminfo::default();
    let Ok(text) = std::fs::read_to_string("/proc/meminfo") else {
        return out;
    };
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(key), Some(kb)) = (parts.next(), parts.next()) else { continue };
        let Ok(v) = kb.parse::<u64>() else { continue };
        let bytes = v * 1024;
        match key {
            "MemTotal:" => out.total_bytes = bytes,
            "MemAvailable:" => out.available_bytes = bytes,
            "MemFree:" => out.free_bytes = bytes,
            "Cached:" => out.cached_bytes = bytes,
            _ => {}
        }
    }
    out
}

// ---------------------------------------------------------------------------
// The file. `to_json` emits, `from_json` reads; both go through `common_json` so the
// state file is the same shape `/state` serves, and there is one emitter to keep honest.
// ---------------------------------------------------------------------------

fn gi(v: u64) -> common_json::Json {
    common_json::number_from_int(v)
}
fn gf(v: f64) -> common_json::Json {
    common_json::number_from_f64(v)
}
fn gs(v: &str) -> common_json::Json {
    common_json::string(v.to_string())
}

fn req_json(r: &Request) -> common_json::Json {
    common_json::object(vec![
        ("id".into(), gs(&r.id)),
        ("unix".into(), gi(r.unix)),
        ("input_tokens".into(), gi(r.input_tokens)),
        ("output_tokens".into(), gi(r.output_tokens)),
        ("prompt_ms".into(), gf(r.prompt_ms)),
        ("decode_tokps".into(), gf(r.decode_tokps)),
        ("finish_reason".into(), gs(&r.finish_reason)),
        ("ssd_bytes".into(), gi(r.ssd_bytes)),
        ("ssd_bytes_per_token".into(), gf(r.ssd_bytes_per_token)),
        ("dma_wait_ms".into(), gf(r.dma_wait_ms)),
        ("cpu_site_jobs".into(), gi(r.cpu_site_jobs)),
        ("drive_busy_pct".into(), gf(r.drive_busy_pct)),
        ("vram_held".into(), gs(&r.vram_held)),
        ("have_completion".into(), common_json::boolean(r.have_completion)),
        ("have_engagement".into(), common_json::boolean(r.have_engagement)),
        ("joined".into(), common_json::boolean(r.joined)),
    ])
}

impl Snapshot {
    pub fn to_json(&self) -> String {
        let body = common_json::object(vec![
            ("generated_unix".into(), gi(self.generated_unix)),
            ("log_path".into(), gs(&self.log_path)),
            ("requests_asked_unix".into(), gi(self.requests_asked_unix)),
            (
                "bank".into(),
                common_json::object(vec![
                    ("host_slots".into(), gi(self.bank.host_slots)),
                    ("host_ceiling".into(), gi(self.bank.host_ceiling)),
                    ("host_bytes".into(), gi(self.bank.host_bytes)),
                    ("device_slots".into(), gi(self.bank.device_slots)),
                    ("device_ceiling".into(), gi(self.bank.device_ceiling)),
                    ("device_bytes".into(), gi(self.bank.device_bytes)),
                    ("disk_bytes".into(), gi(self.bank.disk_bytes)),
                    ("last_resize".into(), gs(&self.bank.last_resize)),
                    ("context_tokens".into(), gi(self.bank.context_tokens)),
                    ("model_id".into(), gs(&self.bank.model_id)),
                    ("http_status".into(), gi(self.bank.http_status as u64)),
                    ("asked_unix".into(), gi(self.bank.asked_unix)),
                ]),
            ),
            (
                "memory".into(),
                common_json::object(vec![
                    ("cpu".into(), gs(&self.memory.cpu)),
                    ("gpu_capacity_bytes".into(), gi(self.memory.gpu_capacity_bytes)),
                    ("host_capacity_bytes".into(), gi(self.memory.host_capacity_bytes)),
                    (
                        "diagnostics".into(),
                        common_json::string_array(self.memory.diagnostics.clone()),
                    ),
                    ("http_status".into(), gi(self.memory.http_status as u64)),
                    ("asked_unix".into(), gi(self.memory.asked_unix)),
                ]),
            ),
            (
                "meminfo".into(),
                common_json::object(vec![
                    ("total_bytes".into(), gi(self.meminfo.total_bytes)),
                    ("available_bytes".into(), gi(self.meminfo.available_bytes)),
                    ("free_bytes".into(), gi(self.meminfo.free_bytes)),
                    ("cached_bytes".into(), gi(self.meminfo.cached_bytes)),
                ]),
            ),
            (
                "prefill".into(),
                common_json::object(vec![
                    ("asked_unix".into(), gi(self.prefill.asked_unix)),
                    ("tokens".into(), gi(self.prefill.tokens)),
                    ("elapsed_ms".into(), gi(self.prefill.elapsed_ms)),
                    ("tokps".into(), gi(self.prefill.tokps)),
                    ("completion_id".into(), gs(&self.prefill.completion_id)),
                    ("error".into(), gs(&self.prefill.error)),
                ]),
            ),
            (
                "requests".into(),
                common_json::array(self.requests.iter().map(req_json)),
            ),
        ]);
        common_json::emit(&body, 2)
    }

    pub fn from_json(text: &str) -> Result<Snapshot, String> {
        let j = common_json::parse(text)?;
        let u = |path: &[&str]| -> u64 { j.at(path).and_then(|v| v.as_f64()).unwrap_or(0.0) as u64 };
        let s = |path: &[&str]| -> String {
            j.at(path).and_then(|v| v.as_str()).unwrap_or("").to_string()
        };
        let mut diagnostics = Vec::new();
        if let Some(list) = j.at(&["memory", "diagnostics"]).and_then(|d| d.as_array()) {
            for d in list {
                if let Some(m) = d.as_str() {
                    diagnostics.push(m.to_string());
                }
            }
        }
        let mut requests = Vec::new();
        if let Some(list) = j.get("requests").and_then(|r| r.as_array()) {
            for r in list {
                let g = |k: &str| -> f64 { r.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0) };
                let t = |k: &str| -> String { r.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string() };
                // A file written before the two halves were recorded says `joined` in the old
                // sense ("the engagement line was read"), and `unix != 0` already meant "the
                // completion line was read" — so those are the defaults, and `joined` is
                // recomputed as the conjunction either way.
                let joined_old = r.get("joined").and_then(|v| v.as_bool()).unwrap_or(false);
                let unix = g("unix") as u64;
                let have_completion = r
                    .get("have_completion")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(unix != 0);
                let have_engagement = r.get("have_engagement").and_then(|v| v.as_bool()).unwrap_or(joined_old);
                requests.push(Request {
                    id: t("id"),
                    unix,
                    input_tokens: g("input_tokens") as u64,
                    output_tokens: g("output_tokens") as u64,
                    prompt_ms: g("prompt_ms"),
                    decode_tokps: g("decode_tokps"),
                    finish_reason: t("finish_reason"),
                    ssd_bytes: g("ssd_bytes") as u64,
                    ssd_bytes_per_token: g("ssd_bytes_per_token"),
                    dma_wait_ms: g("dma_wait_ms"),
                    cpu_site_jobs: g("cpu_site_jobs") as u64,
                    drive_busy_pct: g("drive_busy_pct"),
                    vram_held: t("vram_held"),
                    have_completion,
                    have_engagement,
                    joined: have_completion && have_engagement,
                });
            }
        }
        Ok(Snapshot {
            generated_unix: u(&["generated_unix"]),
            log_path: s(&["log_path"]),
            requests_asked_unix: u(&["requests_asked_unix"]),
            prefill: Prefill {
                asked_unix: u(&["prefill", "asked_unix"]),
                tokens: u(&["prefill", "tokens"]),
                elapsed_ms: u(&["prefill", "elapsed_ms"]),
                tokps: u(&["prefill", "tokps"]),
                completion_id: s(&["prefill", "completion_id"]),
                error: s(&["prefill", "error"]),
            },
            bank: Bank {
                host_slots: u(&["bank", "host_slots"]),
                host_ceiling: u(&["bank", "host_ceiling"]),
                host_bytes: u(&["bank", "host_bytes"]),
                device_slots: u(&["bank", "device_slots"]),
                device_ceiling: u(&["bank", "device_ceiling"]),
                device_bytes: u(&["bank", "device_bytes"]),
                disk_bytes: u(&["bank", "disk_bytes"]),
                last_resize: s(&["bank", "last_resize"]),
                context_tokens: u(&["bank", "context_tokens"]),
                model_id: s(&["bank", "model_id"]),
                http_status: u(&["bank", "http_status"]) as u16,
                asked_unix: u(&["bank", "asked_unix"]),
            },
            memory: Memory {
                cpu: s(&["memory", "cpu"]),
                gpu_capacity_bytes: u(&["memory", "gpu_capacity_bytes"]),
                host_capacity_bytes: u(&["memory", "host_capacity_bytes"]),
                diagnostics,
                http_status: u(&["memory", "http_status"]) as u16,
                asked_unix: u(&["memory", "asked_unix"]),
            },
            meminfo: Meminfo {
                total_bytes: u(&["meminfo", "total_bytes"]),
                available_bytes: u(&["meminfo", "available_bytes"]),
                free_bytes: u(&["meminfo", "free_bytes"]),
                cached_bytes: u(&["meminfo", "cached_bytes"]),
            },
            requests,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The migration a live box needs: a state file written **before** the two halves were
    /// recorded says `joined` in the old sense ("the engagement line was read"), and
    /// `unix != 0` already meant "the completion line was read". Those are the defaults, so
    /// `--serve` reading yesterday's file renders the same rows it always did — with
    /// `joined` recomputed as the conjunction rather than trusted.
    #[test]
    fn an_old_state_file_migrates_its_half_flags() {
        let s = Snapshot::from_json(
            r#"{"requests":[{"id":"6","unix":1796821998,"joined":true},
                          {"id":"7","unix":0,"joined":true},
                          {"id":"8","unix":1796821998,"joined":false}]}"#,
        )
        .unwrap();
        assert_eq!(
            s.requests
                .iter()
                .map(|r| (r.id.as_str(), r.have_completion, r.have_engagement, r.joined))
                .collect::<Vec<_>>(),
            vec![("6", true, true, true), ("7", false, true, false), ("8", true, false, false)],
            "completion from unix, engagement from the old joined"
        );
    }

    /// What `--probe` wrote is what `--serve` reads, halves included.
    #[test]
    fn halves_survive_the_round_trip() {
        let e = Engine {
            instances: common_json::object(vec![]),
            hardware: common_json::object(vec![]),
            instances_status: 200,
            hardware_status: 200,
            asked_unix: 1796821998,
        };
        let r = Request {
            id: "6".into(),
            unix: 1796821998,
            input_tokens: 28165,
            output_tokens: 105,
            prompt_ms: 3.531,
            decode_tokps: 8.28,
            finish_reason: "tool_calls".into(),
            ssd_bytes: 9_372_893_184,
            ssd_bytes_per_token: 89_265_649.37,
            dma_wait_ms: 9606.071,
            cpu_site_jobs: 253,
            drive_busy_pct: 71.9,
            vram_held: "3264/3280".into(),
            have_completion: true,
            have_engagement: false,
            joined: false,
        };
        let s = Snapshot::from_engine(&e, Meminfo::default(), vec![r], "/tmp/x.log", 1796821998);
        let back = Snapshot::from_json(&s.to_json()).unwrap();
        assert_eq!(back.requests[0].have_completion, true);
        assert_eq!(back.requests[0].have_engagement, false);
        assert!(!back.requests[0].joined);
    }
}
