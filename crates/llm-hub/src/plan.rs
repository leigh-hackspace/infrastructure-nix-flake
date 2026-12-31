//! The menu: the plan table joined to what the engines said, and rendered twice — as
//! `crate::Row`s for the router's own request path, and as the model list every client that
//! dials `llm.int.leighhack.org/v1` reads (`items`).
//!
//! This module makes no decisions and holds no policy — see `common/llm-plans.nix`'s
//! header for why that is the requirement rather than a preference. It answers exactly one
//! question: *for each row the fleet offers, what is the most recent thing we know about
//! it?*
//!
//! ## The join is outer, in both directions, and that is the whole design
//!
//! An inner join would be wrong in both of the ways that matter:
//!
//! * **Declared, not reported.** A pack the box can load but is not running — or one whose
//!   engine renamed itself on a bump, so the join silently *misses*. Dropping the row would
//!   delete a real capability from the menu because of a naming change on a box, which is
//!   the class of false statement `docs/pi-agent-models.md` exists to stop. So the row
//!   stays, with `state: "not reported"`, and the declared cost is still printed: it is
//!   still servable.
//! * **Reported, not declared.** Something is loaded that no plan row names — a box's
//!   displaced `llama-server`, an engine someone started by hand. It is listed as
//!   `unplanned` so the menu cannot *under*-report what the fleet can answer. Routing to it
//!   is refused, because serving it needs the command line and the cost only the box's own
//!   pack file has.
//!
//! Every field keeps the three-value rule the rest of this crate uses (`page.rs`,
//! `snapshot.rs`): not-reported is neither `false` nor zero, and every number rides with the
//! instant it was asked.
//!
//! ## A cold row's window is the engine's, remembered — never the flake's
//!
//! A row whose pack is not resident is on the menu (`state: "not reported"`, still
//! servable) but its engine lists only what it runs, so the live join has no `meta.n_ctx`
//! for it. A client reading that absence does not see "unknown": llama.cpp's ladder ends
//! in a documented **128000**, and an output limit computed from that window is 16,384 —
//! which is how a 262,144-token card ends up with a context compression that must summarise
//! a whole session inside 16K (`docs/pi-agent-models.md`, `docs/llm-hub.md` §8's read-back
//! of the same card swapping which row carries what).
//!
//! So the cold half of the join reads `Card::context_memory` — the last window that
//! engine named for that pack, with its source and its instant — and labels it:
//! `context_source` gains `(last reported)` and `context_asked_unix` carries the older
//! pass, while `state`/`status`/`asked_unix` keep describing this pass. Rule 31's
//! "keep the last known value and say which of the two you are serving", and the only
//! number on this row still comes from an engine: `common/llm-plans.nix`'s header forbids
//! writing a context window into the menu, and this file holds none.

use crate::snapshot::Card;
use common_llm::Speed;
use crate::snapshot::ContextMemory;
use crate::snapshot::ReasoningMemory;
use common_json::Json;
use common_json::boolean;
use common_json::null;
use common_json::number_from_f64;
use common_json::number_from_int;
use common_json::object;
use common_json::string;
use common_json::string_array;

/// One row of the plan table, as the rendered JSON declares it.
#[derive(Clone, Debug)]
pub struct Combo {
    /// The qualified menu id: `<box>/<pack>`. Generated from the two halves by the flake,
    /// and the only form this endpoint accepts as unambiguous.
    pub key: String,
    pub box_id: String,
    /// Which card this row joins, when one box answers on more than one endpoint.
    ///
    /// Empty means "the card is the box", which is every row that predates the field: a
    /// box ran one engine, so `common/llm-hub-endpoints.nix` keyed its cards by box id.
    /// services2 broke that on 2026-12-08 by running Magnitude beside the strata
    /// controller — two engines, one card, two names — so a row states which card its
    /// facts live on, and the *switching* half (`addr`, `box_id`) still names the box.
    pub card: String,
    /// The address to dial for this box. Shipped in the file rather than derived from
    /// `box_id`, because `box_id` is a *label* and the router must not be in the business of
    /// resolving labels: `common/hosts.nix` is the address table, and the recipe that deploys
    /// anything reads the address out of it for the same reason.
    pub addr: String,
    pub pack: String,
    /// Whether the plan declares this row as abliterated. The home page shows a badge.
    pub abliterated: bool,
    /// The name the engine calls this model, when it is not the pack id — the second join
    /// key, and the reason it exists rather than being folded into `pack`: a pack id is the
    /// *box's* name for a row (it must not contain `/`, or the qualified `<box>/<pack>` id
    /// stops splitting unambiguously), while an engine is free to name its models whatever
    /// it likes, and Magnitude names one after the GGUF it read
    /// (`hf:<owner>/<repo>/<path>.gguf`). Empty means "the pack id is the name", which is
    /// every row that predates this field.
    ///
    /// It is a join key and never a claim about what is loaded: a row whose value does not
    /// match the engine's list shows as `absent`, in the menu, on the next pass.
    pub model_id: String,
    pub title: String,
    pub note: String,
    /// The front-door name to dial for this box. Never an address, because the door's row
    /// is what injects the engine key.
    pub via: String,
    pub switchable: bool,
    /// Advisory, for the human choosing: milliseconds to cold-load. **Never** used to
    /// choose.
    pub load_ms: u64,
    /// Declared, and declared on purpose: no engine here reports a parameter count, so the
    /// size of a model is one of the facts `common/llm-plans.nix`'s header allows this file
    /// to carry — a thing a running process cannot answer. Free text, e.g. "180B params,
    /// 61.9 GiB of pack at 2-bit".
    pub params: String,
    /// Declared estimate of this row's throughput, with the doc that measured it. The page
    /// prints it beside the engine's own measurement of the last turn it served, and the
    /// two are distinguishable because one names a document and the other names a field.
    pub speed: String,
    pub speed_source: String,
}

