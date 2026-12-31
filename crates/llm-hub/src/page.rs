//! The page.
//!
//! Plain HTML from `common-rs/web`'s reply plumbing, not a wasm bundle. The reason is
//! the content: every number here is already learned at run time, so there is nothing
//! for a client-side app to compute — a bundle would only add a build step between a
//! person and the answer to "how much context does this card take?".
//!
//! The layout is quiet, at the operator's request (2026-12-31): a number stands alone,
//! and its source travels with it in a `title` attribute. The discipline survives — the
//! markup still holds the number and the field it came out of together, and `/state`
//! carries every source field as JSON, so a reader who does not hover still has the
//! feed to distrust a single number with. What went is the noise: the sentence under
//! every number, and the paragraph that explained the page.
//!
//! The menu is a table on a wide screen and stacked cards on a narrow one, with no
//! JavaScript: CSS prints each column name above its value. The fault the redesign
//! answers is mobile — seven columns and a provenance sentence per cell on a phone is
//! a table nobody can read.
//!
//! Ages are rendered from the snapshot's own `generated_unix` rather than the wall
//! clock. A page that said "10 min ago" against a clock of its own would have to be
//! reloaded to stay honest, and a snapshot a poller read an hour later is not
//! describing the same fleet.

use common_llm::Model;
use crate::plan::Row;
use crate::snapshot::Card;
use crate::snapshot::Hub;

/// Escape what the engines said. Model ids and template markers come off a network
/// socket, and this page is served to people.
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

/// "10 min", "1 h 20 min", "just now". Kept here rather than in `main` so the page's
/// only clock is the one in the file it is rendering — and so the journal line
/// `--probe` prints ages a carried answer the same way the page does (two formatters
/// would be two ways to describe one age, which is the drift this whole crate avoids).
pub(crate) fn ago(unix: u64, now: u64) -> String {
    if unix > now {
        return "just now".to_string();
    }
    let secs = now - unix;
    if secs < 60 {
        return "just now".to_string();
    }
    let m = secs / 60;
    if m < 60 {
        return format!("{m} min");
    }
    format!("{} h {} min", m / 60, m % 60)
}

/// 262144 → "262,144". A context window is the one number on the page a person
/// compares, and comparing 262144 against 131072 works; against 2621440 it does not.
fn group(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// One decimal. A throughput measured to 32.55 is no more useful than 32.6, and a column
/// whose widths vary with the number of digits is a column nobody can compare.
fn rate(v: f64) -> String {
    format!("{v:.1}")
}

fn yes_no(v: Option<bool>) -> &'static str {
    match v {
        None => "not reported",
        Some(true) => "yes",
        Some(false) => "no",
    }
}

/// A state as a pill. The colour carries the verdict at a glance; the word stays the
/// crate's own (`loaded`, `answers`, `not reported`, `absent`), so the page and
/// `/state` say the same thing. A three-valued field stays three-valued: `loaded`
/// from an Ollama-style list is `unknown`, and printing `no` would claim an engine is
/// not running on the evidence that it failed to say.
fn badge(class: &str, text: &str) -> String {
    format!("<span class=\"badge {class}\">{}</span>", esc(text))
}

fn state_badge(state: &str) -> String {
    let class = match state {
        "loaded" => "ok",
        "answers" => "info",
        "not loaded now" | "not reported" => "warn",
        "absent" => "err",
        _ => "muted",
    };
    badge(class, state)
}

fn load_badge(v: Option<bool>) -> String {
    match v {
        None => badge("muted", "unknown"),
        Some(true) => badge("ok", "loaded"),
        Some(false) => badge("warn", "not loaded"),
    }
}

/// One cell of the menu table: the value, a short tag under it, and the full
/// provenance in a `title`. The tag is a fact a person needs ("measured 26 min ago",
/// "declared"); the sentence that keeps the value honest is one hover away, and the
/// markup still holds the two together.
fn cell(value: &str, tag: &str, title: &str, label: &str) -> String {
    let mut out = format!("<td data-label=\"{}\"", esc(label));
    if !title.is_empty() {
        out.push_str(&format!(" title=\"{}\"", esc(title)));
    }
    out.push('>');
    out.push_str(value);
    if !tag.is_empty() {
        out.push_str(&format!("<span class=tag>{}</span>", esc(tag)));
    }
    out.push_str("</td>\n");
    out
}

