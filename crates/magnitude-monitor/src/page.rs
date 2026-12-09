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
    // Each cell is gated on the half it came from, so a request that straddles a rotation
    // still reports what was read: `have_engagement` is the only writer of the five
    // counters, `have_completion` the only writer of age, tokens and both `tok/s`.
    let (ssd, dma, cpu, drive, vram) = if r.have_engagement {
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
    // `in` and `out` are the engine's counters *as read*: an engagement-only row showing
    // `out 0` is the number the comment below refuses to print, one column over.
    let input = if r.have_completion { r.input_tokens.to_string() } else { "—".into() };
    let output = if r.have_completion { r.output_tokens.to_string() } else { "—".into() };
    let decode = if r.have_completion {
        format!("{:.1}", r.decode_tokps)
    } else {
        // "No completion line in the tail window yet", not "0 tok/s" — a row that reads
        // 0.0 tok/s is a number a person might act on. A real zero-token completion does
        // print 0.0, because that *is* what the engine measured.
        "—".into()
    };
    let prompt = if r.have_completion {
        // `prompt_ms` is **milliseconds** — the log's own `prompt.ms` field — so it is
        // divided before the `s` suffix. Writing `{:.2} s` around the raw field made the
        // page claim `1245.80 s` and `6485.80 s` for prompts of 1.25 s and 6.49 s: the
        // same class of error as the removed derived rate, a real number on a wrong axis.
        format!("{:.2} s", r.prompt_ms / 1000.0)
    } else {
        "—".into()
    };
    format!(
        "<tr><td>{}</td><td>{}</td><td class=n>{}</td><td class=n>{}</td><td class=n>{}</td>\
         <td class=n><b>{}</b></td><td class=n>{}</td><td class=n>{}</td><td class=n>{}</td>\
         <td class=n>{}</td><td>{}</td></tr>",
        esc(&r.id),
        if r.have_completion { ago(r.unix, now) } else { "—".to_string() },
        input,
        output,
        prompt,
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
    // The column people asked for, restored — but <b>measured</b>, not `input.tokens ÷
    // prompt.ms`. That derivation spread 741–472,918 tok/s because the numerator is the
    // whole prompt while `prompt.ms` on a cache hit is only the uncached suffix, and the
    // log has no field to reconcile them (`prefill.rs` has the key dump). The card says
    // what produced the number and when, so it cannot be read as a per-request rate.
    let prefill = if s.prefill.asked_unix == 0 {
        "—".to_string()
    } else {
        format!("{}", s.prefill.tokps)
    };
    let prefill_note = if s.prefill.asked_unix == 0 {
        "no probe yet · the unit opts in with --prefill-probe-every".to_string()
    } else {
        format!(
            "probed {} tokens in {} ms, {} · {}{}",
            k(s.prefill.tokens),
            s.prefill.elapsed_ms,
            ago(s.prefill.asked_unix, s.generated_unix),
            esc(&s.prefill.completion_id),
            if s.prefill.error.is_empty() { String::new() } else { format!(" · last pass failed: {}", esc(&s.prefill.error)) }
        )
    };
    out.push_str(&card(&prefill, "prefill tok/s (probed)", &prefill_note));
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
         A dash means the line that carries <i>that cell</i> was not in the tail window — \
         <code>joined=false</code> on <code>/state</code> says the two lines for that id never met.</p>",
        req_age
    ));
    out.push_str(
        "<table><tr><th>id</th><th>age</th><th>in</th><th>out</th><th>prompt</th>\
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

#[cfg(test)]
mod tests {
    use super::*;

    fn req(unix: u64, input: u64, output: u64, have_completion: bool, have_engagement: bool) -> Request {
        // The engine's own division (`requests.rs`), so a fixture with `output = 0` really
        // does carry a measured `0.0 tok/s` rather than a hand-typed one.
        const PROMPT_MS: f64 = 3531.617777;
        const DECODE_MS: f64 = 12679.544239;
        Request {
            id: "6".into(),
            unix,
            input_tokens: input,
            output_tokens: output,
            prompt_ms: PROMPT_MS,
            decode_tokps: output as f64 / (DECODE_MS / 1000.0),
            finish_reason: "tool_calls".into(),
            ssd_bytes: 9_372_893_184,
            ssd_bytes_per_token: 89_265_649.37,
            dma_wait_ms: 9606.071,
            cpu_site_jobs: 253,
            drive_busy_pct: 71.9,
            vram_held: "3264/3280".into(),
            have_completion,
            have_engagement,
            joined: have_completion && have_engagement,
        }
    }

    fn both() -> Request {
        req(1796821998, 28165, 105, true, true)
    }

    /// Each cell's text, in column order, with the bold wrapper stripped — so a test can
    /// assert the whole row instead of pattern-matching one cell at a time.
    fn cells(html: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut rest = html;
        while let Some(open) = rest.find("<td") {
            let content = &rest[open..].split_once('>').unwrap().1;
            let inner = content.split_once("</td>").unwrap().0;
            out.push(inner.replace("<b>", "").replace("</b>", "").trim().to_string());
            rest = content;
        }
        out
    }

    /// The cell bug: the template wrote `{:.0}` around a value that was already a
    /// formatted `String`, and **precision on a string truncates it** — so the duration
    /// rendered `<td class=n></td>`, blank on every row, while `decode` (`{}`) was fine.
    /// A number and a dash are both answers; an empty cell is neither.
    #[test]
    fn no_cell_is_ever_empty() {
        assert_eq!(
            cells(&row(&both(), 1796822100)),
            vec!["6", "1 min", "28165", "105", "3.53 s", "8.3", "89 MB", "9606 ms", "253", "72 %", "3264/3280"]
        );
    }

    /// The unit the `s` suffix promises. `prompt_ms` is the log's `prompt.ms` —
    /// **milliseconds** — so the cell must divide before claiming seconds. Pinned with the
    /// figures that reached the page as `1245.80 s` and `6485.80 s`, which were 1.25 s and
    /// 6.49 s.
    #[test]
    fn the_prompt_cell_converts_milliseconds_to_the_seconds_it_claims() {
        let cell = |ms: f64| {
            let mut r = both();
            r.prompt_ms = ms;
            cells(&row(&r, 1796822100))[4].clone()
        };
        assert_eq!(cell(1245.798882), "1.25 s");
        assert_eq!(cell(6485.80), "6.49 s");
        assert_eq!(cell(7587.96), "7.59 s");
        assert_eq!(cell(932.64), "0.93 s");
        assert_eq!(cell(0.0), "0.00 s", "a measured zero stays a zero");
    }

    /// `—` is the hole, `0` is a measurement — and each half dashes only its own cells. A
    /// request that straddles a rotation keeps whichever numbers were actually read.
    #[test]
    fn each_cell_is_dashed_by_its_own_missing_half() {
        // Completion read, engagement not: the counters dash, the speed cells do not.
        assert_eq!(
            cells(&row(&req(1796821998, 28165, 105, true, false), 1796822100)),
            vec!["6", "1 min", "28165", "105", "3.53 s", "8.3", "—", "—", "—", "—", "—"]
        );
        // Engagement read, completion not: the five counters stand, and age, tokens and
        // both `tok/s` dash — never a zero.
        assert_eq!(
            cells(&row(&req(0, 0, 0, false, true), 1796822100)),
            vec!["6", "—", "—", "—", "—", "—", "89 MB", "9606 ms", "253", "72 %", "3264/3280"]
        );
    }

    /// A real zero-token completion is a measurement, so it prints `0.0` — the dash is
    /// reserved for the line that never arrived.
    #[test]
    fn a_measured_zero_is_not_dashed() {
        assert_eq!(
            cells(&row(&req(1796821998, 12, 0, true, false), 1796822100)),
            vec!["6", "1 min", "12", "0", "3.53 s", "0.0", "—", "—", "—", "—", "—"]
        );
    }
}
