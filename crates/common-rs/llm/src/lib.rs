//! Asking an inference endpoint what it is running, and reading the answer.
//!
//! Two requests per endpoint, both plain GETs:
//!
//! * `<base>/models` — the OpenAI model list. Every engine here answers it, in two
//!   dialects that are both real on this network (measured 2026-11-14, and both are test
//!   fixtures under `tests/fixtures/`):
//!   - **Strata** (services2, aibox) answers with `data[]` carrying `meta.n_ctx`,
//!     `status.value` and `architecture.input_modalities` — the context window, which is
//!     the number this crate exists to stop hardcoding;
//!   - **llama.cpp** (services3, until 2026-11-21) answered with `data[]` carrying
//!     `architecture` **and** a `models[]` Ollama-compatibility list carrying
//!     `capabilities`. Same data, different key, so a reader that only looks at one of
//!     them sees nothing.
//! * `<origin>/props` — not part of the OpenAI API, but both engines serve it and it is
//!   the only place the *loaded* model's context window, modality table and chat template
//!   live. It is the fallback for everything `/models` does not carry, and
//!   `modalities.vision` is a better answer than a name that happens to contain "vision".
//!
//! ## Why a crate and not a module of the first caller
//!
//! This file was `pi-agent-sync`'s until the hub needed the same reading
//! (`crates/llm-hub`), and a second copy of a dialect parser is how the fleet ended up
//! with four hand-written model lists that had all drifted (`docs/pi-agent-models.md`).
//! The parser is the shared part; **what to do with an unusable answer is the callers'** —
//! pi keeps the previous list, the hub keeps it *and labels its age* — so nothing in here
//! has a policy about staleness, only about provenance.
//!
//! ## Every fact carries the field it came out of
//!
//! Each field has three possible sources — the engine said so, the config declared it, or
//! a previous run said it — and when a box does something surprising at 3 a.m. the
//! question is which of those a value was. `*_source` is the answer, and it is why
//! `llm-hub` can print a source line under every number instead of a footnote about trust.
//!
//! Nothing here is a secret and nothing is logged beyond URLs, status codes and model ids:
//! the request path is a GET with no body, so a transcript of this crate's output cannot
//! leak a key (`common/llm-endpoints.nix`'s header owns who does authenticate, and why it
//! is the front door rather than this program or its callers).

use common_json::parse;
use std::process::Command;
use std::time::Instant;

/// One model an endpoint reported, with **where each field came from** attached.
#[derive(Debug, Clone)]
pub struct Model {
    pub id: String,
    pub context_window: Option<u64>,
    pub ctx_source: String,
    pub input: Vec<String>,
    pub input_source: String,
    /// `None` = unknown; the caller decides between the declared default and the
    /// previous run's answer.
    pub reasoning: Option<bool>,
    pub reasoning_source: String,
    /// `status.value == "loaded"`. `None` = the dialect does not say (the Ollama list
    /// has no status), which is *not* the same as "not loaded".
    pub loaded: Option<bool>,
}

/// The engine's own throughput report. Strata's serve layer answers `/metrics` with
/// `engine`, `live` (the request in flight, null when the card is idle) and a `requests`
/// list of the turns it has actually served, each with its own `time`, `duration_s`,
/// `prompt_ms`/`prompt_read` and `decode_ms`/`decode_tok_s`.
///
/// This is the only place in the fleet where "how fast is this model here" is a fact a
/// running process can answer rather than a number someone typed into a table, so the hub
/// asks it on the same timer it asks the model list on (AGENTS.md rule 31) and stamps the
/// turn's own instant on the answer.
pub fn metrics_url(root: &str) -> String {
    format!("{}/metrics", root.trim_end_matches('/'))
}

/// One served turn, as the engine measured it. Every field is `Option` because a
/// dialect that answers `/metrics` with a different shape is a real case, and "we could
/// not read it" must not be rendered as "this card runs at 0 tok/s".
#[derive(Debug, Clone, Default)]
pub struct Speed {
    /// Tokens generated per second of decode, the engine's own `decode_tok_s` when it
    /// states one, otherwise `output_tokens / decode_ms` recomputed from the same row.
    pub decode_tok_s: Option<f64>,
    /// Tokens *read* per second of the prefill phase — `prompt_read / prompt_ms` — and
    /// `None` when the turn did not read enough tokens for that quotient to mean
    /// anything (see `MIN_PREFILL_TOKENS`). A rate over 85 tokens is the engine's fixed
    /// per-request cost wearing a throughput costume.
    pub prefill_tok_s: Option<f64>,
    pub prompt_tokens: Option<u64>,
    /// The tokens the engine actually read this turn. On a Home Assistant turn this is
    /// a few hundred of a 45,000-token prompt, because the rest is KV reuse; printing
    /// `prompt_tokens` beside a prefill rate without this number is how the page ended
    /// up printing a rate that contradicts the shape next to it (measured 2026-12-12).
    pub prompt_read: Option<u64>,
    /// `reused` from the same row: the part of the prompt that was never read.
    pub reused: Option<u64>,
    pub prompt_ms: Option<f64>,
    pub decode_ms: Option<f64>,
    pub output_tokens: Option<u64>,
    pub duration_s: Option<f64>,
    /// Which fields the numbers came out of, verbatim.
    pub source: String,
    /// The engine's stamp for the turn measured, not this pass's instant: a card that
    /// last served a request an hour ago is a different claim from one measured now.
    pub measured_unix: u64,
}

