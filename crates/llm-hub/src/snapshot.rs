//! The hub's state: one probe pass, and the file that survives a restart.
//!
//! The state file is the point of this module, and it exists for one reason: a page
//! that re-asked on every request could only show what the engines say *right now*, and
//! a Strata engine mid-restart says it has no models. `common-rs/llm` already keeps "a
//! 200 with an empty list" apart from "an answer"; this is where the hub decides what to
//! do about it — carry the previous models, and say how old they are.
//!
//! Every fact in the file therefore rides with where it came from (the reader's source
//! strings) and when it was asked. `docs/pi-agent-models.md` is the record of what
//! happens when the age is left out: a stale number outlives the engine it describes and
//! reads as current truth — the same class of bug as the hand-written model list that
//! doc is about, one step over.
//!
//! ## The context memory, and the default it removes
//!
//! An engine lists only what it is running, so the row for a pack that is not resident has
//! no `meta.n_ctx` to join to — honestly, and `plan::join` says so as `state: "not
//! reported"`. But a *client* of that row has no third state: llama.cpp's ladder is
//! `meta.n_ctx`, then `max_model_len`, then `/props`, then **128000**, and pi's output
//! limit is a slice of whatever window it was handed — so an absent number is not an
//! absence downstream, it is a hard 128,000/16,384 pair, and pi's context compression then
//! summarises a 128K budget with a 16K reply. `docs/llm-hub.md` §8 measured the swap that
//! makes this daily: which rows carry a window is the card's, and it moves.
//!
//! So each card remembers the last window its engine *named* for each pack, with the pass
//! that measured it (`ContextMemory`), and `plan::join` serves that on a cold row with
//! `context_source` labelled `(last reported)` and `context_asked_unix` carrying the older
//! instant. AGENTS.md rule 31's two halves, in one struct: keep the last known value while
//! the socket is silent, and say which of the two you are serving. Nothing here is a new
//! source — the number left the engine as `meta.n_ctx` and never came from the flake, which
//! is what `common/llm-plans.nix`'s header forbids writing.

use common_json::array;
use common_json::emit;
use common_json::null;
use common_json::number_from_int;
use common_json::object;
use common_json::parse;
use common_json::string;
use common_json::string_array;
use common_json::Json;
use common_llm::probe;
use common_llm::Model;
use crate::endpoints::Endpoint;

#[derive(Debug, Clone)]
pub struct Card {
    /// The join key against the endpoint file and the previous state, and the label a
    /// person reads. Never a model id (see `endpoints::Endpoint::id`).
    pub id: String,
    pub name: String,
    pub note: String,
    pub base_url: String,
    /// The two URLs this card asked, verbatim, and each one's HTTP status. They are
    /// state and not a config lookup because they are what makes a number on this card
    /// checkable: address, path, answer. A card carrying only numbers cannot tell "the
    /// engine says 131072" apart from "we asked the wrong place".
    pub models_url: String,
    pub props_url: String,
    pub models_http: String,
    pub props_http: String,
    /// This card's last ask — the whole endpoint's failure when it had one: not the HTTP
    /// status (that is just above) but what the door or the engine actually said.
    pub error: Option<String>,
    pub asked_unix: u64,
    /// Set when the last ask could not be used and the models below are carried over.
    /// Absent means "these numbers are this ask's answer" — a different claim from
    /// "these numbers are what the engine said, once", and the page has to say both.
    pub kept_since_unix: Option<u64>,
    pub models: Vec<Model>,
    /// What this card's engine has most recently named as each pack's context window, and
    /// the pass that measured it — kept so a row whose pack is cold still carries the
    /// engine's own number rather than a client's documented default. See the header.
    pub context_memory: Vec<ContextMemory>,
    /// The same thing for the one other fact a cold row loses: whether the pack's template
    /// renders a thinking block. `/props` describes one loaded model, and a switchable card
    /// has at most one, so a menu row whose pack is cold used to fall through to pi's own
    /// default — "not reasoning" — on a pack that thinks. Remembered per pack, with the pass
    /// that measured it, and labelled `(last reported)` where it is served.
    pub reasoning_memory: Vec<ReasoningMemory>,
}