/// One menu row, after the join. The declared half is always present; the measured half is
/// `None` until an engine answers, and the distinction survives to the API.
#[derive(Clone, Debug)]
pub struct Row {
    pub combo: Combo,
    /// `loaded` — the box reports this pack's engine running now.
    /// `last-loaded` — the box says it last ran this pack (`llm-node`'s own record).
    /// `not-reported` — declared here, and the engine did not name it on the last pass.
    /// `absent` — the box did not answer at all, or is not a switchable node.
    pub state: String,
    pub context_window: Option<u64>,
    pub context_source: String,
    /// The pass that measured `context_window`, when it was **not** this one: `Some` only
    /// for a window read out of the card's memory (`context_source` says so too), `None`
    /// when `asked_unix` below is already its instant. Absent from the API when `None`, so
    /// a live number cannot be misread as two different dates.
    pub context_asked_unix: Option<u64>,
    pub input: Vec<String>,
    /// Whether an engine said this pack's chat template renders a thinking block, and the
    /// field it came out of (`/props chat_template <think>` measured on the card). `None` is
    /// *no engine said*, which is not "does not think": pi's own default is "not reasoning", so
    /// a `false` invented here would turn four thinking models off silently.
    pub reasoning: Option<bool>,
    pub reasoning_source: String,
    /// The instant the *measured* half was asked; `None` when there is no measured half.
    pub asked_unix: Option<u64>,
    /// What the box itself said, verbatim from its controller: `loaded`, `idle`, `dead`.
    /// `None` = we have never asked it, which is not the same as `idle`.
    pub node_state: Option<String>,
    /// The engine's own measurement of the last turn this card served, asked on the same
    /// pass as the model list (`GET /metrics`). `None` is not zero: it means the engine has
    /// served nothing since the switch, or does not answer that route at all — and the
    /// row still carries the declared estimate above, which is why the page prints both.
    pub live_speed: Option<Speed>,
    /// The pass that asked for `live_speed` — the card's own `asked_unix`, not the turn's
    /// `measured_unix`, so a page can say "asked 5 min ago, measured at the turn itself".
    pub live_speed_asked_unix: Option<u64>,
}

pub fn load(path: &str) -> Result<Vec<Combo>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e} (rendered by the flake)"))?;
    let doc = common_json::parse(&text).map_err(|e| format!("{path}: {e}"))?;
    let rows = doc
        .get("combos")
        .and_then(|j| j.as_array())
        .ok_or_else(|| format!("{path}: no `combos` array"))?
        .to_vec();
    let mut out = Vec::new();
    for r in rows.iter() {
        let c = combo_of(r);
        // A row with no box or no pack cannot be joined, so it could never be served;
        // skipping it is the same reading `endpoints::load` applies to a row with no URL.
        if !c.key.is_empty() && !c.box_id.is_empty() && !c.pack.is_empty() {
            out.push(c);
        }
    }
    Ok(out)
}

fn s(row: &Json, k: &str) -> String {
    row.get(k).and_then(|j| j.as_str()).unwrap_or("").to_string()
}

fn combo_of(r: &Json) -> Combo {
    Combo {
        key: s(r, "key"),
        box_id: s(r, "box"),
        card: s(r, "card"),
        // A row with no address falls back to its label rather than dialling an empty host:
        // the fallback is visible in the error text, and an empty address is a connection
        // attempt to nothing.
        addr: {
            let a = s(r, "addr");
            if a.is_empty() {
                s(r, "box")
            } else {
                a
            }
        },
        pack: s(r, "pack"),
        abliterated: r.get("abliterated").and_then(|j| j.as_bool()).unwrap_or(false),
        model_id: s(r, "modelId"),
        title: s(r, "title"),
        note: s(r, "note"),
        via: s(r, "via"),
        switchable: r.get("switchable").and_then(|j| j.as_bool()).unwrap_or(false),
        load_ms: r.get("loadMs").and_then(|j| j.as_u64()).unwrap_or(0),
        params: s(r, "params"),
        speed: s(r, "speed"),
        speed_source: s(r, "speedSource"),
    }
}