/// Below this many tokens read, `prompt_read / prompt_ms` is not a throughput. Measured
/// on the fleet 2026-12-12: aibox derived 20.3 tok/s from a 66-token read and 85.8 tok/s
/// from a 1,700-token read of the same pack (its declared figure is 46-82.5), and
/// services2's 65-token probe derived 16.8 against a declared 21.4-30.7. The denominator
/// is the whole time to the first token, so with a handful of tokens to read it is
/// measuring the request's fixed cost, not the card's speed. 200 is the point where the
/// fixed cost is a small part of the quotient rather than all of it.
pub const MIN_PREFILL_TOKENS: u64 = 200;

/// The most recent turn the engine reported. `requests` is ordered oldest first on every
/// engine here (measured on services2, services3 and aibox), so the last entry is the
/// newest; `live` is only populated while a request is in flight, which is why the list
/// is the half that survives an idle card.
pub fn speed_from_metrics(body: &str) -> Option<Speed> {
    let doc = parse(body).ok()?;
    let requests = doc.get("requests").and_then(|j| j.as_array())?;
    let r = requests.last()?;
    let decode = r
        .get("decode_tok_s")
        .and_then(|j| j.as_f64())
        .or_else(|| {
            let out = r.get("output_tokens").and_then(|j| j.as_u64())? as f64;
            let ms = r.get("decode_ms").and_then(|j| j.as_f64())?;
            if ms > 0.0 {
                Some(out / (ms / 1000.0))
            } else {
                None
            }
        });
    let prompt_read = r.get("prompt_read").and_then(|j| j.as_u64());
    let prompt_ms = r.get("prompt_ms").and_then(|j| j.as_f64());
    let prefill = match (prompt_read, prompt_ms) {
        (Some(read), Some(ms)) if ms > 0.0 && read >= MIN_PREFILL_TOKENS => {
            Some(read as f64 / (ms / 1000.0))
        }
        _ => None,
    };
    let time = r.get("time").and_then(|j| j.as_f64()).unwrap_or(0.0);
    if decode.is_none() && prefill.is_none() {
        return None;
    }
    Some(Speed {
        decode_tok_s: decode,
        prefill_tok_s: prefill,
        prompt_tokens: r.get("prompt_tokens").and_then(|j| j.as_u64()),
        prompt_read,
        reused: r.get("reused").and_then(|j| j.as_u64()),
        prompt_ms,
        decode_ms: r.get("decode_ms").and_then(|j| j.as_f64()),
        output_tokens: r.get("output_tokens").and_then(|j| j.as_u64()),
        duration_s: r.get("duration_s").and_then(|j| j.as_f64()),
        source: "GET /metrics requests[-1]: decode_tok_s, and prompt_read/prompt_ms for prefill".to_string(),
        measured_unix: time.floor() as u64,
    })
}

/// What `/props` said about the loaded model. A missing key is `None`, not a default: an
/// engine with no `modalities` object is not an engine with no vision.
#[derive(Debug, Clone)]
pub struct Props {
    pub n_ctx: Option<u64>,
    pub vision: Option<bool>,
    pub template_thinks: Option<bool>,
    pub reasoning_source: String,
}

/// One endpoint's answer: both URLs, both HTTP codes, the models, and whether the probe
/// may be used at all. The URLs and codes ride in the answer rather than being looked up
/// from the caller's config, so a status line, a page and a journal entry can name the
/// endpoint *and* its address without a second table — which is the lesson of
/// `docs/follow-ups.md`'s "a journal naming a box that no longer answers it".
#[derive(Debug)]
pub struct Report {
    /// The caller's label for this endpoint: pi's provider id, or the hub's card id.
    pub endpoint_id: String,
    pub models_url: String,
    pub props_url: String,
    pub models_http: String,
    pub props_http: String,
    pub models: Vec<Model>,
    /// Whether `/props` saw a thinking block, kept apart from any model's `reasoning`
    /// because a server that reports no model still answers `/props`, and that is the
    /// difference between "this engine never thinks" (a fact about the model) and "this
    /// engine is down".
    pub template_thinks: Option<bool>,
    pub error: Option<String>,
    pub elapsed_ms: u128,
}

impl Report {
    /// A usable answer is "at least one model". A 200 with an empty list is a real HTTP
    /// success and a useless result, and treating it as success is how an engine that has
    /// not finished loading deletes every model from every box — and, on the hub, empties
    /// the page a person is looking at.
    pub fn usable(&self) -> bool {
        !self.models.is_empty()
    }
}

/// The model-list URL for an endpoint whose `base` is a *prefix* (`…/v1`), which is how
/// both dialects serve it and what the hub tells people to dial.
pub fn model_list_url(base: &str) -> String {
    format!("{}/models", base.trim_end_matches('/'))
}

/// The `/props` URL: the origin, not the model-list prefix. Both engines answer at the
/// origin and 404 at `…/v1/props` (measured 2026-11-28), and `common/pi-endpoints.nix`
/// names a probe root for exactly the case where the two differ — so the derivation is
/// here once, and a caller that declares a root passes it in.
pub fn props_url(root: &str) -> String {
    format!("{}/props", root.trim_end_matches('/'))
}

/// What one GET returned: the body, the status code as the server sent it, and why the
/// request failed when it did.
#[derive(Debug)]
pub struct Fetched {
    pub body: String,
    /// `"200"`, `"502"`, `"000"` when curl could not start.
    pub code: String,
    /// `None` only when the request succeeded *and* the status was 2xx: a caller that
    /// asked "was it ok" and then separately asked what went wrong is how a failed probe
    /// becomes an empty answer.
    pub error: Option<String>,
}