/// One pack's window as the engine last stated it, with its provenance and its date.
///
/// There is no `None` here: an entry exists only because a number was measured. A pack the
/// engine has never named simply has no entry, and its row keeps carrying nothing.
#[derive(Debug, Clone)]
pub struct ContextMemory {
    /// The pack id as the engine names it — the same key `plan::join` matches against.
    pub model: String,
    pub n_ctx: u64,
    /// The field the number came out of (`v1/models meta.n_ctx`, or `/props …` for the
    /// dialects that only state it there), copied from the model that carried it.
    pub source: String,
    /// The pass that measured it — never the pass that read it back.
    pub asked_unix: u64,
}

/// One pack's thinking fact as an engine last stated it, with its provenance and its date.
///
/// `reasoning` is a bool here rather than an `Option`: an entry exists only because an engine
/// said, and "no engine said" is the absence of an entry (the same three-valued rule
/// `plan::join` keeps, and the reason `false` is never invented).
#[derive(Debug, Clone)]
pub struct ReasoningMemory {
    /// The pack id as the engine names it — the key `plan::join` matches against.
    pub model: String,
    pub reasoning: bool,
    /// The field it came out of (`/props chat_template <think>`), copied verbatim.
    pub source: String,
    /// The pass that measured it — never the pass that read it back.
    pub asked_unix: u64,
}

#[derive(Debug)]
pub struct Hub {
    pub generated_unix: u64,
    pub cards: Vec<Card>,
}

// The two URLs come from the reader that asks them (`common-rs/llm`), not from here: it
// is the crate that knows `/v1/models` answers and `/v1/props` does not, and a second
// copy of that derivation is how a page ends up printing a source line for a request
// that never ran (AGENTS.md rule 2).
use common_llm::model_list_url;
use common_llm::props_url;

/// Probe every configured endpoint once.
///
/// This is where the hub decides what a page shows while an engine is down, and showing
/// nothing is wrong twice over: someone reading "no models" during a restart learns
/// something false about the fleet, and an empty page is indistinguishable from an empty
/// fleet.
pub fn probe_all(
    endpoints: &[Endpoint],
    previous: &[Card],
    curl: &str,
    timeout_s: u64,
    now: u64,
) -> Hub {
    let mut cards = Vec::new();
    for ep in endpoints.iter() {
        let r = probe(
            &ep.id,
            &model_list_url(&ep.base_url),
            &props_url(&ep.probe_root),
            curl,
            timeout_s,
        );
        let usable = r.usable();
        let old = previous.iter().find(|c| c.id == ep.id);
        let mut card = Card {
            id: r.endpoint_id.clone(),
            name: ep.name.clone(),
            note: ep.note.clone(),
            base_url: ep.base_url.clone(),
            models_url: r.models_url.clone(),
            props_url: r.props_url.clone(),
            models_http: r.models_http.clone(),
            props_http: r.props_http.clone(),
            error: r.error.clone(),
            asked_unix: now,
            kept_since_unix: None,
            models: r.models,
            context_memory: Vec::new(),
            reasoning_memory: Vec::new(),
        };
        if !usable {
            // Carry the previous answer for *this card only*: carrying the whole file
            // would hide which of the three engines is down, which is the fact an
            // operator needs.
            if let Some(old) = old {
                card.models = old.models.clone();
                card.kept_since_unix = Some(old.asked_unix);
            }
        }
        // Last, and after the carry decision: what is in `card.models` now *is* what the
        // engine said, so it is what gets remembered — with the instant of the pass that
        // actually measured it (`now`, or `old.asked_unix` for a carried list).
        //
        // Seeded from the previous card's *models* as well as its memory, because a deploy
        // restarts this service and the memory is in the file, not in the process: without
        // the seed every redeploy would empty it, and a row that went cold afterwards would
        // be blank until its pack happened to load again — which is the same 128,000 default
        // this memory exists to remove, one restart later. The previous list's numbers are the
        // engine's answers too, and they are dated by the pass that asked for them.
        let seeded = match old {
            Some(o) => remember(o.context_memory.clone(), &o.models, o.asked_unix),
            None => Vec::new(),
        };
        card.context_memory = remember(
            seeded,
            &card.models,
            if usable { now } else { old.map(|c| c.asked_unix).unwrap_or(now) },
        );
        // The reasoning memory is the same fold over the same list, one field over: a pack
        // that *said* replaces its entry, a pack that said nothing leaves the old one, and
        // the previous card's memory seeds it so a restart cannot blank a cold row.
        let seeded_reasoning = match old {
            Some(o) => remember_reasoning(o.reasoning_memory.clone(), &o.models, o.asked_unix),
            None => Vec::new(),
        };
        card.reasoning_memory = remember_reasoning(
            seeded_reasoning,
            &card.models,
            if usable { now } else { old.map(|c| c.asked_unix).unwrap_or(now) },
        );
        cards.push(card);
    }
    Hub { generated_unix: now, cards }
}

