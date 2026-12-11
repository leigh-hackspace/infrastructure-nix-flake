//! Which engines the hub asks, and what to call them.
//!
//! Deliberately *not* `common/llm-endpoints.nix`. That table is chat failover: an order,
//! and the pi/agent vocabulary (`api`, `compat`, the thinking maps) that a status page has
//! no use for. The hub needs two facts per row — where to ask, and what a person should
//! read beside the answer — so it reads its own generated file
//! (`common/llm-hub-endpoints.nix`), and the guard on that file's agreement with the DNS
//! and front-door tables is `common/check-llm-hub-endpoints.nix`.
//!
//! The one row shape this module refuses is a row with no URL: it could never answer, so
//! it would sit on the page as an endpoint running nothing.

use common_json::Json;
use common_json::parse;

#[derive(Clone)]
pub struct Endpoint {
    /// The join key, and the label a person reads. Never a model id: the same id can be
    /// loaded on two cards with different context windows (`services2` and `services3`
    /// both answer `qwen3.8-flash-next-coder-iq1m`, at 262144 and 131072 — measured
    /// 2026-11-28), and that comparison is what this page exists to make.
    pub id: String,
    pub name: String,
    /// One line of provenance beside the card — which box, which card, which module owns
    /// it. Free text from the flake, and the only field here that is a claim rather than
    /// an address: the one field to treat as documentation, not measurement. **Not** the
    /// place for "which quant is loaded", because that is the fact this crate exists to
    /// discover.
    pub note: String,
    /// The model-list prefix, as `common/llm-endpoints.nix` writes it (`/v1` for Strata
    /// and for llama.cpp's Ollama-compatibility layer).
    pub base_url: String,
    /// Where `/props` lives: the origin, not the prefix. Declared rather than derived
    /// because a proxy in front of one route and not the other is a real case (it is why
    /// `common/pi-endpoints.nix` names a probe root at all), and a hub that guesses wrong
    /// prints a source line for a request that never ran. The derivation below is only the
    /// default for a row that does not care.
    pub probe_root: String,
}

/// Read the generated endpoint file.
///
/// A missing or unparseable file is an error rather than an empty list: the point of a
/// generated file is that nothing hand-edited it, so a broken one means the unit's path or
/// the flake is wrong, and answering "no engines" would hide that.
pub fn load(path: &str) -> Result<Vec<Endpoint>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => return Err(format!("{path}: {e} (rendered by the flake — see docs/llm-hub.md)")),
    };
    let doc = match parse(&text) {
        Ok(d) => d,
        Err(e) => return Err(format!("{path}: {e} (rendered by the flake)")),
    };
    let rows = match doc.get("endpoints").and_then(|j| j.as_array()) {
        Some(r) => r.to_vec(),
        None => return Err(format!("{path}: no `endpoints` array")),
    };
    let mut out = Vec::new();
    for row in rows.iter() {
        let e = endpoint_of(row);
        if !e.base_url.is_empty() {
            out.push(e);
        }
    }
    Ok(out)
}

fn text_of(row: &Json, key: &str) -> String {
    row.get(key).and_then(|j| j.as_str()).unwrap_or("").to_string()
}

fn endpoint_of(row: &Json) -> Endpoint {
    let id = text_of(row, "id");
    let name = text_of(row, "name");
    let base = text_of(row, "baseUrl");
    let declared = text_of(row, "probeRoot");
    let probe_root = if !declared.is_empty() {
        declared
    } else if !base.is_empty() {
        origin_of(&base)
    } else {
        String::new()
    };
    Endpoint {
        // A row with no name keeps its id: a blank card is worse than an echoed key, and
        // refusing the whole file over a missing label is worse than that.
        name: if name.is_empty() { id.clone() } else { name },
        note: text_of(row, "note"),
        base_url: base,
        probe_root,
        id,
    }
}