/// GET one URL with the shared flag set. The status code rides on the end of stdout
/// (`-w '\n%{http_code}'`) rather than being asked for separately, because `--fail` would
/// throw away the body of a 502 from the front door — and that body is the one thing that
/// says *which* upstream died.
pub fn fetch(curl: &str, url: &str, timeout_s: u64) -> Fetched {
    let out = Command::new(curl)
        .args([
            "-sS",
            "-m",
            &timeout_s.to_string(),
            "-w",
            "\n%{http_code}",
            url,
        ])
        .output();
    match out {
        Err(e) => Fetched {
            body: String::new(),
            code: "000".into(),
            error: Some(format!("{curl} could not start: {e}")),
        },
        Ok(o) => {
            let stdout = String::from_utf8_lossy(&o.stdout).to_string();
            let (body, code) = match stdout.rsplit_once('\n') {
                Some((b, c)) => (b.to_string(), c.trim().to_string()),
                None => (String::new(), stdout.trim().to_string()),
            };
            let status = o.status.code().unwrap_or(-1);
            let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
            // curl exits 22 on `--fail` only, which is not passed; a 4xx/5xx still exits 0
            // and carries its body. So "ok" is the code, not the exit status, and the
            // exit status only decides whether stderr is worth showing.
            let numeric: u16 = code.parse().unwrap_or(0);
            let code_text = code.clone();
            let ok = status == 0 && (200..300).contains(&numeric);
            Fetched {
                body,
                code: code_text,
                error: if ok {
                    None
                } else if !stderr.is_empty() {
                    Some(stderr)
                } else if status != 0 {
                    Some(format!("curl exited {status}"))
                } else {
                    Some(format!("HTTP {code}"))
                },
            }
        }
    }
}

/// POST one URL with the **same** flag set as [`fetch`].
///
/// It lives here rather than in the caller because the flag set is the fact, not the method:
/// `-w '\n%{http_code}'` and no `--fail` is what makes the body of a 502 readable, and the body
/// of a 502 is the only thing that says which upstream died. A second copy of that in a second
/// caller is how two callers disagree about whether a failed call was an HTTP error or a process
/// error — and only one of those is a fact about the network.
///
/// `common_http` cannot be used for this: it refuses `https` by design, and every engine base
/// on this network is a front-door `*.int` name whose row injects the key. So the TLS half of
/// an agent's work goes through curl, and it goes through *this* curl call, in one place.
pub fn post(curl: &str, url: &str, body: &str, timeout_s: u64) -> Fetched {
    let out = Command::new(curl)
        .args([
            "-sS",
            "-m",
            &timeout_s.to_string(),
            "-H",
            "Content-Type: application/json",
            "-w",
            "\n%{http_code}",
            "-X",
            "POST",
            "-d",
            body,
            url,
        ])
        .output();
    match out {
        Err(e) => Fetched {
            body: String::new(),
            code: "000".into(),
            error: Some(format!("{curl} could not start: {e}")),
        },
        Ok(o) => parsed(&o),
    }
}

/// The part `fetch` and `post` share: curl's exit status is not the HTTP status, so the code
/// comes from stdout and the exit status only decides whether stderr is worth showing.
fn parsed(out: &std::process::Output) -> Fetched {
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let (body, code) = match stdout.rsplit_once('\n') {
        Some((b, c)) => (b.to_string(), c.trim().to_string()),
        None => (String::new(), stdout.trim().to_string()),
    };
    let status = out.status.code().unwrap_or(-1);
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let numeric: u16 = code.parse().unwrap_or(0);
    let ok = status == 0 && (200..300).contains(&numeric);
    // `error` must be built before the `Fetched` literal: `code` is a `String` moved into the
    // `code` field, and an `else` arm that later formats `{code}` is a borrow-after-move (E0382).
    let error = if ok {
        None
    } else if !stderr.is_empty() {
        Some(stderr)
    } else if status != 0 {
        Some(format!("curl exited {status}"))
    } else {
        Some(format!("HTTP {code}"))
    };
    Fetched { body, code, error }
}

/// Probe one endpoint: the list, then `/props`, then the fill.
///
/// Never fails, because both callers run this from a timer or from a page and a box with
/// one dead engine still has the others to ask.
pub fn probe(
    endpoint_id: &str,
    models_url: &str,
    props_url: &str,
    curl: &str,
    timeout_s: u64,
) -> Report {
    let started = Instant::now();
    let models = fetch(curl, models_url, timeout_s);
    let props = fetch(curl, props_url, timeout_s);

    let mut found = match &models.error {
        Some(_) => Vec::new(),
        None => models_from(&models.body),
    };
    // A failed `/props` is "it said nothing", which reads as an all-`None` `Props`:
    // applying that changes nothing, so there is no branch here that can forget the
    // fallback half.
    let pinfo = match &props.error {
        Some(_) => Props { n_ctx: None, vision: None, template_thinks: None, reasoning_source: String::new() },
        None => props_from(&props.body),
    };
    // Read before the fill: `apply_props` takes the `Props` by value, and the
    // endpoint-level `template_thinks` below is the same fact one of its fields carries.
    // Keeping it out first is what lets a server that reports no model still answer "does
    // this engine think" — the difference between "never" and "down" (see `Report`).
    let template_thinks = pinfo.template_thinks;
    apply_props(&mut found, pinfo);
    found.sort_by(|a, b| a.id.cmp(&b.id));

    let error = match (&models.error, found.is_empty()) {
        (Some(e), _) => Some(format!("GET {models_url}: {e}")),
        // The shape that must not be mistaken for "this endpoint has no models": a 200
        // with an empty list, usually an engine that has not finished loading. The
        // `/props` status is quoted because it is the one hint at whether the process is
        // up at all.
        (None, true) => Some(format!(
            "GET {models_url} returned HTTP {} with no models (/props answered {}; a loading engine, not an empty one)",
            models.code, props.code
        )),
        (None, false) => None,
    };

    Report {
        endpoint_id: endpoint_id.into(),
        models_url: models_url.into(),
        props_url: props_url.into(),
        models_http: models.code,
        props_http: props.code,
        models: found,
        template_thinks,
        error,
        elapsed_ms: started.elapsed().as_millis(),
    }
}