/// Fold this pass's measured windows into the memory, keeping what this pass did not say.
///
/// Two rules, and both are the difference between a remembered number and a stale one:
///
/// * a model that **named** a window replaces the entry, with `measured_unix` as its date;
/// * a model that named none leaves the previous entry alone. Absence is not a measurement:
///   the Ollama-dialect list has no `meta`, and treating "no `n_ctx` this time" as "no
///   window" would delete the one number a cold row can still carry.
///
/// `measured_unix` is the caller's, because only the caller knows whether `models` is this
/// pass's answer or the previous pass's list carried over.
pub fn remember_reasoning(
    mut memory: Vec<ReasoningMemory>,
    models: &[Model],
    measured_unix: u64,
) -> Vec<ReasoningMemory> {
    for m in models.iter() {
        if let Some(r) = m.reasoning {
            match memory.iter_mut().find(|e| e.model == m.id) {
                Some(e) => {
                    e.reasoning = r;
                    e.source = m.reasoning_source.clone();
                    e.asked_unix = measured_unix;
                }
                None => memory.push(ReasoningMemory {
                    model: m.id.clone(),
                    reasoning: r,
                    source: m.reasoning_source.clone(),
                    asked_unix: measured_unix,
                }),
            }
        }
    }
    memory
}

pub fn remember(mut memory: Vec<ContextMemory>, models: &[Model], measured_unix: u64) -> Vec<ContextMemory> {
    for m in models.iter() {
        if let Some(n) = m.context_window {
            match memory.iter_mut().find(|e| e.model == m.id) {
                Some(e) => {
                    e.n_ctx = n;
                    e.source = m.ctx_source.clone();
                    e.asked_unix = measured_unix;
                }
                None => memory.push(ContextMemory {
                    model: m.id.clone(),
                    n_ctx: n,
                    source: m.ctx_source.clone(),
                    asked_unix: measured_unix,
                }),
            }
        }
    }
    memory
}

// ── the state file ──────────────────────────────────────────────────────────────────

/// The whole hub, through `common_json`'s emitter.
///
/// A hand-written JSON string here would be the hand-copied-fact mistake one level
/// down: this file is read by machines (`curl /state`, gatus, a future digest) as well
/// as rendered, and a renderer and an emitter that drift produce a page and a feed that
/// disagree about what the fleet has.
pub fn to_json(hub: &Hub) -> String {
    let doc = object(vec![
        ("generatedUnix".to_string(), number_from_int(hub.generated_unix)),
        ("cards".to_string(), array(hub.cards.iter().map(card_json))),
    ]);
    emit(&doc, 1)
}

