//! The page.
//!
//! Plain HTML from `common-rs/web`'s reply plumbing, not a wasm bundle. The reason is
//! the content: every number here is already learned at run time, so there is nothing
//! for a client-side app to compute — a bundle would only add a build step between a
//! person and the answer to "how much context does this card take?". The layout still
//! follows `crates/network-status`'s discipline (a card per endpoint, each fact with
//! the field it came from underneath in smaller type) because that is what lets a
//! reader distrust a single number without leaving the page.
//!
//! Ages are rendered from the snapshot's own `generated_unix` rather than the wall
//! clock. A page that said "10 min ago" against a clock of its own would have to be
//! reloaded to stay honest, and a snapshot a poller read an hour later is not
//! describing the same fleet.

use common_llm::Model;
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

/// One fact and the authority it came from, as one row: the value, then the field it
/// was read out of (`v1/models meta.n_ctx`, `/props default_generation_settings.n_ctx`,
/// …). The `src` span is dimmed by CSS rather than hidden — the number is what a person
/// scans for, and the sentence that keeps it honest must not compete with it.
fn row(label: &str, value: &str, source: &str) -> String {
    format!(
        "<p class=row><span class=k>{}</span><span class=v>{}</span><span class=src>{}</span></p>\n",
        esc(label),
        esc(value),
        esc(source),
    )
}

fn yes_no(v: Option<bool>) -> &'static str {
    match v {
        None => "not reported",
        Some(true) => "yes",
        Some(false) => "no",
    }
}

// A three-valued field stays three-valued on the page: `loaded` from an Ollama-style
// list means *unknown*, and printing `no` would claim an engine is not running on the
// evidence that it failed to say. Same rule the state file follows.
fn load_state(v: Option<bool>) -> &'static str {
    match v {
        None => "unknown",
        Some(true) => "loaded",
        Some(false) => "not loaded",
    }
}

fn model_block(m: &Model) -> String {
    let ctx = match m.context_window {
        Some(v) => group(v),
        None => "not reported".to_string(),
    };
    let inp = if m.input.is_empty() {
        "not reported".to_string()
    } else {
        m.input.join(", ")
    };
    let mut out = format!("<h3>{}</h3>\n", esc(&m.id));
    out.push_str(&row("max context", &ctx, &m.ctx_source));
    out.push_str(&row("input", &inp, &m.input_source));
    out.push_str(&row("reasoning", yes_no(m.reasoning), &m.reasoning_source));
    out.push_str(&row("state", load_state(m.loaded), "v1/models status.value"));
    out
}

/// The endpoint's own evidence, *above* its models: which two URLs were asked, what
/// each answered, what the failure said, and when. This is the part of a card that
/// stays true while an engine is down, which is why it is not a footer.
fn card_head(c: &Card, now: u64) -> String {
    let mut out = format!("<h2>{}</h2>\n", esc(&c.name));
    if !c.note.is_empty() {
        out.push_str(&format!("<p class=muted>{}</p>\n", esc(&c.note)));
    }
    out.push_str(&format!(
        "<p class=src>dial <a href=\"{}\">{}</a> · GET {} → HTTP {} · GET {} → HTTP {} · asked {}</p>\n",
        esc(&c.base_url),
        esc(&c.base_url),
        esc(&c.models_url),
        esc(&c.models_http),
        esc(&c.props_url),
        esc(&c.props_http),
        esc(&ago(c.asked_unix, now)),
    ));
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
pub fn render(hub: &Hub) -> String {
    let now = hub.generated_unix;
    let mut out = String::new();
    out.push_str("<!doctype html>\n<html lang=en><head><meta charset=utf-8>");
    out.push_str("<title>Space LLMs</title><style>");
    out.push_str("body{font:15px/1.45 system-ui;max-width:58rem;margin:1rem auto;padding:0 1rem}");
    out.push_str("h1,h2,h3{font-weight:600;margin:1rem 0 .2rem}h3{font-size:15px}");
    out.push_str("section{border:1px solid #bbb;border-radius:6px;padding:.2rem .8rem .6rem;margin:.8rem 0}");
    out.push_str("p.row{margin:.15rem 0}span.k{display:inline-block;width:8.5rem;opacity:.65}");
    out.push_str("span.v{font-weight:600;font-variant-numeric:tabular-nums}");
    out.push_str("p.src{opacity:.6;font-size:13px}p.err{color:#b33;font-size:14px}");
    out.push_str("a{color:#0645ad}</style></head><body>\n");
    out.push_str("<h1>Space LLMs</h1>\n");
    out.push_str("<p class=src>Every number here is read from the engine that serves it, at ");
    out.push_str("the time that card was asked; nothing on this page is written down in the ");
    out.push_str("flake, and the line under each number names the field it came out of.</p>\n");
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
        out.push_str("<section>\n");
        out.push_str(&card_head(c, now));
        if c.models.is_empty() {
            out.push_str("<p class=muted>No model reported, and no earlier answer to carry over.</p>\n");
        }
        for m in c.models.iter() {
            out.push_str(&model_block(m));
        }
        out.push_str("</section>\n");
    }
    out.push_str("<p class=src><a href=/state>/state</a> is the same facts as JSON, with the ");
    out.push_str("same source fields — machine-readable by design, because a page a person ");
    out.push_str("reads and a file a check reads must not be able to disagree.</p>\n");
    out.push_str("</body></html>\n");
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
            models_http: "502".to_string(),
            props_http: "200".to_string(),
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
        // the source and drops the number answers nothing.
        let body = render(&hub(card()));
        assert!(body.contains("262,144"), "{body}");
        assert!(body.contains("v1/models meta.n_ctx"), "{body}");
        assert!(body.contains("architecture.input_modalities"), "{body}");
        assert!(body.contains("chat_template"), "{body}");
    }

    #[test]
    fn a_carried_answer_says_so_and_a_dead_endpoint_stays_visible() {
        // The case someone actually looks at, during an engine restart: both ages, and
        // the endpoint's evidence above the numbers rather than under them.
        let body = render(&hub(card()));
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
        let body = render(&hub(c));
        assert!(body.contains("not reported"), "{body}");
        assert!(body.contains("unknown"), "{body}");
    }

    #[test]
    fn an_empty_hub_says_the_probe_has_never_run() {
        // Distinguishable from "the fleet runs no models", which is what a bare page
        // would otherwise claim.
        let body = render(&Hub { generated_unix: 1000000600, cards: Vec::new() });
        assert!(body.contains("has not written a state file"), "{body}");
    }

    #[test]
    fn html_from_an_engine_is_escaped() {
        let mut c = card();
        c.name = "services2 <script>alert(1)</script>".to_string();
        let body = render(&hub(c));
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
        let body = render(&Hub { generated_unix: 1000000600, cards: vec![a, b] });
        assert!(body.contains("262,144"), "{body}");
        assert!(body.contains("131,072"), "{body}");
    }
}