/// Fill what `/models` did not say, from `/props` — **one direction only**.
///
/// A `/props` context window is the *loaded* model's, so it may complete a model the list
/// gave no number for (an older llama.cpp whose `/models` carries no `meta` at all) but it
/// must never overwrite one the list carried: that is the difference between "this engine
/// reports 262144" and "this engine happens to have something loaded at 8192". The
/// modality and reasoning fills are guarded the same way, by the source field they left
/// as `"none"`.
pub fn apply_props(models: &mut [Model], props: Props) {
    if let Some(n_ctx) = props.n_ctx {
        for m in models.iter_mut() {
            if m.context_window.is_none() {
                m.context_window = Some(n_ctx);
                m.ctx_source = "/props default_generation_settings.n_ctx".into();
            }
        }
    }
    if let Some(vision) = props.vision {
        for m in models.iter_mut() {
            if m.input_source == "none" {
                m.input = if vision {
                    vec!["text".into(), "image".into()]
                } else {
                    vec!["text".into()]
                };
                m.input_source = "/props modalities.vision".into();
            }
        }
    }
    if let Some(thinks) = props.template_thinks {
        for m in models.iter_mut() {
            if m.reasoning.is_none() {
                m.reasoning = Some(thinks);
                m.reasoning_source = props.reasoning_source.clone();
            }
        }
    }
}

/// What `/props` means. `chat_template` is the largest string on this network that nobody
/// reads — the full Jinja of the loaded model, tens of KB — and it is one reliable
/// statement of whether the model is expected to emit a thinking block, so it is read
/// here as a substring and never echoed. Glimmer's native channel instead uses the
/// `/props` capability table, which is the second source below.
///
/// `reasoning_format` is deliberately ignored: on these engines it is a
/// request-parsing knob ("how do I read the client's text"), not a capability.
/// Glimmer uses a native reasoning channel instead of a `<think>` marker, so
/// `chat_template_caps.supports_reasoning_effort` is the second source.
pub fn props_from(body: &str) -> Props {
    let doc = match parse(body) {
        Ok(d) => d,
        Err(_) => {
            return Props {
                n_ctx: None,
                vision: None,
                template_thinks: None,
                reasoning_source: String::new(),
            }
        }
    };
    let template = doc.get("chat_template").and_then(|j| j.as_str());
    let effort = doc
        .at(&["chat_template_caps", "supports_reasoning_effort"])
        .and_then(|j| j.as_bool());
    let (template_thinks, reasoning_source) = if template.map(|t| t.contains("<think>")) == Some(true) {
        (Some(true), "/props chat_template <think>".to_string())
    } else if effort == Some(true) {
        (Some(true), "/props chat_template_caps.supports_reasoning_effort".to_string())
    } else if template.is_some() {
        (Some(false), "/props chat_template <think>".to_string())
    } else if let Some(effort) = effort {
        (Some(effort), "/props chat_template_caps.supports_reasoning_effort".to_string())
    } else {
        (None, String::new())
    };
    Props {
        n_ctx: doc
            .at(&["default_generation_settings", "n_ctx"])
            .and_then(|j| j.as_u64()),
        vision: doc
            .get("modalities")
            .and_then(|m| m.get("vision"))
            .and_then(|j| j.as_bool()),
        template_thinks,
        reasoning_source,
    }
}