/// The join, in plan order. `cards` is the last probe pass; a box with no card is a box
/// that is not being probed, which is stated as `absent` rather than as "no models".
pub fn join(plans: &[Combo], cards: &[Card]) -> Vec<Row> {
    plans
        .iter()
        .map(|c| {
            let card_id = if c.card.is_empty() { &c.box_id } else { &c.card };
            let card = cards.iter().find(|k| k.id == *card_id);
            // The join key against an engine's own name is the pack id: the module that
            // starts an engine names it with the pack id it serves, so the two tables meet
            // without either one holding a model id (`common/llm-plans.nix`'s header).
            // Two names for one model, joined by the first that is set: the pack id is the
            // box's, and `modelId` is the engine's when it names models by file path. The
            // memory lookups below use the same key, or a cold row would remember under one
            // name and be asked for under the other.
            let engine_id = if c.model_id.is_empty() { &c.pack } else { &c.model_id };
            let model = card.and_then(|k| k.models.iter().find(|m| m.id == *engine_id));
            // Thinking is a per-row fact here for the same reason the window is: the engine
            // said it about the model it is running, and this socket answers rows whose engines
            // are not running. `Row.reasoning` is therefore `None` for a row nothing reported,
            // and `item` leaves the field out rather than writing `false`.
            // Live if the pack is on the card, remembered if it is cold — the same two
            // halves the context window has, for the same reason: `/props` describes one
            // loaded model, so a menu row whose pack is not resident used to arrive at pi as
            // "no engine said", and pi's default for that is "not reasoning" on a pack that
            // thinks. Cold, the label says so and the instant is the older pass.
            let (reasoning, reasoning_source) = match model {
                Some(m) => (m.reasoning, m.reasoning_source.clone()),
                None => {
                    let mem: Option<&ReasoningMemory> = card.and_then(|k| {
                        k.reasoning_memory.iter().find(|e| e.model == *engine_id)
                    });
                    (
                        mem.map(|e| e.reasoning),
                        // `(last reported)` for the same reason `context_source` carries it:
                        // this pass did not measure it, and the row's `asked_unix` says so.
                        mem.map(|e| format!("{} (last reported)", e.source))
                            .unwrap_or_default(),
                    )
                }
            };
            let (state, context_window, context_source, context_asked_unix, input) = match model {
                Some(m) => (
                    match m.loaded {
                        // `loaded: None` is the Ollama dialect not saying, which is not a
                        // "no". It still answers, so the row is servable.
                        Some(true) => "loaded",
                        Some(false) => "not loaded now",
                        None => "answers",
                    }
                    .to_string(),
                    m.context_window,
                    m.ctx_source.clone(),
                    None,
                    m.input.clone(),
                ),
                None => {
                    // Cold: the engine's own last number for this pack, dated and labelled,
                    // or nothing at all if it has never named one.
                    let mem: Option<&ContextMemory> =
                        card.and_then(|k| k.context_memory.iter().find(|e| e.model == *engine_id));
                    (
                        "not reported".to_string(),
                        mem.map(|e| e.n_ctx),
                        // Labelled, because "`v1/models meta.n_ctx`" alone would claim this
                        // pass measured it — and the row's `asked_unix` says it did not.
                        mem.map(|e| format!("{} (last reported)", e.source))
                            .unwrap_or_default(),
                        mem.map(|e| e.asked_unix),
                        Vec::new(),
                    )
                }
            };
            Row {
                combo: c.clone(),
                state: if card.is_none() && model.is_none() {
                    "absent".to_string()
                } else {
                    state
                },
                context_window,
                context_source,
                context_asked_unix,
                input,
                reasoning,
                reasoning_source,
                asked_unix: card.map(|k| k.asked_unix),
                node_state: None,
                // The card's measurement belongs to the pack that is *on the card*. Two rows can
                // share one card (services2's Q2_0 and Balanced are the same 3060, one port, one
                // engine at a time), so handing a cold row the card's rate would credit it with
                // a turn it never served — the same class of error as a window carried from a
                // different pack, which is why `context_window` is looked up per engine id.
                live_speed: if model.is_some() {
                    card.and_then(|k| k.speed.clone())
                } else {
                    None
                },
                live_speed_asked_unix: if model.is_some() {
                    card.map(|k| k.asked_unix)
                } else {
                    None
                },
            }
        })
        .collect()
}

/// What the engines reported that no plan row names. Listed, never routed to: see the
/// module header for why under-reporting is the worse error.
pub fn unplanned(plans: &[Combo], cards: &[Card]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for card in cards.iter() {
        for m in card.models.iter() {
            // The same two resolutions `join` makes, or a planned row is also listed as
            // unplanned: the card a row joins (not always its box) and the engine's name for
            // the model (not always its pack id). Measured 2026-12-08, the first Magnitude
            // deploy: `/v1/models` carried `services2/qwen4-35b-a3b-nvfp4` *and*
            // `services2-magnitude/hf:magnitudedev/…`, and pi offered both.
            if !plans.iter().any(|c| {
                let card_id = if c.card.is_empty() { &c.box_id } else { &c.card };
                let engine_id = if c.model_id.is_empty() { &c.pack } else { &c.model_id };
                card_id == &card.id && engine_id == &m.id
            }) {
                out.push((card.id.clone(), m.id.clone()));
            }
        }
    }
    out
}