/// `https://host/v1/models` → `https://host`. Only scheme and host survive: `/props` is a
/// sibling of the model-list prefix, which is what the live engines do (`/v1/props`
/// answers 404 on both dialects — `common-rs/llm`'s `props_url` is the other half).
fn origin_of(url: &str) -> String {
    let after = match url.find("://") {
        Some(i) => i + 3,
        None => return String::new(),
    };
    match url[after..].find('/') {
        Some(p) => url[..after + p].to_string(),
        None => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use common_json::object;
    use common_json::string;

    fn row(pairs: Vec<(String, Json)>) -> Json {
        object(pairs)
    }

    #[test]
    fn props_is_asked_at_the_origin_of_a_v1_model_prefix() {
        // Measured live 2026-11-28: `/v1/models` answers on every endpoint, `/v1/props`
        // 404s. Deriving `/props` from the prefix would send the hub's second question to a
        // URL that never answered and print a source line for it.
        let e = endpoint_of(&row(vec![(
            "baseUrl".into(),
            string("https://strata-services2.int.leighhack.org/v1"),
        )]));
        assert_eq!(e.probe_root, "https://strata-services2.int.leighhack.org");
    }

    #[test]
    fn a_declared_probe_root_wins_over_the_derived_one() {
        let e = endpoint_of(&row(vec![
            ("baseUrl".into(), string("https://strata-services2.int.leighhack.org/v1")),
            ("probeRoot".into(), string("https://other.int.leighhack.org")),
        ]));
        assert_eq!(e.probe_root, "https://other.int.leighhack.org");
    }

    #[test]
    fn a_row_without_a_url_is_dropped_rather_than_rendered() {
        // Such a row can never answer, so it would sit on the page as an endpoint running
        // nothing; the file is generated, so a row like this is a flake bug and skipping it
        // silently is the honest reading (`load` is what applies the filter — this asserts
        // the predicate on the parsed rows, since `load` needs a readable path).
        let doc = parse("{\"endpoints\":[{\"id\":\"nope\"}]}").expect("parses");
        let rows = doc.get("endpoints").and_then(|j| j.as_array()).unwrap().to_vec();
        let kept: Vec<Endpoint> = rows
            .iter()
            .map(endpoint_of)
            .filter(|e| !e.base_url.is_empty())
            .collect();
        assert!(kept.is_empty());
    }

    #[test]
    fn the_same_model_id_on_two_cards_stays_two_rows() {
        let a = endpoint_of(&row(vec![
            ("id".into(), string("services2")),
            ("baseUrl".into(), string("https://strata-services2.int.leighhack.org/v1")),
        ]));
        let b = endpoint_of(&row(vec![
            ("id".into(), string("services3")),
            ("baseUrl".into(), string("https://strata-services3.int.leighhack.org/v1")),
        ]));
        assert_ne!(a.id, b.id);
        assert_eq!(b.name, "services3");
        // A nameless row keeps its id rather than going blank.
        let c = endpoint_of(&row(vec![("baseUrl".into(), string("https://x.int/v1"))]));
        assert_eq!(c.name, c.id);
    }

    #[test]
    fn a_generated_file_the_flake_actually_writes_is_readable() {
        // The vocabulary this module parses is the one `common/llm-hub-endpoints.nix`
        // renders, so a rename on either side breaks here rather than on a page. The body
        // below is one row of that file's `toJSON` — the real JSON, in the real key order,
        // copied by hand. Proving it is *the* generated file is what `just llm-hub-probe`
        // does on the box, against the real path; a build cannot read that file (rule 22).
        let dir = std::env::temp_dir().join(format!("llmhub-eps-{}", std::process::id()));
        std::fs::create_dir_all(&dir).ok();
        let path = dir.join("endpoints.json");
        std::fs::write(
            &path,
            "{\"endpoints\":[{\"baseUrl\":\"https://strata-services2.int.leighhack.org/v1\",\"id\":\"services2\",\"name\":\"services2 — RTX 3060\",\"note\":\"CUDA 13\"}]}",
        )
        .expect("writable");
        let eps = load(&path.to_string_lossy()).expect("loads");
        assert_eq!(eps.len(), 1);
        assert_eq!(eps[0].id, "services2");
        assert_eq!(eps[0].name, "services2 — RTX 3060");
        assert_eq!(eps[0].probe_root, "https://strata-services2.int.leighhack.org");
    }
}