/// Both dialects, one pass: `data[]` if it is there (OpenAI), then `models[]` (the Ollama
/// compatibility list llama.cpp also serves). The second is only consulted when the first
/// found nothing, because a body with both lists is one model reported twice.
pub fn models_from(body: &str) -> Vec<Model> {
    let doc = match parse(body) {
        Ok(d) => d,
        // The front door's 502 page, a proxy's plain-text error, an empty body: all of
        // them land here, and all of them mean "this endpoint said nothing", not "panic".
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();

    if let Some(items) = doc.get("data").and_then(|j| j.as_array()) {
        for item in items {
            let Some(id) = item.get("id").and_then(|j| j.as_str()) else {
                continue;
            };
            // Two statements of the window, and which one is present is a property of the
            // engine: llama.cpp (and Strata's reader) put it under `meta.n_ctx`, while an
            // OpenAI-style server states it as a top-level `context_length` — Magnitude
            // does, measured 2026-12-08 (`/props` is a 403 there, so this is the only
            // place it says so). The source field names which, because a number a person
            // reads is only as good as the field it came out of.
            let (ctx, ctx_source) = match item.at(&["meta", "n_ctx"]).and_then(|j| j.as_u64()) {
                Some(n) => (Some(n), "v1/models meta.n_ctx".to_string()),
                None => match item.get("context_length").and_then(|j| j.as_u64()) {
                    Some(n) => (Some(n), "v1/models context_length".to_string()),
                    None => (None, "none".to_string()),
                },
            };
            let modalities = item
                .at(&["architecture", "input_modalities"])
                .and_then(|j| j.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|j| j.as_str().map(str::to_string))
                        .collect::<Vec<_>>()
                });
            let (input, input_source) = match modalities {
                // `input` is text|image only: `video` is real on services3's old Ternary
                // and neither caller has a field to declare it, so it is dropped rather
                // than translated into an image claim that is not the same thing.
                Some(m) => {
                    let mut v = vec!["text".to_string()];
                    if m.iter().any(|x| x == "image") {
                        v.push("image".into());
                    }
                    (v, "v1/models architecture.input_modalities".to_string())
                }
                None => (Vec::new(), "none".to_string()),
            };
            // Thinking: `reasoning` is our own key next to llama.cpp's, not one of llama
            // cpp's (`/models` has no thinking field; the answer lives in `/props chat_template`,
            // which this socket refuses — see `docs/llm-hub.md`). A caller that answers it
            // writes the field with its source; a caller that does not leaves both out, and
            // `None` here is "nobody said", not "does not think".
            //
            // Two shapes, because two engines mean two things by the name: a `bool` (ours,
            // the template renders a thinking block) and an object carrying
            // `default_enabled` (Magnitude's capability record — `{"default_enabled": true,
            // "default_effort": "high", "supported_efforts": [...]}`). Reading the object's
            // `default_enabled` is the same fact from the other side: the server is saying
            // it turns thinking on unless asked otherwise. Anything else is `None`.
            let (thinks, thinks_field) = match item.get("reasoning") {
                Some(j) if j.as_bool().is_some() => (j.as_bool(), "v1/models reasoning"),
                Some(j) => (
                    j.get("default_enabled").and_then(|k| k.as_bool()),
                    "v1/models reasoning.default_enabled",
                ),
                None => (None, "v1/models reasoning"),
            };
            let thinks_source = match thinks {
                Some(_) =>
                    item
                        .get("reasoning_source")
                        .and_then(|j| j.as_str().map(str::to_string))
                        .unwrap_or_else(|| format!("{thinks_field} (source not stated)")),
                None => "none".to_string(),
            };
            out.push(Model {
                id: id.to_string(),
                context_window: ctx,
                ctx_source,
                input,
                input_source,
                reasoning: thinks,
                reasoning_source: thinks_source,
                loaded: item
                    .at(&["status", "value"])
                    .and_then(|j| j.as_str())
                    .map(|s| s == "loaded"),
            });
        }
    }

    if out.is_empty() {
        if let Some(items) = doc.get("models").and_then(|j| j.as_array()) {
            for item in items {
                let Some(id) = item.get("name").and_then(|j| j.as_str()) else {
                    continue;
                };
                let caps = item
                    .get("capabilities")
                    .and_then(|j| j.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|j| j.as_str().map(str::to_string))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let mut input = vec!["text".to_string()];
                if caps.iter().any(|c| c == "multimodal" || c == "vision") {
                    input.push("image".into());
                }
                out.push(Model {
                    id: id.to_string(),
                    context_window: None,
                    ctx_source: "none".into(),
                    input_source: if caps.is_empty() {
                        "none".into()
                    } else {
                        "v1/models capabilities".into()
                    },
                    input,
                    reasoning: None,
                    reasoning_source: "none".into(),
                    // The Ollama list has no status. `None`, not `Some(false)`: this
                    // dialect does not say, which is a different claim about the engine.
                    loaded: None,
                });
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The captured bodies are verbatim from the live engines (`strata-aibox.int.leighhack.org`
    /// and `llama.int.leighhack.org`, both through the front door) with one exception
    /// stated in the fixture itself: `/props`' `chat_template` is ~40 KB of Jinja and only
    /// its tail — the part that emits the thinking block — is kept. They are the reason the
    /// two dialects above are a test and not a guess, and the reason a future engine update
    /// that renames `meta.n_ctx` is caught here rather than in four people's
    /// `models.json` and on one page. See `tests/fixtures/README.md`.
    fn fixture(name: &str) -> String {
        let path = format!("{}/tests/fixtures/{}", env!("CARGO_MANIFEST_DIR"), name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!("{path}: fixture missing ({e}) — it is a tracked file, see tests/fixtures/")
        })
    }

    fn report(models: Vec<Model>) -> Report {
        Report {
            endpoint_id: "x".into(),
            models_url: String::new(),
            props_url: String::new(),
            models_http: "200".into(),
            props_http: "200".into(),
            models,
            template_thinks: None,
            error: None,
            elapsed_ms: 0,
        }
    }

    #[test]
    fn reads_stratas_meta_context_and_modalities() {
        // The real body, from strata-aibox.int.leighhack.org/v1/models on 2026-11-14.
        let body = r#"{"object":"list","data":[{"id":"qwen3.8-flash-next-iq2xs","object":"model",
            "status":{"value":"loaded"},"meta":{"n_ctx":262144},
            "architecture":{"input_modalities":["text"],"output_modalities":["text"]}}]}"#;
        let m = models_from(body);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].id, "qwen3.8-flash-next-iq2xs");
        assert_eq!(m[0].context_window, Some(262144));
        assert_eq!(m[0].ctx_source, "v1/models meta.n_ctx");
        assert_eq!(m[0].input, vec!["text".to_string()]);
        assert_eq!(m[0].loaded, Some(true));
    }

    #[test]
    fn reads_an_openai_style_context_length_and_reasoning_object() {
        // Magnitude's real body, from 10.3.1.21:10100/inference/v1/models on 2026-12-08, cut
        // to the fields this crate reads. It states the window as a top-level
        // `context_length` (no `meta`) and thinking as a capability object rather than a
        // bool, and it answers `/props` with 403 — so this list is the *only* place either
        // fact exists, and a reader that knew one dialect would have left a row with no
        // window and no thinking flag on a model that default-enables it.
        let body = r#"{"object":"list","data":[{"id":"hf:magnitudedev/Qwen4-35B-A3B-GGUF/NVFP4/Qwen4-35B-A3B-NVFP4-00001-of-00002.gguf",
            "object":"model","context_length":196608,
            "architecture":{"input_modalities":["text","image"],"output_modalities":["text"]},
            "reasoning":{"supported_efforts":["none","low","high","xhigh"],"default_effort":"high","default_enabled":true,"mandatory":false}}]}"#;
        let m = models_from(body);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].context_window, Some(196608));
        assert_eq!(m[0].ctx_source, "v1/models context_length");
        assert_eq!(m[0].input, vec!["text".to_string(), "image".to_string()]);
        assert_eq!(m[0].reasoning, Some(true));
        assert!(m[0].reasoning_source.starts_with("v1/models reasoning.default_enabled"), "{}", m[0].reasoning_source);
    }

    #[test]
    fn reads_a_reasoning_claim_only_when_the_list_makes_one_and_keeps_its_source() {
        // Our key next to llama cpp's, not one of llama cpp's: the answer lives in
        // `/props chat_template`, which the router refuses to answer for several rows at
        // once (`docs/llm-hub.md`), so the caller that has measured it says so per row.
        // The second row is the shape that must survive next to it: a row nobody reported
        // keeps no `reasoning`, because pi's default for an absent field is *not* thinking.
        let body = r#"{"object":"list","data":[{"id":"services2/qwen","meta":{"n_ctx":262144},"reasoning":true,"reasoning_source":"/props chat_template <think>"},{"id":"services2/inkling","meta":{"n_ctx":65536}}]}"#;
        let m = models_from(body);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].reasoning, Some(true));
        assert_eq!(m[0].reasoning_source, "/props chat_template <think>");
        assert_eq!(m[1].reasoning, None, "absent, not false");
        assert_eq!(m[1].reasoning_source, "none");
    }

    #[test]
    fn reads_llamas_data_list_and_drops_video_as_unrepresentable() {
        let body = r#"{"object":"list","data":[{"id":"Ternary-Bonsai-2-9B-Q2_0",
            "architecture":{"input_modalities":["text","image","video"],"output_modalities":["text"]}}]}"#;
        let m = models_from(body);
        assert_eq!(m[0].input, vec!["text".to_string(), "image".to_string()]);
        assert_eq!(m[0].context_window, None, "llama.cpp puts n_ctx in /props, not here");
        assert_eq!(m[0].loaded, None, "no status in this dialect means unknown, not unloaded");
    }

    #[test]
    fn falls_back_to_the_ollama_list_and_its_capabilities() {
        let body = r#"{"models":[{"name":"Ternary-Bonsai-2-9B-Q2_0","capabilities":["completion","multimodal"]}],
            "object":"list","data":[]}"#;
        let m = models_from(body);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].input, vec!["text".to_string(), "image".to_string()]);
        assert_eq!(m[0].input_source, "v1/models capabilities");
    }

    #[test]
    fn a_body_with_both_lists_is_read_once() {
        // llama.cpp serves `data[]` and `models[]` for the same model, and the fallback is
        // gated on the first being empty. Counting both would show one engine twice.
        let body = r#"{"data":[{"id":"m","meta":{"n_ctx":8192}}],"models":[{"name":"m","capabilities":["completion"]}]}"#;
        assert_eq!(models_from(body).len(), 1);
    }

    #[test]
    fn props_gives_context_vision_and_the_thinking_block() {
        let body = r#"{"model_alias":"a","modalities":{"vision":true,"audio":false},
            "default_generation_settings":{"n_ctx":131072,"params":{"reasoning_format":"none"}},
            "chat_template":"{{ '<|im_start|>assistant\n<think>\n' }}" }"#;
        let p = props_from(body);
        assert_eq!(p.n_ctx, Some(131072));
        assert_eq!(p.vision, Some(true));
        assert_eq!(
            p.template_thinks,
            Some(true),
            "reasoning_format is a request-parsing knob, not a capability",
        );
    }

    #[test]
    fn props_reads_reasoning_effort_without_a_think_marker() {
        // Glimmer's native channel has no `<think>` marker. Its capability table is
        // the engine's own statement that a reasoning request is supported.
        let body = r#"{"chat_template":"{{ message.get('reasoning') }}",
            "chat_template_caps":{"supports_reasoning_effort":true,
            "reasoning_effort_levels":["low","medium","high","xhigh"]}}"#;
        let p = props_from(body);
        assert_eq!(p.template_thinks, Some(true));
        assert_eq!(p.reasoning_source, "/props chat_template_caps.supports_reasoning_effort");
    }

    #[test]
    fn a_template_without_a_think_block_is_not_reasoning() {
        let p = props_from(r#"{"chat_template":"{{- '<|im_start|>' + message.role -}}" }"#);
        assert_eq!(p.template_thinks, Some(false));
        assert_eq!(p.n_ctx, None);
        assert_eq!(p.vision, None);
    }

    #[test]
    fn props_completes_a_model_the_list_left_blank_and_never_overwrites_one_it_filled() {
        // The one-direction rule, on the two shapes that matter: llama.cpp's `data[]`
        // entry with no `meta` (the `/props` number is the only one there is) and Strata's
        // with `meta.n_ctx` (the `/props` number is about whatever happens to be loaded).
        let mut list = models_from(
            r#"{"data":[{"id":"a","meta":{"n_ctx":262144}},{"id":"b"}]}"#,
        );
        apply_props(
            &mut list,
            Props {
                n_ctx: Some(8192),
                vision: Some(false),
                template_thinks: Some(false),
                reasoning_source: "/props chat_template <think>".into(),
            },
        );
        let a = list.iter().find(|m| m.id == "a").expect("a");
        let b = list.iter().find(|m| m.id == "b").expect("b");
        assert_eq!(a.context_window, Some(262144), "the list wins");
        assert_eq!(a.ctx_source, "v1/models meta.n_ctx");
        assert_eq!(b.context_window, Some(8192), "and props fills the gap");
        assert_eq!(b.ctx_source, "/props default_generation_settings.n_ctx");
        assert_eq!(b.input, vec!["text".to_string()]);
        assert_eq!(b.input_source, "/props modalities.vision");
        assert_eq!(b.reasoning, Some(false));
        assert_eq!(b.reasoning_source, "/props chat_template <think>");
    }

    #[test]
    fn an_empty_list_is_not_a_usable_answer() {
        assert!(!report(Vec::new()).usable(), "a 200 with no models must not erase the previous answer");
        assert!(report(models_from(r#"{"data":[{"id":"m"}]}"#)).usable());
    }

    #[test]
    fn the_captured_live_bodies_produce_the_measured_answers() {
        let strata = models_from(&fixture("strata2-v1-models.json"));
        assert_eq!(strata.len(), 1);
        assert_eq!(strata[0].id, "qwen3.8-flash-next-iq2xs");
        assert_eq!(strata[0].context_window, Some(262144), "the number the checked-in config said was 131072");
        assert_eq!(strata[0].input, vec!["text".to_string()]);
        let sp = props_from(&fixture("strata2-props.json"));
        assert_eq!(sp.n_ctx, Some(262144));
        assert_eq!(sp.vision, Some(false));
        assert_eq!(sp.template_thinks, Some(true));

        let llama = models_from(&fixture("llama-services3-v1-models.json"));
        assert_eq!(llama.len(), 1, "the data list is used, and the Ollama `models` list is not double-counted");
        assert_eq!(llama[0].id, "Ternary-Bonsai-2-9B-Q2_0");
        assert_eq!(llama[0].input, vec!["text".to_string(), "image".to_string()]);
        // Measured: llama.cpp on services3 *does* carry meta.n_ctx; the /props path above
        // is the fallback for one that does not, not the other engine's quirk.
        assert_eq!(llama[0].context_window, Some(262144));
        let lp = props_from(&fixture("llama-services3-props.json"));
        assert_eq!(lp.n_ctx, Some(262144));
        assert_eq!(lp.vision, Some(true));
        assert_eq!(lp.template_thinks, Some(true));
    }

    #[test]
    fn a_front_door_502_is_an_empty_answer_with_its_body_unread() {
        // services2's engine was stopped when this was captured; the door's HTML page is
        // what arrives, and the OpenAI parse must find nothing rather than panic.
        let body = fixture("front-door-502-body.txt");
        assert!(models_from(&body).is_empty());
        let p = props_from(&body);
        assert_eq!(p.n_ctx, None);
        assert_eq!(p.template_thinks, None);
    }

    #[test]
    fn unparseable_json_is_an_empty_answer_not_a_panic() {
        assert!(models_from("<html>502 Bad Gateway</html>").is_empty());
        let p = props_from("not json");
        assert_eq!(p.n_ctx, None);
        assert_eq!(p.template_thinks, None);
    }

    #[test]
    fn urls_are_derived_the_way_the_engines_serve_them() {
        // `/v1/models` answers, `/v1/props` 404s: the props path is a sibling of the
        // model-list prefix, not under it (measured 2026-11-28 on all three engines).
        assert_eq!(
            model_list_url("https://strata-services2.int.leighhack.org/v1"),
            "https://strata-services2.int.leighhack.org/v1/models",
        );
        assert_eq!(model_list_url("https://strata-services2.int.leighhack.org/v1/"), "https://strata-services2.int.leighhack.org/v1/models");
        assert_eq!(props_url("https://strata-services2.int.leighhack.org"), "https://strata-services2.int.leighhack.org/props");
    }

    #[test]
    fn a_dead_endpoint_is_a_report_about_the_failure_not_an_absence() {
        // Nothing listens on port 1. The caller must get a `Report` naming the URL and
        // saying what happened — never a panic, and never `None`, because a caller that
        // branches on "did it answer" and forgets to say what went wrong is how a dead
        // engine becomes an empty page (`Report::error` exists for that).
        let r = probe("nowhere", "http://127.0.0.1:1/v1/models", "http://127.0.0.1:1/props", "curl", 2);
        assert!(!r.usable());
        assert!(r.error.is_some(), "{:?}", r.error);
        assert_eq!(r.models_url, "http://127.0.0.1:1/v1/models");
        assert_eq!(r.props_url, "http://127.0.0.1:1/props");
        assert!(!r.models_http.is_empty(), "the code field always carries something: {:?}", r.models_http);
    }

    #[test]
    fn a_post_and_a_get_agree_about_what_a_failed_call_means() {
        // Nothing listens on port 1, so both paths report the same thing. The point is not the
        // failure, it is that a caller cannot tell an HTTP error from a process error by the
        // exit status alone — and that the two paths used to have two copies of that rule.
        let g = fetch("curl", "http://127.0.0.1:1/v1/models", 2);
        let p = post("curl", "http://127.0.0.1:1/v1/chat/completions", "{}", 2);
        assert_eq!(g.code, p.code, "{g:?} vs {p:?}");
        assert!(p.error.is_some(), "a POST that could not start still says what went wrong");
    }

    #[test]
    fn the_metrics_report_reads_the_turn_the_engine_actually_served() {
        // A real `/metrics` body from services2's 3060 on 2026-12-12, trimmed to the fields
        // this reader touches. `live` is all null because the card was idle when asked, so the
        // `requests` list is the only half that answers — which is why the reader does not
        // depend on `live`.
        let body = r#"{"engine":{"model":"qwen3.8-flash-next-q2_0"},"live":{"state":"idle","tok_s":null},
            "requests":[{"id":"7be040c5003a","time":1797101816.37,"duration_s":3.7,"finish":"stop",
              "prompt_tokens":65,"reused":60,"output_tokens":117,"first_engine_token_s":0.105,
              "prompt_read":5,"prompt_ms":2429.0,"decode_ms":3595.0,"decode_tok_s":32.5}]}"#;
        let sp = speed_from_metrics(body).expect("the turn is there");
        assert_eq!(sp.decode_tok_s, Some(32.5));
        // 5 tokens read in 2429 ms, not 65: 60 of them were reused from the prompt cache.
        // That is not a prefill rate, so it is reported as no measurement rather than as
        // 2.06 tok/s — a number that would read as a card three orders of magnitude slower
        // than it is.
        assert!(sp.prefill_tok_s.is_none(), "a 5-token read is fixed cost, not throughput");
        assert_eq!(sp.prompt_read, Some(5));
        assert_eq!(sp.reused, Some(60));
        assert_eq!(sp.measured_unix, 1797101816, "the turn's own instant, not the pass's");
        assert_eq!(metrics_url("https://strata-services2.int.leighhack.org/v1"), "https://strata-services2.int.leighhack.org/v1/metrics");
    }

    #[test]
    fn an_engine_with_no_served_turns_reports_nothing_rather_than_zero() {
        // aibox's engine answers /metrics with an empty list when it has served nothing since
        // the switch. "0 tok/s" would be a claim about a card nobody has dialled.
        let body = r#"{"engine":{"model":"Qwen4-35B-A3B-Ultra.strata"},"live":{"state":"idle"},"requests":[]}"#;
        assert!(speed_from_metrics(body).is_none());
        assert!(speed_from_metrics("not json at all").is_none());
    }

    #[test]
    fn a_reused_prompt_is_printed_as_reuse_and_not_as_a_prefill_rate() {
        // The shape every engine in the fleet is actually being driven with on 2026-12-12:
        // Home Assistant resending a 45,247-token conversation of which 844 tokens were new.
        // `prompt_read / prompt_ms` here is 86.1 tok/s, which is a real quotient and a wrong
        // answer to "how fast does this model prefill" — so the reader keeps the numbers a
        // reader needs (read, reused, prompt_ms) alongside the rate.
        let body = r#"{"requests":[{"time":1797112367.61,"duration_s":66.3,"prompt_tokens":45247,
            "prompt_read":844,"reused":44403,"prompt_ms":9805.0,"decode_ms":64503.7,"decode_tok_s":24.4,
            "output_tokens":1576}]}"#;
        let sp = speed_from_metrics(body).expect("the turn is there");
        assert_eq!(sp.prompt_tokens, Some(45247));
        assert_eq!(sp.prompt_read, Some(844));
        assert_eq!(sp.reused, Some(44403));
        assert!((sp.prefill_tok_s.unwrap() - 86.08).abs() < 0.01, "{:?}", sp.prefill_tok_s);
    }

    #[test]
    fn the_same_pack_measures_ten_times_faster_when_the_prompt_is_fresh() {
        // aibox, 2026-12-12, same pack, same card: 66 tokens read gave 20.3 tok/s derived,
        // 1,700 tokens read gave 85.8. The tiny turn is the engine's fixed cost; that is the
        // whole reason MIN_PREFILL_TOKENS exists.
        let small = r#"{"requests":[{"time":1797112586.3,"duration_s":5.6,"prompt_tokens":59,
            "prompt_read":59,"reused":0,"prompt_ms":2929.7,"decode_ms":2627.5,"decode_tok_s":11.4,
            "output_tokens":30}]}"#;
        let big = r#"{"requests":[{"time":1797112613.8,"duration_s":22.3,"prompt_tokens":1700,
            "prompt_read":1700,"reused":0,"prompt_ms":19819.0,"decode_ms":2501.6,"decode_tok_s":12.0,
            "output_tokens":30}]}"#;
        let s = speed_from_metrics(small).expect("the small turn");
        let b = speed_from_metrics(big).expect("the big turn");
        assert!(s.prefill_tok_s.is_none(), "59 tokens is below the measurement floor");
        assert!((b.prefill_tok_s.unwrap() - 85.78).abs() < 0.01, "{:?}", b.prefill_tok_s);
        assert_eq!(b.decode_ms, Some(2501.6));
    }
}