/// The menu as the dialect every client that asks an endpoint "what can I dial" reads —
/// `GET /v1/models` and `GET /models`, one shape, `data[]` items carrying `meta.n_ctx`,
/// `architecture.input_modalities` and `status.value`.
///
/// ## Why the dialect names
///
/// The hub used to answer its own names (`context_window`, `input`, `state`) and nothing
/// but the page could read them: `common-rs/llm`'s `models_from` walks `meta.n_ctx`,
/// `architecture.input_modalities` and `status.value`, so a consumer pointed at
/// `llm.int.leighhack.org/v1` got four ids and **no context window at all** — and the
/// fallback for a missing one is a documented default, not a refusal. The four numbers
/// this endpoint publishes are already measured, per row, with their source (`join`
/// copies them out of `Model.context_window`/`ctx_source`), so the fix is a rename of
/// the keys, not a new fact: `meta.n_ctx` is where llama.cpp puts a *per-model* window
/// (`docs/llm-hub.md` §1 measured 262144 and 131072 for one id on two cards), and
/// pi-llama-cpp's own context ladder is `meta.n_ctx`, then `max_model_len`, then
/// `/props`.
///
/// ## Why `/props` stays refused, and is not answered per model either
///
/// `/props` describes **one loaded model** — `model_alias` names which, and
/// `default_generation_settings.n_ctx` is that one's window. This endpoint serves the menu's
/// rows over several boxes with several windows and at most one resident on any one card, so
/// one body cannot carry the menu, and the reader's one-direction rule (`apply_props` fills
/// every row the list left blank and never overwrites one it filled) would turn that single
/// number into a claim for every row labelled `/props default_generation_settings.n_ctx` — the
/// one fact §1 exists to keep apart, collapsed silently, with provenance naming the wrong
/// engine. llama.cpp's
/// own router server meets the same point the same way: it puts the per-model numbers in
/// the list and refuses a GET that names no model. A refusal here is therefore the honest
/// answer, and its body says where the numbers are rather than pretending the route is
/// missing.
///
/// ## What the hub's own fields are for, next to the dialect's
///
/// `context_source` and `asked_unix` are the provenance a llama.cpp server has nowhere to
/// put a number — the hub's numbers are *other* processes' answers, read on a timer — and
/// `state` is finer than llama's five-status vocabulary (`not reported` is "this engine
/// named it not", which is not `unloaded`'s claim about a model file). A duplicated fact is
/// not carried twice: `context_window` and `input` are *replaced* by the dialect's names
/// below, so one number has one home.
/// Does the request ask for a stream? This is OpenAI's own `"stream": true` field, and it
/// chooses only *which answer mechanism runs*: a request that does not ask keeps the whole-body
/// route it always had, and one that does gets a hub that flushes as the engine sends. What is
/// actually relayed as a stream is decided by the **engine's** `content-type` (`route::pump`),
/// not here: this field is a request for a shape and the content type is the proof of what was
/// served, and a hub that decided from the request alone would be asserting a framing for a
/// body it has not seen yet.
pub fn stream_requested(body: &str) -> bool {
    match common_json::parse(body) {
        Err(_) => {
            return false;
        }
        Ok(doc) => doc.get("stream").and_then(|j| j.as_bool()).unwrap_or(false),
    }
}

pub fn items(rows: &[Row], unplanned: &[(String, String)]) -> Vec<Json> {
    let listed: Vec<Json> = rows.iter().map(item).collect();
    // The unplanned half of the outer join (a model an engine answers that no row names):
    // listed under the same qualified-id convention, with no window and no route, so the
    // menu cannot under-report the fleet and cannot be dialled for it.
    let stray: Vec<Json> = unplanned.iter().map(|pair| unplanned_item(pair.0.as_str(), pair.1.as_str())).collect();
    let mut all: Vec<Json> = listed;
    all.extend(stray);
    all
}

/// One menu row, in the dialect's names.
fn item(r: &Row) -> Json {
    let mut pairs: Vec<(String, Json)> = Vec::new();
    pairs.push(("id".to_string(), string(&r.combo.key)));
    pairs.push(("object".to_string(), string("model")));
    pairs.push(("owned_by".to_string(), string(&r.combo.box_id)));
    pairs.push(("abliterated".to_string(), boolean(r.combo.abliterated)));
    pairs.push(("title".to_string(), string(&r.combo.title)));
    pairs.push(("note".to_string(), string(&r.combo.note)));
    // Size and expected throughput, so a client choosing a row does not have to read the
    // page to compare two cards. The estimate is declared in `common/llm-plans.nix` (no
    // engine reports a parameter count, and the file's header says which fields are
    // declared for exactly that reason); the measured half is the engine's own `/metrics`
    // report of the last turn it served, on the same pass as the model list.
    if !r.combo.params.is_empty() {
        pairs.push(("params".to_string(), string(&r.combo.params)));
    }
    if !r.combo.speed.is_empty() {
        pairs.push(("speed_estimate".to_string(), string(&r.combo.speed)));
        pairs.push(
            (
                "speed_estimate_source".to_string(),
                string(if r.combo.speed_source.is_empty() { "declared in common/llm-plans.nix" } else { r.combo.speed_source.as_str() }),
            ),
        );
    }
    if let Some(sp) = &r.live_speed {
        pairs.push(
            (
                "speed_measured".to_string(),
                object(vec![
                    (
                        "decode_tok_s".to_string(),
                        match sp.decode_tok_s {
                            Some(v) => number_from_f64(v),
                            None => null(),
                        },
                    ),
                    (
                        "prefill_tok_s".to_string(),
                        match sp.prefill_tok_s {
                            Some(v) => number_from_f64(v),
                            None => null(),
                        },
                    ),
                    ("prompt_tokens".to_string(), number_from_int(sp.prompt_tokens.unwrap_or(0))),
                    (
                        "prompt_read".to_string(),
                        match sp.prompt_read {
                            Some(v) => number_from_int(v),
                            None => null(),
                        },
                    ),
                    (
                        "reused".to_string(),
                        match sp.reused {
                            Some(v) => number_from_int(v),
                            None => null(),
                        },
                    ),
                    ("output_tokens".to_string(), number_from_int(sp.output_tokens.unwrap_or(0))),
                    (
                        "duration_s".to_string(),
                        match sp.duration_s {
                            Some(v) => number_from_f64(v),
                            None => null(),
                        },
                    ),
                    ("source".to_string(), string(&sp.source)),
                    ("measured_unix".to_string(), number_from_int(sp.measured_unix)),
                    (
                        "asked_unix".to_string(),
                        match r.live_speed_asked_unix {
                            Some(v) => number_from_int(v),
                            None => null(),
                        },
                    ),
                ]),
            ),
        );
    }
    // The dialect's window: absent when nothing reported one, never zero and never the
    // previous ask presented as this one's number (`asked_unix` below is what separates the
    // two).
    if let Some(n) = r.context_window {
        pairs.push(
            ("meta".to_string(), object(vec![("n_ctx".to_string(), number_from_int(n))])),
        );
        pairs.push(
            (
                "context_source".to_string(),
                string(
                    if r.context_source.is_empty() { "not reported" } else { r.context_source.as_str() },
                ),
            ),
        );
        // The instant the *window* was measured, when that is not this pass. Absent rather
        // than a copy of `asked_unix`, so a reader cannot mistake "never measured" for a
        // date, and a fresh number has one date, not two.
        if let Some(t) = r.context_asked_unix {
            pairs.push(
                ("context_asked_unix".to_string(), number_from_int(t)),
            );
        }
    }
    // The modalities, only when an engine said them; an empty list here would read as
    // "text only", which is a claim about the model rather than an absence of evidence.
    if !r.input.is_empty() {
        let caps: Vec<String> = r.input.iter().map(|s| s.to_string()).collect();
        pairs.push(
            ("architecture".to_string(), object(vec![("input_modalities".to_string(), string_array(caps))])),
        );
    }
    // Whether the models here think, and the field that said so. This is the one piece of
    // §1's per-engine evidence that `GET /props` cannot carry to a client of *this* socket —
    // that endpoint states one loaded model's settings and this socket answers several rows
    // whose engines are not running — so pi's reader (`common-rs/llm::models_from`) reads it
    // here instead, and `docs/pi-agent-models.md`'s `reasoning` ladder loses its `/props`
    // rung rather than its answer. Absent when nothing said, never `false`.
    if let Some(thinks) = r.reasoning {
        pairs.push(("reasoning".to_string(), boolean(thinks)));
        pairs.push(
            (
                "reasoning_source".to_string(),
                string(if r.reasoning_source.is_empty() { "not reported" } else { r.reasoning_source.as_str() }),
            ),
        );
    }
    if let Some(s) = status_of(r) {
        pairs.push(
            ("status".to_string(), object(vec![("value".to_string(), string(s))])),
        );
    }
    pairs.push(("state".to_string(), string(&r.state)));
    pairs.push(("switchable".to_string(), boolean(r.combo.switchable)));
    pairs.push(("load_ms".to_string(), number_from_int(r.combo.load_ms)));
    pairs.push(("box_state".to_string(), box_state(r)));
    pairs.push(("asked_unix".to_string(), asked_unix(r)));
    object(pairs)
}