/// One fact and the field it came from, as one span: the value visible, the source in
/// a `title`. Same discipline as `cell()` — a number on this page is only as good as
/// the sentence saying where it was read, and the sentence no longer competes with it.
fn fact(label: &str, value: &str, source: &str) -> String {
    let t = if source.is_empty() {
        String::new()
    } else {
        format!(" title=\"{}\"", esc(source))
    };
    format!("<span{t}>{label} {value}</span>")
}

/// The provenance behind a measured speed cell: which fields the numbers came out of,
/// the shape of the turn they came from, and the row's declared expectation. This is
/// the string the page used to print under every number; it is now the hover text, so
/// it keeps every word and loses none of its checks.
fn speed_provenance(sp: &common_llm::Speed, now: u64, declared: &str, declared_src: &str) -> String {
    let mut src = if sp.measured_unix == 0 {
        "engine's own /metrics".to_string()
    } else {
        format!("engine's own /metrics, turn {} ago", ago(sp.measured_unix, now))
    };
    // The denominator of a rate is not decoration, but it is not the number either:
    // a Home Assistant turn whose 45,247-token prompt had 844 tokens new is KV reuse,
    // and a prefill rate over those 844 tokens means something a reader can only
    // check if the read/reuse split is stated somewhere (measured 2026-12-12).
    if let (Some(total), Some(read)) = (sp.prompt_tokens, sp.prompt_read) {
        src.push_str(&format!(
            "; {} out, {} of {} prompt tokens read{}",
            group(sp.output_tokens.unwrap_or(0)),
            group(read),
            group(total),
            match sp.reused {
                Some(reused) if reused > 0 => format!(", {} reused", group(reused)),
                _ => String::new(),
            }
        ));
    }
    if sp.prefill_tok_s.is_none() {
        if let Some(read) = sp.prompt_read {
            if read < common_llm::MIN_PREFILL_TOKENS {
                src.push_str(&format!(
                    "; prefill needs {} tokens read or more",
                    group(common_llm::MIN_PREFILL_TOKENS)
                ));
            }
        }
    }
    if !declared.is_empty() {
        src.push_str(&format!("; declared estimate: {declared}, {declared_src}"));
    }
    src
}

/// The throughput cell. The engine's own measurement of the last turn it served is the
/// value, because it is the only one that is a fact about *this* card today; the tag
/// says how old that measurement is, and the hover carries the turn's shape and the
/// row's declared expectation. A card with no measured turn shows the declared
/// estimate as the value, tagged `declared`, so a cold pack is not shown as zero.
fn speed_cell(r: &Row, now: u64) -> String {
    let declared = r.combo.speed.clone();
    let declared_src = if r.combo.speed_source.is_empty() {
        "common/llm-plans.nix".to_string()
    } else {
        r.combo.speed_source.clone()
    };
    match &r.live_speed {
        Some(sp) => {
            let mut bits: Vec<String> = Vec::new();
            if let Some(v) = sp.decode_tok_s {
                bits.push(format!("{} tok/s decode", rate(v)));
            }
            if let Some(v) = sp.prefill_tok_s {
                bits.push(format!("{} tok/s prefill", rate(v)));
            }
            let value = if bits.is_empty() {
                "<span class=muted>no turn measured</span>".to_string()
            } else {
                format!("<span class=num>{}</span>", esc(&bits.join(" · ")))
            };
            let tag = if sp.measured_unix == 0 {
                "measured".to_string()
            } else {
                format!("measured {}", ago(sp.measured_unix, now))
            };
            cell(&value, &tag, &speed_provenance(sp, now, &declared, &declared_src), "speed")
        }
        None if !declared.is_empty() => cell(
            &format!("<span class=num>{}</span>", esc(&declared)),
            "declared",
            &format!("declared estimate: {declared_src}"),
            "speed",
        ),
        None => cell("<span class=muted>no turn measured yet</span>", "", "", "speed"),
    }
}

