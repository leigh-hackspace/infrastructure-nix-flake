//! The menu: the plan table joined to what the engines said.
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

use crate::snapshot::Card;
use common_json::Json;

/// One row of the plan table, as the rendered JSON declares it.
#[derive(Clone, Debug)]
pub struct Combo {
    /// The qualified menu id: `<box>/<pack>`. Generated from the two halves by the flake,
    /// and the only form this endpoint accepts as unambiguous.
    pub key: String,
    pub box_id: String,
    /// The address to dial for this box. Shipped in the file rather than derived from
    /// `box_id`, because `box_id` is a *label* and the router must not be in the business of
    /// resolving labels: `common/hosts.nix` is the address table, and the recipe that deploys
    /// anything reads the address out of it for the same reason.
    pub addr: String,
    pub pack: String,
    pub title: String,
    pub note: String,
    /// The front-door name to dial for this box. Never an address, because the door's row
    /// is what injects the engine key.
    pub via: String,
    pub switchable: bool,
    /// Advisory, for the human choosing: milliseconds to cold-load. **Never** used to
    /// choose.
    pub load_ms: u64,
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
    pub input: Vec<String>,
    /// The instant the *measured* half was asked; `None` when there is no measured half.
    pub asked_unix: Option<u64>,
    /// What the box itself said, verbatim from its controller: `loaded`, `idle`, `dead`.
    /// `None` = we have never asked it, which is not the same as `idle`.
    pub node_state: Option<String>,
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
        title: s(r, "title"),
        note: s(r, "note"),
        via: s(r, "via"),
        switchable: r.get("switchable").and_then(|j| j.as_bool()).unwrap_or(false),
        load_ms: r.get("loadMs").and_then(|j| j.as_u64()).unwrap_or(0),
    }
}

/// The join, in plan order. `cards` is the last probe pass; a box with no card is a box
/// that is not being probed, which is stated as `absent` rather than as "no models".
pub fn join(plans: &[Combo], cards: &[Card]) -> Vec<Row> {
    plans
        .iter()
        .map(|c| {
            let card = cards.iter().find(|k| k.id == c.box_id);
            // The join key against an engine's own name is the pack id: the module that
            // starts an engine names it with the pack id it serves, so the two tables meet
            // without either one holding a model id (`common/llm-plans.nix`'s header).
            let model = card.and_then(|k| k.models.iter().find(|m| m.id == c.pack));
            let (state, context_window, context_source, input) = match model {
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
                    m.input.clone(),
                ),
                None => ("not reported".to_string(), None, String::new(), Vec::new()),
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
                input,
                asked_unix: card.map(|k| k.asked_unix),
                node_state: None,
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
            if !plans.iter().any(|c| c.box_id == card.id && c.pack == m.id) {
                out.push((card.id.clone(), m.id.clone()));
            }
        }
    }
    out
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
            addr: format!("10.0.0.{}", box_id.len()),
            pack: pack.into(),
            title: key.into(),
            note: String::new(),
            via: "x.int.leighhack.org".into(),
            switchable: true,
            load_ms: 1000,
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
            error: None,
            asked_unix: 1000,
            kept_since_unix: None,
            models,
        }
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
}