/// The oldest carried answer on the board, in whole seconds: the number that says how
/// far behind the page's oldest visible claim is. Cards with nothing carried do not
/// count — their `asked_unix` is this pass, and mixing it in would report "0 s" for a
/// fleet with one engine down and two up, which is the opposite of the sentence.
pub fn oldest_kept(cards: &[Card]) -> u64 {
    let mut oldest: Option<u64> = None;
    for c in cards.iter() {
        if let Some(k) = c.kept_since_unix {
            if oldest.is_none() || k < oldest.unwrap() {
                oldest = Some(k);
            }
        }
    }
    oldest.unwrap_or(0)
}

fn card_json(c: &Card) -> Json {
    // `keptSinceUnix` is null when the numbers are this ask's answer; a `0` there would
    // read as "kept since the epoch" to anything parsing it.
    let kept = match c.kept_since_unix {
        Some(v) => number_from_int(v),
        None => null(),
    };
    let err = match c.error {
        Some(ref v) => string(v.clone()),
        None => null(),
    };
    object(vec![
        ("id".to_string(), string(c.id.clone())),
        ("name".to_string(), string(c.name.clone())),
        ("note".to_string(), string(c.note.clone())),
        ("baseUrl".to_string(), string(c.base_url.clone())),
        ("modelsUrl".to_string(), string(c.models_url.clone())),
        ("propsUrl".to_string(), string(c.props_url.clone())),
        ("modelsHttp".to_string(), string(c.models_http.clone())),
        ("propsHttp".to_string(), string(c.props_http.clone())),
        ("askedUnix".to_string(), number_from_int(c.asked_unix)),
        ("keptSinceUnix".to_string(), kept),
        ("error".to_string(), err),
        ("models".to_string(), array(c.models.iter().map(model_json))),
        (
            "contextMemory".to_string(),
            array(c.context_memory.iter().map(memory_json)),
        ),
        (
            "reasoningMemory".to_string(),
            array(c.reasoning_memory.iter().map(reasoning_memory_json)),
        ),
    ])
}

/// One remembered window. Every field is mandatory on the way out, because an entry only
/// exists when a number was measured — so there is no three-valued case here to preserve.
fn memory_json(e: &ContextMemory) -> Json {
    object(vec![
        ("model".to_string(), string(e.model.clone())),
        ("nCtx".to_string(), number_from_int(e.n_ctx)),
        ("source".to_string(), string(e.source.clone())),
        ("askedUnix".to_string(), number_from_int(e.asked_unix)),
    ])
}

/// One remembered thinking fact. `reasoning` goes out as a bool because the entry exists
/// only when an engine said — there is no "maybe" to write.
fn reasoning_memory_json(e: &ReasoningMemory) -> Json {
    object(vec![
        ("model".to_string(), string(e.model.clone())),
        ("reasoning".to_string(), Json::Bool(e.reasoning)),
        ("source".to_string(), string(e.source.clone())),
        ("askedUnix".to_string(), number_from_int(e.asked_unix)),
    ])
}

fn model_json(m: &Model) -> Json {
    // Three-valued fields stay three-valued on the way out: `null` for unknown, never
    // `false`. An Ollama-style list has no `status`, so `loaded` is unknown there, and
    // writing `false` would claim an engine is not running on the evidence that it
    // failed to say.
    let ctx = match m.context_window {
        Some(v) => number_from_int(v),
        None => null(),
    };
    let reasoning = match m.reasoning {
        Some(v) => Json::Bool(v),
        None => null(),
    };
    let loaded = match m.loaded {
        Some(v) => Json::Bool(v),
        None => null(),
    };
    object(vec![
        ("id".to_string(), string(m.id.clone())),
        ("contextWindow".to_string(), ctx),
        ("contextSource".to_string(), string(m.ctx_source.clone())),
        ("input".to_string(), string_array(m.input.clone())),
        ("inputSource".to_string(), string(m.input_source.clone())),
        ("reasoning".to_string(), reasoning),
        ("reasoningSource".to_string(), string(m.reasoning_source.clone())),
        ("loaded".to_string(), loaded),
    ])
}