/// What it costs to put this pack on the card. Declared, and declared in the plan table
/// for the reason `common/llm-plans.nix`'s header gives: the cost of a switch is known
/// before anyone runs it, and no engine reports it afterwards.
fn switch_cell(r: &Row) -> String {
    if !r.combo.switchable {
        return cell(
            "<span class=muted>not switchable</span>",
            "",
            "this box has one pack",
            "switch",
        );
    }
    if r.combo.load_ms == 0 {
        return cell("<span class=num>switchable</span>", "", "no measured cold load", "switch");
    }
    cell(
        &format!("<span class=num>{} s to cold-load</span>", r.combo.load_ms / 1000),
        "",
        "measured cold load, common/llm-plans.nix",
        "switch",
    )
}

/// The context cell: the window, a `last reported` tag when the number came from the
/// card's memory rather than this pass, and the field in the hover.
fn context_cell(r: &Row) -> String {
    match r.context_window {
        Some(v) => {
            let tag = if r.context_asked_unix.is_some() {
                "last reported"
            } else {
                ""
            };
            cell(
                &format!("<span class=num>{}</span>", group(v)),
                tag,
                &r.context_source,
                "context",
            )
        }
        None => cell(
            "<span class=muted>not reported</span>",
            "",
            &r.context_source,
            "context",
        ),
    }
}

/// The model cell: the id a client dials, the row's title and the declared size as
/// dimmed lines under it. It is the wide column, and the only one without a label on
/// a phone — it is the card's heading.
fn model_cell(r: &Row) -> String {
    let mut out = format!("<td class=no-label><code>{}</code>", esc(&r.combo.key));
    if r.combo.abliterated {
        out.push_str(&badge("abliterated", "ABLITERATED"));
    }
    if !r.combo.title.is_empty() {
        out.push_str(&format!("<span class=sub>{}</span>", esc(&r.combo.title)));
    }
    let params = if r.combo.params.is_empty() {
        "not declared".to_string()
    } else {
        r.combo.params.clone()
    };
    out.push_str(&format!("<span class=sub>{}</span>", esc(&params)));
    out.push_str("</td>\n");
    out
}

/// The menu as a table: one row per id this router will serve, with the state, the
/// window, the measured rate and the switch cost side by side, so choosing between two
/// cards is a comparison rather than a visit to three boxes.
fn menu_table(rows: &[Row], now: u64) -> String {
    let mut out = String::new();
    out.push_str("<section class=menu>\n<h2>The menu</h2>\n");
    if rows.is_empty() {
        out.push_str("<p class=muted>No menu rows: this hub serves the page without a ");
        out.push_str("plan file, so nothing is routable. The cards below are what the ");
        out.push_str("endpoints answered, and none of them is a model this router will serve.</p>\n");
        out.push_str("</section>\n");
        return out;
    }
    out.push_str("<p class=meta>Dial any id at <code>/v1/chat/completions</code>. Hover a ");
    out.push_str("number for its source; <a href=/state>/state</a> carries every source field as JSON.</p>\n");
    out.push_str("<table><thead><tr><th>model</th><th>state</th><th>context</th><th>speed</th><th>switch</th></tr></thead><tbody>\n");
    for r in rows {
        out.push_str("<tr>");
        out.push_str(&model_cell(r));
        out.push_str(&format!("<td data-label=\"state\">{}</td>\n", state_badge(&r.state)));
        out.push_str(&context_cell(r));
        out.push_str(&speed_cell(r, now));
        out.push_str(&switch_cell(r));
        out.push_str("</tr>\n");
    }
    out.push_str("</tbody></table>\n</section>\n");
    out
}

/// One model on a card: the id, its state pill, and the three measured facts in one
/// line, each with its field in the hover.
fn model_line(m: &Model) -> String {
    let ctx = match m.context_window {
        Some(v) => format!("<b class=num>{}</b>", group(v)),
        None => "<b class=muted>not reported</b>".to_string(),
    };
    let inp = if m.input.is_empty() {
        "<b class=muted>not reported</b>".to_string()
    } else {
        format!("<b>{}</b>", esc(&m.input.join(", ")))
    };
    let reason = format!(
        "<b{}>{}</b>",
        if m.reasoning.is_none() { " class=muted" } else { "" },
        yes_no(m.reasoning)
    );
    format!(
        "<div class=model>\n<code>{}</code> {}\n<p class=facts>\n{}\n{}\n{}\n</p>\n</div>\n",
        esc(&m.id),
        load_badge(m.loaded),
        fact("context", &ctx, &m.ctx_source),
        fact("input", &inp, &m.input_source),
        fact("reasoning", &reason, &m.reasoning_source),
    )
}

