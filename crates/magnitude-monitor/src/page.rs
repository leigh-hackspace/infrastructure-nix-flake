//! The page.
//!
//! Plain HTML from `common-rs/web`'s reply plumbing, not a wasm bundle — the same call
//! `llm-hub` and `network-status` make, and for the same reason: every number here is
//! already learned at run time, so a client-side app would add a build step between a
//! person and the answer to "is the bank holding them in RAM?".
//!
//! The layout follows `crates/network-status`'s discipline: a card per block, and each
//! fact with **the field it came from** underneath it in smaller type, so a reader can
//! distrust one number without leaving the page. Ages come from the snapshot's own
//! stamps (`asked_unix`, `requests_asked_unix`) rather than the wall clock at render
//! time, because a page that said "just now" against its own clock would have to be
//! reloaded to stay honest — and a carried block keeps the stamp of the pass that
//! actually measured it, which is what makes `last reported` mean something.
//!
//! The body is assembled with `push_str` rather than one `format!` because the page is a
//! document, not a line: a hundred-placeholder macro is how a mis-ordered argument
//! becomes a page that shows VRAM where RAM belongs.

use crate::requests::Request;
use crate::snapshot::Snapshot;

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// "just now", "40 s", "12 min", "1 h 20 min" — seconds, formatted where a human reads.
pub fn ago(unix: u64, now: u64) -> String {
    if unix == 0 {
        return "never".to_string();
    }
    let d = now.saturating_sub(unix);
    if d < 10 {
        "just now".to_string()
    } else if d < 60 {
        format!("{d} s")
    } else if d < 3600 {
        format!("{} min", d / 60)
    } else {
        format!("{} h {} min", d / 3600, (d % 3600) / 60)
    }
}

fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

/// `196608` → `192K`, the way the engine's own CLI writes it.
fn k(tokens: u64) -> String {
    if tokens == 0 {
        return "—".to_string();
    }
    if tokens % 1024 == 0 {
        format!("{}K", tokens / 1024)
    } else {
        format!("{:.0}K", tokens as f64 / 1024.0)
    }
}

/// `hf:magnitudedev/Qwen4-35B-A3B-GGUF/NVFP4/<file>.gguf` → `Qwen4-35B-A3B · NVFP4`.
fn short_model(id: &str) -> String {
    let parts: Vec<&str> = id.trim_start_matches("hf:").split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() >= 3 {
        format!("{} · {}", parts[1], parts[2])
    } else if let Some(last) = parts.last() {
        (*last).to_string()
    } else {
        id.to_string()
    }
}

fn card(k: &str, unit: &str, field: &str) -> String {
    format!(
        "<div class=card><div class=k>{k}</div><div class=u>{unit}</div><div class=f>{field}</div></div>"
    )
}

fn row(r: &Request, now: u64) -> String {
    // `joined=false` is a hole, not a zero: the completion line was read and the
    // engagement line was not, so the counter cells say `—` rather than `0`.
    let (ssd, dma, cpu, drive, vram) = if r.joined {
        (
            format!("{:.0} MB", r.ssd_bytes_per_token / 1e6),
            format!("{:.0} ms", r.dma_wait_ms),
            format!("{}", r.cpu_site_jobs),
            format!("{:.0} %", r.drive_busy_pct),
            esc(&r.vram_held),
        )
    } else {
        ("—".into(), "—".into(), "—".into(), "—".into(), "—".into())
    };
    let decode = if r.output_tokens > 0 {
        format!("{:.1}", r.decode_tokps)
    } else {
        // A zero here is "no completion line in the tail window yet", not "0 tok/s" — and a
        // row that reads 0.0 tok/s is a number a person might act on.
        "—".into()
    };
    let prefill = if r.input_tokens > 0 {
        format!("{:.0}", r.prefill_tokps)
    } else {
        "—".into()
    };
    format!(
        "<tr><td>{}</td><td>{}</td><td class=n>{}</td><td class=n>{}</td><td class=n>{:.0}</td>\
         <td class=n><b>{}</b></td><td class=n>{}</td><td class=n>{}</td><td class=n>{}</td>\
         <td class=n>{}</td><td>{}</td></tr>",
        esc(&r.id),
        if r.unix == 0 { "—".to_string() } else { ago(r.unix, now) },
        r.input_tokens,
        r.output_tokens,
        prefill,
        decode,
        ssd,
        dma,
        cpu,
        drive,
        vram
    )
}