/// Read the state file back.
///
/// An unparseable file becomes "no previous answer" rather than a half-read list: a hub
/// that trusted a truncated file would carry its last rows as if they were measured and
/// show them without the age that makes the claim honest. The next probe rewrites the
/// file either way.
pub fn read_json(text: &str) -> Vec<Card> {
    let doc = match parse(text) {
        Ok(d) => d,
        Err(_) => return Vec::new(),
    };
    let rows = match doc.get("cards").and_then(|j| j.as_array()) {
        Some(r) => r.to_vec(),
        None => return Vec::new(),
    };
    rows.iter().map(card_of).collect()
}

fn card_of(row: &Json) -> Card {
    let kept = num_of(row, "keptSinceUnix");
    Card {
        id: text_of(row, "id"),
        name: text_of(row, "name"),
        note: text_of(row, "note"),
        base_url: text_of(row, "baseUrl"),
        models_url: text_of(row, "modelsUrl"),
        props_url: text_of(row, "propsUrl"),
        models_http: text_of(row, "modelsHttp"),
        props_http: text_of(row, "propsHttp"),
        error: opt_text_of(row, "error"),
        asked_unix: num_of(row, "askedUnix"),
        kept_since_unix: if kept > 0 { Some(kept) } else { None },
        models: models_of(row),
        context_memory: memory_of(row),
        reasoning_memory: reasoning_memory_of(row),
    }
}

fn reasoning_memory_of(row: &Json) -> Vec<ReasoningMemory> {
    let rows = match row.get("reasoningMemory").and_then(|j| j.as_array()) {
        Some(r) => r.to_vec(),
        None => return Vec::new(),
    };
    rows.iter()
        .filter_map(|m| {
            let model = text_of(m, "model");
            let reasoning = m.get("reasoning").and_then(|j| j.as_bool());
            match (model.is_empty(), reasoning) {
                (false, Some(r)) => Some(ReasoningMemory {
                    model,
                    reasoning: r,
                    source: text_of(m, "source"),
                    asked_unix: num_of(m, "askedUnix"),
                }),
                // A row with no id or no answer is a half-written file: drop it rather than
                // claim a pack does not think.
                _ => None,
            }
        })
        .collect()
}

/// The memory as written back, or empty for a file an older binary wrote — which is the
/// same safe direction as an unparseable file: nothing is invented, and the next pass that
/// sees the engine record it again.
fn memory_of(row: &Json) -> Vec<ContextMemory> {
    let rows = match row.get("contextMemory").and_then(|j| j.as_array()) {
        Some(r) => r.to_vec(),
        None => return Vec::new(),
    };
    rows.iter()
        .filter_map(|m| {
            let model = text_of(m, "model");
            let n_ctx = m.get("nCtx").and_then(|j| j.as_u64());
            match (model.is_empty(), n_ctx) {
                (false, Some(n)) => Some(ContextMemory {
                    model,
                    n_ctx: n,
                    source: text_of(m, "source"),
                    asked_unix: num_of(m, "askedUnix"),
                }),
                // An entry with no id or no number is a half-written row of a file, and a
                // half number is not a window: drop it rather than serve `0`.
                _ => None,
            }
        })
        .collect()
}

fn models_of(row: &Json) -> Vec<Model> {
    let rows = match row.get("models").and_then(|j| j.as_array()) {
        Some(r) => r.to_vec(),
        None => return Vec::new(),
    };
    rows.iter().map(model_of).collect()
}

fn model_of(m: &Json) -> Model {
    Model {
        id: text_of(m, "id"),
        context_window: m.get("contextWindow").and_then(|j| j.as_u64()),
        ctx_source: text_of(m, "contextSource"),
        input: text_list_of(m, "input"),
        input_source: text_of(m, "inputSource"),
        reasoning: m.get("reasoning").and_then(|j| j.as_bool()),
        reasoning_source: text_of(m, "reasoningSource"),
        loaded: m.get("loaded").and_then(|j| j.as_bool()),
    }
}