/// The endpoint's own evidence, *above* its models: the URL to dial, each probe's HTTP
/// status, when it was asked, the failure text if there was one, and the age of a
/// carried answer. This is the part of a card that stays true while an engine is down,
/// which is why it is not a footer.
fn card_head(c: &Card, now: u64) -> String {
    let mut out = format!("<h2>{}</h2>\n", esc(&c.name));
    out.push_str(&format!(
        "<p class=meta><a href=\"{}\">{}</a> · models HTTP {} · props HTTP {} · asked {}</p>\n",
        esc(&c.base_url),
        esc(&c.base_url),
        esc(&c.models_http),
        esc(&c.props_http),
        esc(&ago(c.asked_unix, now)),
    ));
    if !c.note.is_empty() {
        out.push_str(&format!("<p class=sub>{}</p>\n", esc(&c.note)));
    }
    if let Some(ref e) = c.error {
        out.push_str(&format!("<p class=err>this ask: {}</p>\n", esc(e)));
    }
    if let Some(k) = c.kept_since_unix {
        out.push_str(&format!(
            "<p class=err>models below are from {} — this ask returned no model list, and an \
             empty page is not the truth about an engine that is loading.</p>\n",
            esc(&ago(k, now)),
        ));
    }
    out
}

/// The whole page, from one snapshot.
pub fn render(hub: &Hub, rows: &[Row]) -> String {
    let now = hub.generated_unix;
    let mut out = String::new();
    out.push_str("<!doctype html>\n<html lang=en><head><meta charset=utf-8>");
    out.push_str("<meta name=viewport content=\"width=device-width, initial-scale=1\">");
    out.push_str("<title>Space LLMs</title><style>");
    out.push_str(":root{--bg:#fff;--fg:#1c1e21;--muted:#5f6670;--line:#e3e6ea;--card:#fff;--link:#0b57d0;");
    out.push_str("--ok-bg:#e4f1e7;--ok-fg:#116329;--info-bg:#e7eef9;--info-fg:#1a4d8f;--warn-bg:#f9f0da;--warn-fg:#7a5c00;--err-bg:#fbe9e7;--err-fg:#a02128}");
    out.push_str("@media (prefers-color-scheme:dark){:root{--bg:#13161a;--fg:#e7e9ec;--muted:#98a0aa;--line:#2b3138;--card:#181c21;--link:#8ab4f8;");
    out.push_str("--ok-bg:#12291a;--ok-fg:#6fce83;--info-bg:#16233a;--info-fg:#8ab4f8;--warn-bg:#2e2510;--warn-fg:#e3c469;--err-bg:#331b19;--err-fg:#f0a3a0}}");
    out.push_str("body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.5 system-ui,-apple-system,'Segoe UI',Roboto,sans-serif}");
    out.push_str("main{max-width:64rem;margin:0 auto;padding:1.5rem 1.25rem 3rem}");
    out.push_str("h1{font-size:1.35rem;font-weight:650;margin:0 0 .75rem}");
    out.push_str("h2{font-size:1.02rem;font-weight:650;margin:0 0 .35rem}");
    out.push_str("p{margin:.35rem 0}");
    out.push_str(".meta{color:var(--muted);font-size:13px}");
    out.push_str(".sub{display:block;color:var(--muted);font-size:12.5px;margin-top:.2rem}");
    out.push_str("a{color:var(--link)}");
    out.push_str("code{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:.9em;overflow-wrap:anywhere}");
    out.push_str(".num{font-variant-numeric:tabular-nums;font-weight:600}");
    out.push_str(".muted{color:var(--muted)}");
    out.push_str(".err{color:var(--err-fg);font-size:13.5px}");
    out.push_str("section.card{border:1px solid var(--line);background:var(--card);border-radius:10px;padding:.8rem 1rem;margin:1rem 0}");
    out.push_str("table{width:100%;border-collapse:collapse;margin-top:.6rem}");
    out.push_str("th{font-size:11.5px;font-weight:600;text-transform:uppercase;letter-spacing:.05em;color:var(--muted);text-align:left;padding:.3rem .55rem;border-bottom:1px solid var(--line)}");
    out.push_str("td{padding:.55rem;border-bottom:1px solid var(--line);vertical-align:top;font-size:14px}");
    out.push_str("tbody tr:last-child td{border-bottom:none}");
    out.push_str(".tag{display:block;color:var(--muted);font-size:12px;margin-top:.15rem}");
    out.push_str(".badge{display:inline-block;font-size:12px;font-weight:600;border-radius:999px;padding:.08rem .55rem;white-space:nowrap}");
    out.push_str(".badge.ok{background:var(--ok-bg);color:var(--ok-fg)}");
    out.push_str(".badge.info{background:var(--info-bg);color:var(--info-fg)}");
    out.push_str(".badge.warn{background:var(--warn-bg);color:var(--warn-fg)}");
    out.push_str(".badge.err{background:var(--err-bg);color:var(--err-fg)}");
    out.push_str(".badge.muted{background:var(--line);color:var(--muted)}");
    out.push_str(".badge.abliterated{background:#7a1f1f;color:#fff}");
    out.push_str(".model{margin-top:.6rem;padding-top:.5rem;border-top:1px solid var(--line)}");
    out.push_str(".model code{font-weight:600}");
    out.push_str(".facts{margin:.25rem 0 0;color:var(--muted);font-size:13px}");
    out.push_str(".facts span+span{margin-left:.9rem}");
    out.push_str(".facts b{font-weight:600;color:var(--fg)}");
    // Narrow screens: the table becomes one card per row, and the column name is
    // printed above each value. No JavaScript, and no width the phone has to shrink.
    out.push_str("@media (max-width:44rem){");
    out.push_str("thead{display:none}");
    out.push_str("table,tbody,tr,td{display:block}");
    out.push_str("tr{border:1px solid var(--line);border-radius:10px;margin:.6rem 0;padding:.15rem .8rem .4rem}");
    out.push_str("td{border-bottom:1px solid var(--line);padding:.45rem 0}");
    out.push_str("tbody tr:last-child td{border-bottom:none}");
    out.push_str("td::before{content:attr(data-label);display:block;font-size:11px;font-weight:600;text-transform:uppercase;letter-spacing:.05em;color:var(--muted);margin-bottom:.1rem}");
    out.push_str("td.no-label::before{content:none}");
    out.push_str("td.no-label{padding-bottom:.5rem}");
    out.push('}');
    out.push_str("</style></head><body>\n<main>\n");
    out.push_str("<h1>Space LLMs</h1>\n");
    out.push_str(&menu_table(rows, now));
    if hub.cards.is_empty() {
        // The one state that is not about any engine: this hub has never written a
        // state file, so every sentence below would be an invention. Say the fact and
        // the fix, rather than rendering an empty inventory that reads as an empty
        // fleet.
        out.push_str("<p class=err>Nothing here yet: <code>llm-hub --probe</code> has not ");
        out.push_str("written a state file on this box, so there is no answer to show — check ");
        out.push_str("<code>systemctl status llm-hub-probe.service</code>.</p>\n");
    }
    for c in hub.cards.iter() {
        out.push_str("<section class=card>\n");
        out.push_str(&card_head(c, now));
        if c.models.is_empty() {
            out.push_str("<p class=sub>No model reported, and no earlier answer to carry over.</p>\n");
        }
        for m in c.models.iter() {
            out.push_str(&model_line(m));
        }
        out.push_str("</section>\n");
    }
    out.push_str("<p class=meta><a href=/state>/state</a> — the same facts as JSON, with every source field.</p>\n");
    out.push_str("</main>\n</body></html>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::Card;
    use crate::snapshot::Hub;
    use common_llm::Model;

    fn card() -> Card {
        Card {
            id: "strata".to_string(),
            name: "services2 — RTX 3060".to_string(),
            note: "CUDA 13, qwen3.8 iq1_m".to_string(),
            base_url: "https://strata-services2.int.leighhack.org/v1".to_string(),
            models_url: "https://strata-services2.int.leighhack.org/v1/models".to_string(),
            props_url: "https://strata-services2.int.leighhack.org/props".to_string(),
            metrics_url: "https://x.int/metrics".to_string(),
            metrics_http: "200".to_string(),
            models_http: "502".to_string(),
            props_http: "200".to_string(),
            speed: None,
            error: Some("upstream refused".to_string()),
            asked_unix: 1000000600,
            kept_since_unix: Some(1000000000),
            models: vec![Model {
                id: "qwen3.8-flash-next-coder-iq1m".to_string(),
                context_window: Some(262144),
                ctx_source: "v1/models meta.n_ctx".to_string(),
                input: vec!["text".to_string(), "image".to_string()],
                input_source: "v1/models architecture.input_modalities".to_string(),
                reasoning: Some(true),
                reasoning_source: "/props chat_template <think>".to_string(),
                loaded: Some(true),
            }],
            context_memory: Vec::new(),
            reasoning_memory: Vec::new(),
        }
    }

    fn hub(c: Card) -> Hub {
        Hub { generated_unix: 1000000600, cards: vec![c] }
    }

    #[test]
    fn a_number_and_the_field_it_came_from_are_asserted_together() {
        // The two strings a reader needs together. A page that keeps the number and
        // drops the source is the hand-written config with extra steps; one that keeps
        // the source and drops the number answers nothing. The source now travels in
        // a `title` attribute instead of a printed line — still in the markup, still
        // beside the number, and no longer competing with it.
        let body = render(&hub(card()), &[]);
        assert!(body.contains("262,144"), "{body}");
        assert!(body.contains("v1/models meta.n_ctx"), "{body}");
        assert!(body.contains("architecture.input_modalities"), "{body}");
        assert!(body.contains("chat_template"), "{body}");
    }

    #[test]
    fn a_carried_answer_says_so_and_a_dead_endpoint_stays_visible() {
        // The case someone actually looks at, during an engine restart: both ages, and
        // the endpoint's evidence above the numbers rather than under them.
        let body = render(&hub(card()), &[]);
        assert!(body.contains("HTTP 502"), "{body}");
        assert!(body.contains("upstream refused"), "{body}");
        assert!(body.contains("models below are from 10 min"), "{body}");
    }

    #[test]
    fn an_unreported_field_says_not_reported_rather_than_a_blank() {
        // A blank beside "max context" reads as zero, and zero is a claim nobody made.
        let mut c = card();
        c.models[0].context_window = None;
        c.models[0].ctx_source = "not reported".to_string();
        c.models[0].loaded = None;
        let body = render(&hub(c), &[]);
        assert!(body.contains("not reported"), "{body}");
        assert!(body.contains("unknown"), "{body}");
    }

    #[test]
    fn an_empty_hub_says_the_probe_has_never_run() {
        // Distinguishable from "the fleet runs no models", which is what a bare page
        // would otherwise claim.
        let body = render(&Hub { generated_unix: 1000000600, cards: Vec::new() }, &[]);
        assert!(body.contains("has not written a state file"), "{body}");
    }

    #[test]
    fn html_from_an_engine_is_escaped() {
        let mut c = card();
        c.name = "services2 <script>alert(1)</script>".to_string();
        let body = render(&hub(c), &[]);
        assert!(!body.contains("<script>alert(1)"), "{body}");
        assert!(body.contains("&lt;script&gt;alert(1)"), "{body}");
    }

    #[test]
    fn two_cards_never_merge_on_their_model_id() {
        // Measured 2026-11-28: `strata` and `strata3` report the same model id at
        // different context windows, and that difference is the page's whole point.
        let mut a = card();
        a.id = "strata".to_string();
        a.name = "services2 — RTX 3060".to_string();
        a.models_http = "200".to_string();
        a.error = None;
        a.kept_since_unix = None;
        let mut b = card();
        b.id = "strata3".to_string();
        b.name = "services3 — GTX 1080 Ti".to_string();
        b.base_url = "https://strata-services3.int.leighhack.org/v1".to_string();
        b.models[0].context_window = Some(131072);
        b.models_http = "200".to_string();
        b.error = None;
        b.kept_since_unix = None;
        let body = render(&Hub { generated_unix: 1000000600, cards: vec![a, b] }, &[]);
        assert!(body.contains("262,144"), "{body}");
        assert!(body.contains("131,072"), "{body}");
    }

    fn menu_row(live: Option<common_llm::Speed>) -> Row {
        Row {
            combo: crate::plan::Combo {
                key: "services2/qwen3.8-flash-next-q2_0".to_string(),
                box_id: "services2".to_string(),
                card: String::new(),
                addr: "10.3.1.21".to_string(),
                pack: "qwen3.8-flash-next-q2_0".to_string(),
                abliterated: false,
                model_id: String::new(),
                title: "Qwen3.8-Flash-Next (Q2_0, 180B) on the RTX 3060".to_string(),
                note: String::new(),
                via: "strata-services2.int.leighhack.org".to_string(),
                switchable: true,
                load_ms: 240000,
                params: "180B params, 61.9 GiB of pack at 2-bit".to_string(),
                speed: "21-30 tok/s decode, warm".to_string(),
                speed_source: "machines/services2/STRATA.md, measured 2026-12-10".to_string(),
            },
            state: "loaded".to_string(),
            context_window: Some(262144),
            context_source: "v1/models meta.n_ctx".to_string(),
            context_asked_unix: None,
            input: Vec::new(),
            reasoning: None,
            reasoning_source: String::new(),
            asked_unix: Some(1000000600),
            node_state: None,
            live_speed: live,
            live_speed_asked_unix: Some(1000000600),
        }
    }

    #[test]
    fn an_abliterated_row_has_a_visible_badge() {
        let mut row = menu_row(None);
        row.combo.abliterated = true;
        let body = render(&Hub { generated_unix: 1000000600, cards: Vec::new() }, &[row]);
        assert!(body.contains("<span class=\"badge abliterated\">ABLITERATED</span>"), "{body}");
    }

    #[test]
    fn the_menu_carries_the_id_the_window_the_size_and_both_speeds() {
        let live = common_llm::Speed {
            decode_tok_s: Some(32.5),
            prefill_tok_s: Some(305.0),
            prompt_tokens: Some(169182),
            prompt_read: Some(169182),
            reused: Some(0),
            prompt_ms: Some(554.9),
            decode_ms: Some(4123.0),
            output_tokens: Some(134),
            duration_s: Some(11.2),
            source: "GET /metrics requests[-1]: decode_tok_s, and prompt_read/prompt_ms for prefill".to_string(),
            measured_unix: 1000000300,
        };
        let body = render(&Hub { generated_unix: 1000000600, cards: Vec::new() }, &[menu_row(Some(live))]);
        // The id a client has to type, the window, the size, and *both* throughput
        // claims: the engine's own measurement of the turn it served is the value, and
        // the row's declared expectation travels with it in the hover. A table without
        // the source is a second list nobody can distrust.
        assert!(body.contains("services2/qwen3.8-flash-next-q2_0"), "{body}");
        assert!(body.contains("262,144"), "{body}");
        assert!(body.contains("180B params, 61.9 GiB of pack at 2-bit"), "{body}");
        assert!(body.contains("32.5 tok/s decode"), "{body}");
        assert!(body.contains("305.0 tok/s prefill"), "{body}");
        assert!(body.contains("engine's own /metrics"), "{body}");
        assert!(body.contains("21-30 tok/s decode, warm"), "{body}");
        assert!(body.contains("240 s to cold-load"), "{body}");
    }

    #[test]
    fn a_menu_with_no_rows_says_nothing_is_routable_rather_than_printing_an_empty_table() {
        // A hub serving the page without --plans has no menu at all. An empty table reads
        // as "this fleet has no models", which is the false statement this whole crate is
        // built to avoid.
        let body = render(&Hub { generated_unix: 1000000600, cards: Vec::new() }, &[]);
        assert!(body.contains("The menu"), "{body}");
        assert!(body.contains("without a plan file"), "{body}");
    }

    #[test]
    fn a_card_that_has_served_nothing_shows_the_estimate_and_not_a_zero() {
        let body = render(&Hub { generated_unix: 1000000600, cards: Vec::new() }, &[menu_row(None)]);
        assert!(body.contains("21-30 tok/s decode, warm"), "{body}");
        assert!(body.contains("declared estimate: machines/services2/STRATA.md"), "{body}");
        assert!(!body.contains("0.0 tok/s"), "never invent a rate the engine did not report");
    }

    #[test]
    fn a_measured_rate_carries_the_shape_of_the_turn_it_came_from() {
        let live = common_llm::Speed {
            decode_tok_s: Some(19.3),
            prefill_tok_s: None,
            prompt_tokens: Some(65),
            prompt_read: Some(65),
            reused: Some(0),
            prompt_ms: Some(3888.0),
            decode_ms: Some(2073.0),
            output_tokens: Some(40),
            duration_s: Some(5.9),
            source: "GET /metrics requests[-1]: decode_tok_s, and prompt_read/prompt_ms for prefill".to_string(),
            measured_unix: 1000000300,
        };
        let body = render(&Hub { generated_unix: 1000000600, cards: Vec::new() }, &[menu_row(Some(live))]);
        // The number is the number. The turn it came from — 40 out, 65 tokens read out of a
        // 65-token prompt — sits in the hover under it, where it can be checked without
        // making the column unreadable, and the missing prefill is named as missing rather
        // than silently dropped: 65 tokens read is the engine's fixed cost, not a rate.
        assert!(body.contains("19.3 tok/s decode"), "{body}");
        assert!(body.contains("40 out, 65 of 65 prompt tokens read"), "{body}");
        assert!(body.contains("prefill needs 200 tokens read or more"), "{body}");
    }

    #[test]
    fn a_reused_prompt_is_printed_as_reuse_beside_the_rate_it_came_from() {
        let live = common_llm::Speed {
            decode_tok_s: Some(24.4),
            prefill_tok_s: Some(86.1),
            prompt_tokens: Some(45247),
            prompt_read: Some(844),
            reused: Some(44403),
            prompt_ms: Some(9805.0),
            decode_ms: Some(64503.7),
            output_tokens: Some(1576),
            duration_s: Some(66.3),
            source: "GET /metrics requests[-1]: decode_tok_s, and prompt_read/prompt_ms for prefill".to_string(),
            measured_unix: 1000000300,
        };
        let body = render(&Hub { generated_unix: 1000000600, cards: Vec::new() }, &[menu_row(Some(live))]);
        assert!(body.contains("24.4 tok/s decode · 86.1 tok/s prefill"), "{body}");
        assert!(body.contains("1,576 out, 844 of 45,247 prompt tokens read, 44,403 reused"), "{body}");
    }

    #[test]
    fn the_page_declares_a_viewport_and_a_column_label_per_cell() {
        // The two facts the mobile redesign rests on. A page without the viewport meta
        // renders at a desktop width and the phone shrinks it — the fault the operator
        // reported. A cell without its `data-label` stacks on a phone with no name,
        // and a bare number with no column is the blank this whole crate refuses.
        let body = render(&Hub { generated_unix: 1000000600, cards: Vec::new() }, &[menu_row(None)]);
        assert!(body.contains("name=viewport"), "{body}");
        assert!(body.contains("data-label=\"speed\""), "{body}");
        assert!(body.contains("data-label=\"context\""), "{body}");
        assert!(body.contains("data-label=\"switch\""), "{body}");
    }

    #[test]
    fn a_state_is_a_badge_and_a_dead_box_is_red() {
        // The verdict carries colour, and the word stays the crate's own: a page that
        // painted `absent` green would be lying with its palette.
        let mut r = menu_row(None);
        r.state = "absent".to_string();
        let body = render(&Hub { generated_unix: 1000000600, cards: Vec::new() }, &[r]);
        assert!(body.contains("badge err"), "{body}");
        assert!(body.contains(">absent<"), "{body}");
    }
}