/// A model an engine answered that no plan row names: listed, qualified, not routable, and
/// deliberately carrying no `meta` — the row that would carry its window is the row that does
/// not exist, and a number here would be read as a routable offer by a client that only reads
/// `meta.n_ctx`.
fn unplanned_item(box_name: &str, model: &str) -> Json {
    object(vec![
        ("id".to_string(), string(format!("{box_name}/{model}"))),
        ("object".to_string(), string("model")),
        ("owned_by".to_string(), string(box_name)),
        ("state".to_string(), string("unplanned — offered by no row, not routable")),
        ("switchable".to_string(), boolean(false)),
    ])
}

/// The hub's join state in llama.cpp's status vocabulary — or nothing, when the hub has no
/// evidence for any of the five.
///
/// `loaded` and `unloaded` are kept, `loading` and `sleeping` are not invented (the hub has
/// no engine-side progress to report, and a pack being *started* is not a pack being *loaded*
/// — `docs/llm-hub.md` §8's 55 s rule), and `failed` is not used because a box that did not
/// answer is not a model that failed to load. `answers` (the dialect has no status field)
/// and `absent` (the card never answered) therefore carry no `status` at all, which is the
/// three-valued rule the rest of the crate uses: not-said is not `unloaded`.
///
/// `not reported` **is** mapped: the card answered and did not name the pack, which is
/// precisely llama's `unloaded` for that server, and is the state a client should be able to
/// ask to have loaded.
fn status_of(r: &Row) -> Option<String> {
    match r.state.as_str() {
        "loaded" => Some("loaded".to_string()),
        "last-loaded" => Some("unloaded".to_string()),
        "not loaded now" => Some("unloaded".to_string()),
        "not reported" => Some("unloaded".to_string()),
        _ => None,
    }
}

/// The box's controller's own word for this row, or the sentence for never having asked.
fn box_state(r: &Row) -> Json {
    match r.node_state.as_deref() {
        Some(s) => string(s),
        None => string("not asked"),
    }
}