pub fn render(s: &Snapshot) -> String {
    let now = s.generated_unix;
    let bank_age = ago(s.bank.asked_unix, now);
    let mem_age = ago(s.memory.asked_unix, now);
    let req_age = ago(s.requests_asked_unix, now);
    // Two reads, two stamps: a block measured in an earlier pass is labelled, never merged.
    let carried = s.bank.asked_unix != now;

    let mut out = String::new();
    out.push_str(
        "<!doctype html><html lang=en><head><meta charset=utf-8>\
         <meta name=viewport content='width=device-width,initial-scale=1'>\
         <title>Magnitude · services2</title><style>\
         body{font:14px/1.45 system-ui,sans-serif;margin:1.5rem;color:#15171a;background:#fbfbfd}\
         h1{font-size:1.25rem;margin:0 0 .2rem}\
         h2{font-size:.9rem;margin:1.5rem 0 .4rem;text-transform:uppercase;letter-spacing:.05em;color:#5b6470}\
         .sub{color:#5b6470;margin:0 0 1rem}\
         .cards{display:grid;gap:.8rem;grid-template-columns:repeat(auto-fit,minmax(250px,1fr))}\
         .card{background:#fff;border:1px solid #e3e6ea;border-radius:10px;padding:.85rem 1rem}\
         .k{font-size:1.45rem;font-weight:600}\
         .u{color:#5b6470;font-size:.85rem}\
         .f{color:#8a919b;font-size:.74rem;margin-top:.35rem}\
         .dim{color:#8a919b}\
         table{border-collapse:collapse;width:100%;font-size:.85rem}\
         th,td{padding:.3rem .45rem;border-bottom:1px solid #e8eaee;text-align:left;white-space:nowrap}\
         td.n{text-align:right;font-variant-numeric:tabular-nums}\
         tr:hover{background:#f4f6f9}\
         ul{margin:.3rem 0 0 1.1rem;padding:0;font-size:.8rem;color:#5b6470}\
         </style></head><body>",
    );

    out.push_str(&format!(
        "<h1>Magnitude · services2</h1><p class=sub>{} on the RTX 3060 — the expert bank, and what \
         each request ran at. Snapshot {}, {}.</p>",
        esc(&short_model(&s.bank.model_id)),
        bank_age,
        if carried {
            "the bank card is the last good read"
        } else {
            "every number was asked, none is copied from a config file"
        }
    ));

    // --- The bank -------------------------------------------------------------
    out.push_str(&format!(
        "<h2>The expert bank <span class=u>· asked {}</span></h2><div class=cards>",
        bank_age
    ));
    out.push_str(&card(
        &s.bank.host_slots.to_string(),
        &format!("of {} slots in RAM — {}", s.bank.host_ceiling, gb(s.bank.host_bytes)),
        "streaming.host.slots · the tier that keeps the SSD out of decode",
    ));
    out.push_str(&card(
        &s.bank.device_slots.to_string(),
        &format!("of {} slots on the card — {}", s.bank.device_ceiling, gb(s.bank.device_bytes)),
        "streaming.slots · the on-card tier",
    ));
    let disk = if s.bank.disk_bytes == 0 {
        "0 MB".to_string()
    } else {
        gb(s.bank.disk_bytes)
    };
    out.push_str(&card(
        &disk,
        "still on the drive",
        "streaming.diskBytes · 0 MB means decode never reaches the SSD",
    ));
    out.push_str(&card(
        &esc(&s.bank.last_resize),
        &format!("context {}", k(s.bank.context_tokens)),
        "streaming.lastResize · allocation.contextWindowTokens",
    ));
    out.push_str("</div>");

    // --- The box --------------------------------------------------------------
    out.push_str(&format!(
        "<h2>What the box is spending <span class=u>· asked {}</span></h2><div class=cards>",
        mem_age
    ));
    out.push_str(&card(
        &gb(s.memory.gpu_capacity_bytes),
        "VRAM capacity",
        &format!(
            "physical_devices[].executors[].availability.stable_capacity_bytes · {} · what is \
             <i>held</i> is the vram_held column per request",
            esc(&s.memory.cpu)
        ),
    ));
    out.push_str(&card(
        &gb(s.meminfo.available_bytes),
        &format!("available of {}", gb(s.meminfo.total_bytes)),
        &format!(
            "/proc/meminfo MemAvailable · {} free · {} in the page cache",
            gb(s.meminfo.free_bytes),
            gb(s.meminfo.cached_bytes)
        ),
    ));
    out.push_str(&card(
        &gb(s.memory.host_capacity_bytes),
        "host capacity the engine sees",
        "availability.stable_capacity_bytes · this <b>is</b> the unit's MemoryMax — see magnitude.nix",
    ));
    out.push_str("</div><ul>");
    if s.memory.diagnostics.is_empty() {
        out.push_str("<li class=dim>none reported</li>");
    }
    for d in &s.memory.diagnostics {
        out.push_str(&format!("<li>{}</li>", esc(d)));
    }
    out.push_str("</ul>");

    // --- The requests ---------------------------------------------------------
    out.push_str(&format!(
        "<h2>Requests <span class=u>· log read {}</span></h2>\
         <p class=dim><b>decode tok/s</b> is output.tokens ÷ decode.ms — the engine's own division, \
         no network time in it. <b>SSD/token</b> is req_ssd_bytes_decode_burst ÷ output.tokens, the \
         number that decides whether decode is the drive: 0 MB means the RAM tier caught every miss. \
         A dash means the two log lines for that id did not join.</p>",
        req_age
    ));
    out.push_str(
        "<table><tr><th>id</th><th>age</th><th>in</th><th>out</th><th>prefill tok/s</th>\
         <th>decode tok/s</th><th>SSD/token</th><th>dma wait</th><th>cpu-site jobs</th>\
         <th>drive busy</th><th>vram held</th></tr>",
    );
    for r in &s.requests {
        out.push_str(&row(r, now));
    }
    if s.requests.is_empty() {
        out.push_str("<tr><td colspan=11 class=dim>no request has finished since the log was opened</td></tr>");
    }
    out.push_str("</table>");
    out.push_str(&format!(
        "<p class=f>{} · /state for the same numbers as JSON</p></body></html>",
        esc(&s.log_path)
    ));
    out
}