fn text_of(row: &Json, key: &str) -> String {
    row.get(key).and_then(|j| j.as_str()).unwrap_or("").to_string()
}

fn opt_text_of(row: &Json, key: &str) -> Option<String> {
    row.get(key).and_then(|j| j.as_str()).map(|s| s.to_string())
}

fn text_list_of(row: &Json, key: &str) -> Vec<String> {
    match row.get(key).and_then(|j| j.as_array()) {
        Some(a) => a.iter().map(|s| s.as_str().unwrap_or("").to_string()).collect(),
        None => Vec::new(),
    }
}

fn num_of(row: &Json, key: &str) -> u64 {
    row.get(key).and_then(|j| j.as_u64()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use common_json::parse;

    fn card() -> Card {
        Card {
            id: "strata".to_string(),
            name: "services2 — RTX 3060".to_string(),
            note: "CUDA 13, qwen3.8 iq1_m".to_string(),
            base_url: "https://strata-services2.int.leighhack.org/v1".to_string(),
            models_url: "https://strata-services2.int.leighhack.org/v1/models".to_string(),
            props_url: "https://strata-services2.int.leighhack.org/props".to_string(),
            models_http: "200".to_string(),
            props_http: "200".to_string(),
            error: None,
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
            context_memory: vec![ContextMemory {
                model: "qwen3.8-flash-next-coder-iq1m".to_string(),
                n_ctx: 262144,
                source: "v1/models meta.n_ctx".to_string(),
                asked_unix: 1000000000,
            }],
            reasoning_memory: vec![ReasoningMemory {
                model: "qwen3.8-flash-next-coder-iq1m".to_string(),
                reasoning: true,
                source: "/props chat_template <think>".to_string(),
                asked_unix: 1000000000,
            }],
        }
    }

    fn hub() -> Hub {
        Hub { generated_unix: 1000000600, cards: vec![card()] }
    }

    #[test]
    fn the_file_carries_when_it_was_asked_and_when_the_numbers_were_last_good() {
        // Two ages, both needed: one says how old the ask was, the other says the
        // numbers are older than that ask. A `keptSinceUnix` that is null or zero while
        // models are carried is the page claiming a live measurement it did not make.
        let doc = parse(&to_json(&hub())).expect("the emitter writes parseable JSON");
        let rows = doc.get("cards").and_then(|j| j.as_array()).expect("cards array").to_vec();
        let row = &rows[0];
        assert_eq!(row.get("askedUnix").and_then(|j| j.as_u64()), Some(1000000600));
        assert_eq!(row.get("keptSinceUnix").and_then(|j| j.as_u64()), Some(1000000000));
        let models = row.get("models").and_then(|j| j.as_array()).expect("models").to_vec();
        assert_eq!(models[0].get("contextWindow").and_then(|j| j.as_u64()), Some(262144));
        // And the number is never alone in the file either.
        assert_eq!(
            models[0].get("contextSource").and_then(|j| j.as_str()),
            Some("v1/models meta.n_ctx"),
        );
    }

    #[test]
    fn three_valued_fields_survive_the_round_trip() {
        // `loaded: null` from an Ollama-style list must come back as `None`, not
        // `false`: the state file is the only thing that lets a restart keep an honest
        // page, and a `false` here would accuse an engine that merely failed to say.
        let mut h = hub();
        h.cards[0].models[0].loaded = None;
        h.cards[0].models[0].reasoning = None;
        h.cards[0].models[0].context_window = None;
        let back = read_json(&to_json(&h));
        assert_eq!(back.len(), 1);
        let m = &back[0].models[0];
        assert_eq!(m.loaded, None);
        assert_eq!(m.reasoning, None);
        assert_eq!(m.context_window, None);
        assert_eq!(m.input, vec!["text".to_string(), "image".to_string()]);
        assert_eq!(back[0].kept_since_unix, Some(1000000000));
        assert_eq!(back[0].models_http, "200");
    }

    #[test]
    fn a_dead_ask_carries_the_previous_models_and_says_when_they_were_measured() {
        // `probe_all` is the only thing that decides this, and the page's honesty rests
        // on it: the fresh ask and its own failure must land beside the carried numbers
        // and *their* time, never beside a copy of the fresh one. Port 1 answers nothing,
        // which is the fault measured on this network — an engine restarted to load a
        // model answers 200 with an empty list, and the door answers 502.
        let mut old = card();
        old.asked_unix = 1000000000;
        old.kept_since_unix = None;
        let eps = vec![crate::endpoints::Endpoint {
            id: "strata".to_string(),
            name: "services2 — RTX 3060".to_string(),
            note: String::new(),
            base_url: "http://127.0.0.1:1/v1".to_string(),
            probe_root: "http://127.0.0.1:1".to_string(),
        }];
        let hub = probe_all(&eps, &[old], "curl", 1, 1000000600);
        let c = &hub.cards[0];
        assert_eq!(c.asked_unix, 1000000600, "the ask is stamped with this pass");
        assert_eq!(c.kept_since_unix, Some(1000000000), "the numbers keep the pass they came from");
        assert_eq!(c.models.len(), 1, "and are still on the card");
        assert_eq!(c.models[0].context_window, Some(262144));
        assert!(c.error.is_some(), "the failure is kept, not smoothed over: {:?}", c);

        // The other half: with nothing to carry, the card is empty *and* unlabelled as
        // a carry — which is how the page can tell "this engine has never answered" from
        // "this engine is down", two very different sentences about the fleet.
        let fresh = probe_all(&eps, &[], "curl", 1, 1000000600);
        assert!(fresh.cards[0].models.is_empty(), "{:?}", fresh.cards[0]);
        assert_eq!(fresh.cards[0].kept_since_unix, None);
    }

    #[test]
    fn a_redeploy_does_not_forget_what_the_previous_file_measured() {
        // The memory lives in the file, so a restart of this service starts it empty. Seeding
        // it from the previous card's models is what makes the fix survive a deploy: without
        // it, the first pass after every switch forgets every pack that is not resident at
        // that instant, and the next cold ask is back to a client's 128,000 default.
        let mut old = card();
        old.asked_unix = 1000000000;
        old.kept_since_unix = None;
        old.context_memory = Vec::new(); // a file written before this field existed
        let eps = vec![crate::endpoints::Endpoint {
            id: "strata".to_string(),
            name: "services2 — RTX 3060".to_string(),
            note: String::new(),
            base_url: "http://127.0.0.1:1/v1".to_string(),
            probe_root: "http://127.0.0.1:1".to_string(),
        }];
        // The engine now answers with nothing usable (a dead socket), so the previous models
        // are carried — and the seed is the only thing that can date them.
        let h = probe_all(&eps, &[old], "curl", 1, 1000000600);
        let m = &h.cards[0].context_memory;
        assert_eq!(m.len(), 1, "the previous file's measurement survives the restart");
        assert_eq!(m[0].n_ctx, 262144);
        assert_eq!(m[0].asked_unix, 1000000000);
    }

    #[test]
    fn the_reasoning_memory_survives_a_restart_and_is_not_emptied_by_a_redeploy() {
        // Same rule as the window: a deploy restarts the service, so the memory has to come out
        // of the file and out of the previous pass's *models* — otherwise a pack that went cold
        // after every deploy would be blank until it happened to load again.
        let row = emit(&card_json(&card()), 0);
        let back = card_of(&parse(&row).unwrap());
        assert_eq!(back.reasoning_memory.len(), 1);
        assert!(back.reasoning_memory[0].reasoning);
        assert_eq!(back.reasoning_memory[0].source, "/props chat_template <think>");
        assert_eq!(back.reasoning_memory[0].asked_unix, 1000000000);
    }

    #[test]
    fn an_unparseable_state_file_is_no_previous_answer() {
        // The safe direction for a half-read file: the probe rewrites it moments later,
        // so what a corrupt read must not do is invent a carried answer to display.
        assert!(read_json("{\"cards\":[{").is_empty());
        assert!(read_json("").is_empty());
    }

    #[test]
    fn a_pack_that_named_no_window_does_not_erase_the_number_it_named_before() {
        // The Ollama-style list has no `meta`, and a dialect that stops saying is not an
        // engine that stopped having. Deleting the entry here is what puts a client's
        // documented 128,000 back on the row.
        let mem = vec![ContextMemory {
            model: "p".to_string(),
            n_ctx: 262144,
            source: "v1/models meta.n_ctx".to_string(),
            asked_unix: 1000,
        }];
        let mute = Model {
            id: "p".to_string(),
            context_window: None,
            ctx_source: String::new(),
            input: vec![],
            input_source: String::new(),
            reasoning: None,
            reasoning_source: String::new(),
            loaded: Some(true),
        };
        let out = remember(mem, &[mute], 2000);
        assert_eq!(out[0].n_ctx, 262144, "absence is not a measurement");
        assert_eq!(out[0].asked_unix, 1000, "and keeps the instant it really has");
    }

    #[test]
    fn a_remembered_window_is_written_and_read_back_with_its_date_and_source() {
        // The date is the claim: "this engine named this number, on that pass". A memory
        // that round-trips with `askedUnix` reset to this pass would present an old
        // measurement as a fresh one — the failure `docs/pi-agent-models.md` is about.
        let back = read_json(&to_json(&hub()));
        assert_eq!(back[0].context_memory.len(), 1);
        assert_eq!(back[0].context_memory[0].n_ctx, 262144);
        assert_eq!(back[0].context_memory[0].source, "v1/models meta.n_ctx");
        assert_eq!(back[0].context_memory[0].asked_unix, 1000000000);
    }

    #[test]
    fn a_card_that_never_answered_has_no_memory_to_serve() {
        // Nothing measured, so nothing remembered — the row stays blank rather than
        // inheriting another card's number, which is the same one-number-per-row rule
        // `/props` is refused for (§1).
        let eps = vec![crate::endpoints::Endpoint {
            id: "strata".to_string(),
            name: "services2 — RTX 3060".to_string(),
            note: String::new(),
            base_url: "http://127.0.0.1:1/v1".to_string(),
            probe_root: "http://127.0.0.1:1".to_string(),
        }];
        let fresh = probe_all(&eps, &[], "curl", 1, 1000000600);
        assert!(fresh.cards[0].context_memory.is_empty(), "{:?}", fresh.cards[0]);
    }

    #[test]
    fn a_carried_ask_remembers_the_number_with_the_pass_it_came_from() {
        // A dead ask copies the previous card's models onto this one; stamping those with
        // *this* pass's `now` would date a remembered number as if it had just been
        // measured, which is the exact lie `keptSinceUnix` exists to prevent.
        let mut old = card();
        old.asked_unix = 1000000000;
        old.kept_since_unix = None;
        old.context_memory = Vec::new(); // a state file from before this field existed
        let eps = vec![crate::endpoints::Endpoint {
            id: "strata".to_string(),
            name: "services2 — RTX 3060".to_string(),
            note: String::new(),
            base_url: "http://127.0.0.1:1/v1".to_string(),
            probe_root: "http://127.0.0.1:1".to_string(),
        }];
        let hub = probe_all(&eps, &[old], "curl", 1, 1000000600);
        let m = &hub.cards[0].context_memory;
        assert_eq!(m.len(), 1, "the carried list's number is still remembered");
        assert_eq!(m[0].n_ctx, 262144);
        assert_eq!(m[0].asked_unix, 1000000000, "...with the instant that measured it");
    }
}