/// The instant the measured half was asked; `null` when there is no measured half.
fn asked_unix(r: &Row) -> Json {
    match r.asked_unix {
        Some(n) => number_from_int(n),
        None => null(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::Card;
    use common_llm::Model;

    fn combo(key: &str, box_id: &str, pack: &str) -> Combo {
        Combo {
            key: key.into(),
            box_id: box_id.into(),
            card: String::new(),
            addr: format!("10.0.0.{}", box_id.len()),
            pack: pack.into(),
            abliterated: false,
            model_id: String::new(),
            title: key.into(),
            note: String::new(),
            via: "x.int.leighhack.org".into(),
            switchable: true,
            load_ms: 1000,
            params: String::new(),
            speed: String::new(),
            speed_source: String::new(),
        }
    }

    fn model(id: &str, ctx: Option<u64>, loaded: Option<bool>) -> Model {
        Model {
            id: id.into(),
            context_window: ctx,
            ctx_source: "v1/models meta.n_ctx".into(),
            input: vec!["text".into()],
            input_source: "v1/models architecture.input_modalities".into(),
            reasoning: None,
            reasoning_source: String::new(),
            loaded,
        }
    }

    fn card(id: &str, models: Vec<Model>) -> Card {
        Card {
            id: id.into(),
            name: id.into(),
            note: String::new(),
            base_url: "https://x/v1".into(),
            models_url: "https://x/v1/models".into(),
            props_url: "https://x/props".into(),
            models_http: "200".into(),
            props_http: "200".into(),
            metrics_url: "https://x.int/metrics".to_string(),
            metrics_http: "200".to_string(),
            speed: None,
            error: None,
            asked_unix: 1000,
            kept_since_unix: None,
            models,
            context_memory: Vec::new(),
            reasoning_memory: Vec::new(),
        }
    }

    /// A card whose engine named `ctx` for `pack` on `asked`, and has not named one since.
    fn card_with_memory(id: &str, pack: &str, ctx: u64, asked: u64) -> Card {
        let mut c = card(id, Vec::new());
        c.context_memory = vec![ContextMemory {
            model: pack.into(),
            n_ctx: ctx,
            source: "v1/models meta.n_ctx".into(),
            asked_unix: asked,
        }];
        c
    }

    #[test]
    fn a_row_the_engine_did_not_report_stays_on_the_menu_with_its_cost() {
        // The pack is declared and cold-loadable; the engine simply is not running it. An
        // inner join would delete the row, and the menu would then claim the fleet cannot
        // do something it can do in two seconds.
        let plans = vec![combo("b2/i", "b2", "inkling"), combo("b2/q", "b2", "qwen")];
        let cards = vec![card("b2", vec![model("qwen", Some(262144), Some(true))])];
        let rows = join(&plans, &cards);
        assert_eq!(rows.len(), 2, "{rows:?}");
        let ink = &rows[0];
        assert_eq!(ink.state, "not reported");
        assert_eq!(ink.context_window, None);
        assert_eq!(ink.combo.load_ms, 1000, "the declared cost survives the miss");
        assert_eq!(ink.asked_unix, Some(1000), "and the ask it missed is still dated");
        assert_eq!(rows[1].state, "loaded");
        assert_eq!(rows[1].context_window, Some(262144));
    }

    #[test]
    fn the_same_pack_on_two_boxes_is_two_rows_and_never_one() {
        // Measured fact, not a hypothetical: services2 and services3 both answer
        // `qwen3.8-flash-next-coder-iq1m`, at 262144 and 131072.
        let plans = vec![
            combo("s2/q", "s2", "qwen"),
            combo("s3/q", "s3", "qwen"),
        ];
        let cards = vec![
            card("s2", vec![model("qwen", Some(262144), Some(true))]),
            card("s3", vec![model("qwen", Some(131072), Some(true))]),
        ];
        let rows = join(&plans, &cards);
        assert_eq!(rows[0].context_window, Some(262144));
        assert_eq!(rows[1].context_window, Some(131072));
        assert_ne!(rows[0].combo.key, rows[1].combo.key);
    }

    #[test]
    fn a_cold_row_carries_the_window_that_engine_last_named_and_says_it_is_remembered() {
        // The defect this closes: a row whose pack is not resident carries no `meta`, and
        // the client's ladder ends at its own documented 128,000 — from which a 16,384
        // output limit follows, which is the ceiling a context compression has to
        // summarise a session inside. The number here is the engine's, dated, and the
        // source string says it is not this pass's.
        let plans = vec![combo("b2/ink", "b2", "ink")];
        let rows = join(&plans, &[card_with_memory("b2", "ink", 65536, 777)]);
        assert_eq!(rows[0].state, "not reported", "and the row is still cold");
        assert_eq!(rows[0].context_window, Some(65536));
        assert_eq!(rows[0].context_source, "v1/models meta.n_ctx (last reported)");
        assert_eq!(rows[0].context_asked_unix, Some(777));
        let json = common_json::emit(&items(&rows, &[])[0], 0);
        assert!(json.contains("\"n_ctx\":65536"), "{json}");
        assert!(json.contains("\"context_asked_unix\":777"), "{json}");
        assert!(json.contains("\"value\":\"unloaded\""), "still loadable: {json}");
        assert!(json.contains("\"asked_unix\":1000"), "the pass is dated separately: {json}");
    }

    #[test]
    fn a_number_the_engine_named_this_pass_outranks_the_remembered_one_and_carries_no_second_date() {
        // The one-direction rule `/props` follows, applied to the memory: a fresh
        // measurement replaces the old one, and `asked_unix` is already its instant, so
        // emitting `context_asked_unix` too would be one fact with two dates.
        let plans = vec![combo("b2/q", "b2", "qwen")];
        let mut c = card_with_memory("b2", "qwen", 131072, 777);
        c.models = vec![model("qwen", Some(262144), Some(true))];
        let rows = join(&plans, &[c]);
        assert_eq!(rows[0].context_window, Some(262144));
        assert_eq!(rows[0].context_source, "v1/models meta.n_ctx");
        assert_eq!(rows[0].context_asked_unix, None);
        assert!(!common_json::emit(&items(&rows, &[])[0], 0).contains("context_asked_unix"));
    }

    #[test]
    fn one_card_never_lends_another_card_its_number() {
        // Two boxes, one pack id, two windows (§1's measured pair). A cold row whose own
        // card never named a window carries nothing: a number from the other card would
        // be the collapse §1 exists to prevent, wearing a date.
        let plans = vec![combo("s2/q", "s2", "qwen"), combo("s3/q", "s3", "qwen")];
        let rows = join(
            &plans,
            &[card_with_memory("s2", "qwen", 262144, 777), card("s3", Vec::new())],
        );
        assert_eq!(rows[0].context_window, Some(262144));
        assert_eq!(rows[1].context_window, None, "the card that never said still says nothing");
        assert_eq!(rows[1].context_asked_unix, None);
    }

    #[test]
    fn a_model_no_plan_row_names_is_listed_as_unplanned() {
        // So the page cannot under-report the fleet, and so a box that gained an engine by
        // hand is visible rather than invisible.
        let plans = vec![combo("b2/q", "b2", "qwen")];
        let cards = vec![card(
            "b2",
            vec![model("qwen", Some(8192), Some(true)), model("stray", Some(4096), Some(true))],
        )];
        let found = unplanned(&plans, &cards);
        assert_eq!(found, vec![("b2".to_string(), "stray".to_string())]);
    }

    #[test]
    fn a_dead_box_is_absent_and_not_empty() {
        // A card that never answered must not render as "this box runs nothing": during a
        // restart that is a lie about the fleet (`snapshot.rs` carries the same rule for the
        // page).
        let plans = vec![combo("b2/q", "b2", "qwen")];
        let rows = join(&plans, &[]);
        assert_eq!(rows[0].state, "absent");
        assert_eq!(rows[0].asked_unix, None);
    }

    #[test]
    fn an_engine_that_does_not_say_loaded_is_not_reported_as_not_loaded() {
        // The Ollama-compatibility list has no status field; `None` is unknown.
        let plans = vec![combo("b2/q", "b2", "qwen")];
        let cards = vec![card("b2", vec![model("qwen", Some(8192), None)])];
        assert_eq!(join(&plans, &cards)[0].state, "answers");
    }

    #[test]
    fn the_window_is_answered_where_the_dialect_reads_it() {
        // `common-rs/llm`'s `models_from` and pi-llama-cpp's context ladder both read
        // `data[].meta.n_ctx`; a number under the hub's own name only is a number no client
        // of this endpoint can see, and the fallback for a missing one is pi's documented
        // 128000, not a refusal. The number is the engine's own, joined per row — never one
        // `/props` answer spread over the menu.
        let plans = vec![combo("s2/q", "s2", "qwen")];
        let cards = vec![card("s2", vec![model("qwen", Some(262144), Some(true))])];
        let listed = items(&join(&plans, &cards), &unplanned(&plans, &cards));
        assert_eq!(listed.len(), 1);
        let json = common_json::emit(&listed[0], 0);
        assert!(json.contains("\"n_ctx\":262144"), "{json}");
        assert!(json.contains("\"context_source\":\"v1/models meta.n_ctx\""), "{json}");
        assert!(json.contains("\"status\":{\"value\":\"loaded\"}"), "{json}");
        // One number, one home: the dialect's name *replaced* the hub's, it did not add to it.
        assert!(!json.contains("\"context_window\""), "{json}");
    }

    #[test]
    fn an_unreported_window_is_absent_and_not_zero() {
        // Declared-but-not-reported rows keep their place on the menu (the join's rule) and
        // their number stays unasked-for: zero would read as a model that takes no context.
        let plans = vec![combo("b2/q", "b2", "qwen")];
        let json = common_json::emit(&items(&join(&plans, &[]), &Vec::new())[0], 0);
        assert!(!json.contains("\"meta\""), "{json}");
        assert!(json.contains("\"state\":\"absent\""), "{json}");
        assert!(json.contains("\"load_ms\":1000"), "the declared cost survives the miss");
    }

    #[test]
    fn the_thinking_claim_travels_with_the_row_that_reported_it_and_not_with_the_others() {
        // pi's reader takes an absent `reasoning` as *not* thinking, so the row that never
        // reported one keeps the field out; the row that did reports it with the field it came
        // out of, which is `/props chat_template` measured on the card. This socket cannot ask
        // a client that question itself — one `/props` body is one loaded model's settings —
        // which is why the answer rides on the row instead.
        let plans = vec![combo("b2/q", "b2", "qwen"), combo("b2/ink", "b2", "ink")];
        let thinks = Model{
            id: "qwen".to_string(),
            context_window: Some(262144),
            ctx_source: "v1/models meta.n_ctx".to_string(),
            input: vec!["text".to_string()],
            input_source: "v1/models architecture.input_modalities".to_string(),
            reasoning: Some(true),
            reasoning_source: "/props chat_template <think>".to_string(),
            loaded: Some(true),
        };
        let rows = items(&join(&plans, &vec![card("b2", vec![thinks])]), &Vec::new());
        let warm = common_json::emit(&rows[0], 0);
        let cold = common_json::emit(&rows[1], 0);
        assert!(warm.contains("\"reasoning\":true"), "{warm}");
        assert!(warm.contains("\"reasoning_source\":\"/props chat_template <think>\""), "{warm}");
        assert!(!cold.contains("\"reasoning\""), "the cold row keeps the field out, not a no");
        assert!(cold.contains("\"state\":\"not reported\""), "{cold}");
    }

    #[test]
    fn a_row_joined_by_its_card_and_engine_name_is_not_also_listed_as_unplanned() {
        // The regression this exists for, measured 2026-12-08: services2 answers on two
        // cards, and its Magnitude row is joined by `card` + `model_id` — the unplanned
        // pass still compared `box_id`/`pack`, so the same model came back a second time as
        // `<card>/<model id>` and pi offered a row that only 404s.
        let mut c = combo("services2/qwen4-35b-a3b-nvfp4", "services2", "qwen4-35b-a3b-nvfp4");
        c.card = "services2-magnitude".into();
        c.model_id = "hf:owner/repo/model.gguf".into();
        let joined = card("services2-magnitude", vec![model("hf:owner/repo/model.gguf", Some(196608), Some(true))]);
        assert!(unplanned(&vec![c.clone()], &vec![joined]).is_empty());
        // And the same card with a model no row names is still reported — under-reporting is
        // the worse error.
        let other = card("services2-magnitude", vec![model("hf:owner/repo/other.gguf", None, None)]);
        assert_eq!(unplanned(&vec![c], &vec![other]).len(), 1);
    }

    #[test]
    fn a_cold_row_serves_the_reasoning_its_card_remembered() {
        // The mirror of the context memory, for the one other fact a cold row loses: `/props`
        // describes one loaded model, so a switchable card can only answer this for the pack
        // that happens to be resident. Without the memory, the row of a thinking pack that is
        // not loaded reached pi as "no engine said" — and pi's default for that is *not
        // reasoning*, so the client would have stopped sending `thinking` at the very moment
        // the box was one `ensure` away from switching to it (measured 2026-12-08: Compact was
        // cold under Balanced and arrived at pi with the flag missing).
        let plans = vec![combo("b2/q", "b2", "qwen")];
        let mut c = card("b2", Vec::new());
        c.reasoning_memory = vec![ReasoningMemory {
            model: "qwen".to_string(),
            reasoning: true,
            source: "/props chat_template <think>".to_string(),
            asked_unix: 900,
        }];
        let json = common_json::emit(&items(&join(&plans, &vec![c]), &Vec::new())[0], 0);
        assert!(json.contains("\"reasoning\":true"), "{json}");
        // Labelled, exactly as a remembered window is: this pass did not measure it.
        assert!(
            json.contains("\"reasoning_source\":\"/props chat_template <think> (last reported)\""),
            "{json}"
        );
    }

    #[test]
    fn only_the_states_the_hub_has_evidence_for_are_offered_as_loadable() {
        // `unloaded` invites a client to ask for a model. `answers` (a dialect with no
        // status field) and `absent` (the card never answered) carry no such evidence, so
        // they get no `status`; `not reported` does get one, and the unplanned model gets
        // no window because a row that does not exist cannot be routed to.
        let plans = vec![combo("b2/q", "b2", "qwen")];
        let said = items(&join(&plans, &vec![card("b2", vec![model("qwen", Some(8192), None)])]), &Vec::new());
        let json = common_json::emit(&said[0], 0);
        assert!(!json.contains("\"status\""), "{json}");
        assert!(json.contains("\"n_ctx\":8192"), "{json}");

        let cold = items(
            &join(&plans, &vec![card("b2", vec![model("other", Some(8192), Some(true))])]),
            &unplanned(&plans, &vec![card("b2", vec![model("other", Some(8192), Some(true))])]),
        );
        assert_eq!(cold.len(), 2, "the row stays, and the unplanned model is listed");
        assert!(common_json::emit(&cold[0], 0).contains("\"value\":\"unloaded\""));
        assert!(!common_json::emit(&cold[1], 0).contains("\"meta\""), "not routable, so no window offered");
    }

    #[test]
    fn only_a_stream_the_request_asks_for_picks_the_streaming_half_of_the_route() {
        // The field is OpenAI's own, and it chooses only which mechanism answers: the shape
        // actually relayed is the engine's `content-type` (`route::pump`), measured 2026-12-01
        // as `text/event-stream` from services2's engine.
        assert!(stream_requested("{\"model\":\"services2/inkling-2-mini\",\"stream\":true}"));
        assert!(!stream_requested("{\"model\":\"services2/inkling-2-mini\"}"), "absent is not true");
        assert!(!stream_requested("{\"stream\":\"yes\"}"), "a string is not a bool");
        assert!(!stream_requested("not json at all"), "an unreadable body is not a stream");
    }

    #[test]
    fn a_cold_row_does_not_borrow_the_speed_of_the_pack_on_its_card() {
        // services2 has one card and two packs, answering one front-door name on one port.
        // When the card is loaded with Q2_0, the Balanced row must not be shown the turn the
        // Q2_0 engine served — the page prints it as a declared estimate instead.
        let plans = vec![
            combo("services2/qwen3.8-flash-next-q2_0", "services2", "qwen3.8-flash-next-q2_0"),
            combo("services2/qwen4-35b-a3b-balanced", "services2", "qwen4-35b-a3b-balanced"),
        ];
        let mut c = card("services2", vec![model("qwen3.8-flash-next-q2_0", Some(262144), Some(true))]);
        c.speed = Some(Speed {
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
        });
        let rows = join(&plans, &vec![c.clone()]);
        let hot = rows.iter().find(|r| r.combo.key == "services2/qwen3.8-flash-next-q2_0").unwrap();
        let cold = rows.iter().find(|r| r.combo.key == "services2/qwen4-35b-a3b-balanced").unwrap();
        assert!(hot.live_speed.is_some(), "the resident pack keeps its measurement");
        assert!(cold.live_speed.is_none(), "a cold row has no measurement of its own");
        assert!(cold.state != "loaded", "the cold row is not presented as resident");
        let listed = items(&rows, &unplanned(&plans, &vec![c]));
        let cold_json = listed
            .iter()
            .find(|j| j.get("id").and_then(|v| v.as_str()) == Some("services2/qwen4-35b-a3b-balanced"))
            .unwrap();
        assert!(cold_json.get("speed_measured").is_none(), "no borrowed rate in the API either");
    }
}