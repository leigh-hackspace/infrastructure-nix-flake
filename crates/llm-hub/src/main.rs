//! llm-hub: the network's inference endpoints, on one page.
//!
//! Everything on that page is *asked*, never written down. The flake supplies only
//! where to ask (an endpoint file of addresses and labels); the model ids, context
//! windows and modalities come out of each engine's own `/v1/models` and `/props`,
//! through the same reader `pi-agent-sync` uses (`common-rs/llm`, AGENTS.md rule 2 and
//! rule 31). `docs/pi-agent-models.md` is why: a hand-copied list of models had already
//! drifted on every box that carried one, and `docs/llm-hub.md` is the receipt for this
//! one.
//!
//! Three modes, because the two jobs fail differently and one process would mix them:
//!
//! * `--probe` asks every endpoint once, writes the state file atomically, prints one
//!   line, and exits 0. It exits 0 with dead endpoints on purpose — it runs from a
//!   timer, and a non-zero exit there is a failed unit whose only effect is to hide the
//!   line that says which engine is down. What the endpoints said *is* the output.
//! * `--serve` answers `GET /` with the page and `GET /state` with the file. It reads
//!   the file per request rather than holding it in memory, so the two modes share no
//!   state to desynchronise and a wedged probe pass cannot take the page with it.
//! * `--status` prints the same line `--probe` prints, from the file, without asking
//!   anyone — for a poller, or for a person standing on the box.
//!
//! The bind is refused unless it is loopback (`common_service::is_loopback`), for the
//! reason every `--no-auth` in this fleet has: these engines are reached *via* the front
//! door, which injects the shared key, so a hub that answered the LAN would be a second,
//! ungated path to that key's audience. The origin vhost on `gw` is the only thing that
//! reaches this socket.

mod endpoints;
mod page;
mod plan;
mod route;
mod snapshot;

use common_service::arg;
use common_service::is_loopback;
use std::io::Write;
use std::net::TcpListener;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Whole seconds since the epoch — same reasoning as `pi-agent-sync`: a formatted
/// timestamp needs a date library or a `date` subprocess, and a file a machine reads
/// needs neither. The renderer is where seconds become "10 min".
fn epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn usage() -> ! {
    println!(
        "llm-hub {VERSION} — the inference endpoints we have, and what each one takes.

  --probe                ask every endpoint, write --state, print one line, exit
  --serve                answer GET / (the page) and GET /state (the same facts)
  --status               print that line from the state file, without asking
  --endpoints PATH       endpoint file (required; rendered by the flake)
  --state PATH           state file (required; written by --probe, read by the others)
  --bind ADDR            --serve bind, loopback only (default 127.0.0.1)
  --port N               --serve port (default 8197)
  --curl PATH            curl to ask with (default curl)
  --timeout SECONDS      per request (default 15)

Routing mode — the completion path, off unless --route is given with a plan file:

  --route                answer /v1/models and /v1/chat/completions from the menu
  --plans PATH           combo file (required with --route; rendered by the flake)
  --ssh PATH             ssh to tell a box to switch (default /run/current-system/sw/bin/ssh)
  --key PATH             the router's own key (rule 33: never the fleet's hop key)
  --node-user NAME       the account on each box that runs llm-node (default llm-node)
  --door-addr ADDR       the front door's address, pinned for --resolve (never resolved)
  --queue-depth N        waiters per box before a request is refused (default 10)
  --completion-timeout S  seconds a forwarded completion may run (default 3600)
  --help
"
    );
    std::process::exit(0);
}

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    if argv.iter().any(|a| a == "--help") {
        usage();
    }
    let endpoints = arg(&argv, "--endpoints", None);
    let state = arg(&argv, "--state", None);
    let bind = arg(&argv, "--bind", Some("127.0.0.1"));
    let port: u16 = arg(&argv, "--port", Some("8197")).parse().unwrap_or(8197);
    let curl = arg(&argv, "--curl", Some("curl"));
    let timeout_s: u64 = arg(&argv, "--timeout", Some("15")).parse().unwrap_or(15);

    // The router half. Absent without `--route`, so the units that only publish the page
    // cannot reach the ssh or forwarding code at all — the probe path stays what it was.
    let router = if argv.iter().any(|a| a == "--route") {
        let plans = arg(&argv, "--plans", None);
        if plans.is_empty() {
            eprintln!("llm-hub: --route needs --plans (rendered from common/llm-plans.nix)");
            std::process::exit(2);
        }
        let cfg = route::Config {
            ssh: arg(&argv, "--ssh", Some("/run/current-system/sw/bin/ssh")),
            curl: curl.clone(),
            key: arg(&argv, "--key", Some("")),
            node_user: arg(&argv, "--node-user", Some("llm-node")),
            door_addr: arg(&argv, "--door-addr", Some("")),
            queue_depth: arg(&argv, "--queue-depth", Some("10")).parse().unwrap_or(10),
            completion_timeout: arg(&argv, "--completion-timeout", Some("3600")).parse().unwrap_or(3600),
        };
        if cfg.door_addr.is_empty() || cfg.key.is_empty() {
            // Both refusals are the security half: without the pin the router resolves its
            // own name, and without a key of its own it would be holding the fleet's.
            eprintln!("llm-hub: --route needs --door-addr and --key; see the module header");
            std::process::exit(2);
        }
        match plan::load(&plans) {
            Ok(combos) => Some(std::sync::Arc::new(Router {
                queue_depth: cfg.queue_depth,
                cfg,
                combos,
                queue: std::sync::Mutex::new(None),
            })),
            Err(e) => {
                // A menu that cannot be read is not a page that serves no models: it is a
                // router that would refuse every request, so it fails at start.
                eprintln!("llm-hub: {e}");
                std::process::exit(1);
            }
        }
    } else {
        None
    };

    if argv.iter().any(|a| a == "--probe") {
        std::process::exit(cmd_probe(&endpoints, &state, &curl, timeout_s));
    }
    if argv.iter().any(|a| a == "--status") {
        std::process::exit(cmd_status(&state));
    }
    if argv.iter().any(|a| a == "--serve") {
        // Not a warning: see the module header. The gate parses an address rather than
        // matching a prefix, so `127.example.com` — a name anyone with a DNS zone can
        // point at a routable interface — is refused here as it is everywhere else.
        if !is_loopback(&bind) {
            eprintln!("llm-hub: refusing to bind {bind}: this socket's only caller is the front door");
            std::process::exit(2);
        }
        std::process::exit(cmd_serve(&bind, port, &state, router));
    }
    eprintln!("llm-hub: nothing to do — pass --probe, --serve or --status (--help)");
    std::process::exit(2);
}

/// Ask everyone, once, and save what came back.
fn cmd_probe(endpoints_path: &str, state_path: &str, curl: &str, timeout_s: u64) -> i32 {
    let eps = match endpoints::load(endpoints_path) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("llm-hub: {e}");
            return 1;
        }
    };
    if eps.is_empty() {
        eprintln!("llm-hub: {endpoints_path} names no endpoint with a URL — refusing to write an empty hub");
        return 1;
    }
    let previous = read_state(state_path);
    let hub = snapshot::probe_all(&eps, &previous, curl, timeout_s, epoch());
    if let Err(e) = atomic_write(state_path, snapshot::to_json(&hub).as_bytes()) {
        eprintln!("llm-hub: cannot write {state_path}: {e}");
        return 1;
    }
    println!("{}", summary(&hub));
    // Then the detail, for the journal, and only where there is something to say: a
    // healthy fleet needs one line per pass, not four.
    for c in hub.cards.iter() {
        if c.error.is_some() || c.kept_since_unix.is_some() {
            println!("llm-hub: {}", card_line(c, hub.generated_unix));
        }
    }
    0
}

/// The one line a pass ends with, and the same line `--status` prints. It is a sentence
/// rather than a table because it is read in a journal and by a person typing `just
/// llm-hub-status`, and because the file it came from is the machine-readable copy.
fn summary(hub: &snapshot::Hub) -> String {
    let usable = hub.cards.iter().filter(|c| !c.models.is_empty()).count();
    let kept = hub
        .cards
        .iter()
        .filter(|c| c.kept_since_unix.is_some())
        .count();
    let models: usize = hub.cards.iter().map(|c| c.models.len()).sum();
    format!(
        "llm-hub: {} of {} endpoints answered, {} model(s) listed, {} carried over{}",
        usable,
        hub.cards.len(),
        models,
        kept,
        if kept == 0 {
            String::new()
        } else {
            format!(" (oldest ask {})", snapshot::oldest_kept(&hub.cards))
        },
    )
}

/// One card, as a sentence: its id, what it answered, and — the part that matters
/// during an incident — whether the numbers on it are from this ask or carried.
fn card_line(c: &snapshot::Card, now: u64) -> String {
    let ctx = match c.models.first().and_then(|m| m.context_window) {
        Some(v) => v.to_string(),
        None => "none".to_string(),
    };
    let mut out = format!(
        "{}: {} model(s), ctx {ctx}, GET {} → HTTP {} /props → HTTP {}",
        c.id,
        c.models.len(),
        c.models_url,
        c.models_http,
        c.props_http,
    );
    if let Some(k) = c.kept_since_unix {
        out += &format!(", models carried from {}", page::ago(k, now));
    }
    if let Some(ref e) = c.error {
        out += &format!(", error: {e}");
    }
    out
}

/// Print the state file's lines without asking anyone. For a poller, and for someone
/// poking at a box by hand.
fn cmd_status(state_path: &str) -> i32 {
    let cards = read_state(state_path);
    if cards.is_empty() {
        println!("llm-hub: no state at {state_path} yet — has llm-hub --probe run?");
        return 1;
    }
    let now = cards.iter().map(|c| c.asked_unix).max().unwrap_or(0);
    for c in cards.iter() {
        println!("llm-hub: {}", card_line(c, now));
    }
    0
}

fn cmd_serve(
    bind: &str,
    port: u16,
    state_path: &str,
    router: Option<std::sync::Arc<Router>>,
) -> i32 {
    let listener = match TcpListener::bind((bind, port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("llm-hub: cannot bind {bind}:{port}: {e}");
            return 1;
        }
    };
    println!("llm-hub: listening on {bind}:{port}, reading {state_path}");
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let path = state_path.to_string();
        let r = router.clone();
        std::thread::spawn(move || {
            if let Some(req) = common_web::read_request(&mut stream) {
                let route = req.path().to_string();
                let reply = match (&r, route.as_str()) {
                    (Some(rt), "/v1/models") => rt.models(&path),
                    (Some(rt), "/v1/chat/completions") => rt.completion(&path, &req),
                    _ => handle(&route, &path),
                };
                let _ = reply.send(&mut stream);
            }
        });
    }
    0
}

/// The two routes, both read off the same file: what a person sees and what a check
/// reads cannot then disagree about what the fleet has.
fn handle(route: &str, state_path: &str) -> common_web::Reply {
    match route {
        "/" | "/index.html" => common_web::Reply::html(200, &page::render(&read_hub(state_path))),
        "/state" => match std::fs::read_to_string(state_path) {
            Ok(text) => common_web::Reply::json(200, &text),
            // A 503 rather than `{}`: a check that reads the feed must be able to tell
            // "this hub has never probed" from "this fleet runs no models".
            Err(_) => common_web::Reply::json(503, "{\"error\":\"no probe yet\"}"),
        },
        _ => common_web::Reply::json(404, "{\"error\":\"not found\"}"),
    }
}

/// The snapshot, as a file and as a clock: `generatedUnix` is the instant every age on
/// the page is measured from, and a file that cannot be read is an empty hub (which the
/// renderer says out loud) rather than a 500.
fn read_hub(state_path: &str) -> snapshot::Hub {
    let text = match std::fs::read_to_string(state_path) {
        Ok(t) => t,
        Err(_) => {
            return snapshot::Hub { generated_unix: epoch(), cards: Vec::new() };
        }
    };
    let generated = match common_json::parse(&text) {
        Ok(doc) => doc.get("generatedUnix").and_then(|j| j.as_u64()).unwrap_or_else(epoch),
        Err(_) => epoch(),
    };
    snapshot::Hub { generated_unix: generated, cards: snapshot::read_json(&text) }
}

/// The state file, or nothing. Both callers want the same answer to a missing file, so
/// the read lives here rather than in each of them.
fn read_state(path: &str) -> Vec<snapshot::Card> {
    match std::fs::read_to_string(path) {
        Ok(text) => snapshot::read_json(&text),
        Err(_) => Vec::new(),
    }
}

/// Write to a sibling and rename: the page reads this file on every request, so a
/// half-written one would be a page with half a fleet on it. (The mirror-image rule is
/// AGENTS.md rule 29 — what matters is who owns the descriptor, and here the reader
/// opens and closes it per request, which is what makes replace-the-path the right half.)
fn atomic_write(path: &str, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = format!("{path}.tmp-{}", std::process::id());
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.flush()?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// The router's state: what the menu declares (read once at start — it is a store path, it
/// cannot change under a running unit), and the per-box queue.
///
/// `queue` is built lazily behind a `Mutex<Option<_>>` rather than at construction because
/// the depth is one number and `Queue` owns a `Mutex<HashMap>`, and a `Router` has to be
/// shareable across the per-connection threads (`Arc`) — so the queue is reached under a
/// lock that only ever guards a pointer.
pub struct Router {
    pub cfg: route::Config,
    pub combos: Vec<plan::Combo>,
    pub queue_depth: usize,
    queue: std::sync::Mutex<Option<route::Queue>>,
}

impl Router {
    fn queue(&self) -> std::sync::MutexGuard<'_, Option<route::Queue>> {
        let mut g = match self.queue.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        if g.is_none() {
            *g = Some(route::Queue::new(self.queue_depth));
        }
        g
    }

    /// The menu, joined against the last probe pass — so `/v1/models` and the page cannot
    /// disagree about what the fleet has, because they read the same file.
    fn rows(&self, state_path: &str) -> Vec<plan::Row> {
        plan::join(&self.combos, &read_state(state_path))
    }

    fn models(&self, state_path: &str) -> common_web::Reply {
        let rows = self.rows(state_path);
        let mut items: Vec<common_json::Json> = rows
            .iter()
            .map(|r| {
                common_json::object(vec![
                    ("id".into(), common_json::string(&r.combo.key)),
                    ("object".into(), common_json::string("model")),
                    ("owned_by".into(), common_json::string(&r.combo.box_id)),
                    ("title".into(), common_json::string(&r.combo.title)),
                    ("note".into(), common_json::string(&r.combo.note)),
                    ("state".into(), common_json::string(&r.state)),
                    (
                        "context_window".into(),
                        match r.context_window {
                            Some(n) => common_json::number_from_int(n),
                            None => common_json::null(),
                        },
                    ),
                    (
                        "context_source".into(),
                        common_json::string(if r.context_source.is_empty() { "not reported" } else { &r.context_source }),
                    ),
                    ("input".into(), common_json::string_array(r.input.clone())),
                    ("switchable".into(), common_json::boolean(r.combo.switchable)),
                    ("load_ms".into(), common_json::number_from_int(r.combo.load_ms)),
                    (
                        "box_state".into(),
                        match r.node_state.as_deref() {
                            Some(s) => common_json::string(s),
                            None => common_json::string("not asked"),
                        },
                    ),
                    (
                        "asked_unix".into(),
                        match r.asked_unix {
                            Some(n) => common_json::number_from_int(n),
                            None => common_json::null(),
                        },
                    ),
                ])
            })
            .collect();
        // The unplanned half of the outer join: reported by an engine, named by no row.
        for (box_id, id) in plan::unplanned(&self.combos, &read_state(state_path)) {
            items.push(common_json::object(vec![
                ("id".into(), common_json::string(&format!("{box_id}/{id}"))),
                ("object".into(), common_json::string("model")),
                ("owned_by".into(), common_json::string(&box_id)),
                ("state".into(), common_json::string("unplanned — offered by no row, not routable")),
                ("switchable".into(), common_json::boolean(false)),
            ]));
        }
        common_web::Reply::json(
            200,
            &common_json::emit(
                &common_json::object(vec![("object".into(), common_json::string("list")), ("data".into(), common_json::array(items))]),
                0,
            ),
        )
    }

    /// The only route that can change anything: name the row, get that row.
    fn completion(&self, state_path: &str, req: &common_web::Request) -> common_web::Reply {
        if req.method != "POST" {
            return common_web::Reply::json(405, "{\"error\":\"/v1/chat/completions is a POST\"}");
        }
        let body = req.body_text();
        let want = match common_json::parse(&body) {
            Ok(doc) => doc.get("model").and_then(|j| j.as_str()).unwrap_or("").to_string(),
            Err(e) => return common_web::Reply::json(400, &common_json::error_object(&format!("unreadable JSON body: {e}"))),
        };
        let combo = match route::resolve(&want, &self.rows(state_path)) {
            route::Decision::Serve(c) => c,
            route::Decision::Refuse(m) => {
                // 404 rather than a guess, and the reason carries the menu.
                return common_web::Reply::json(404, &common_json::error_object(&m));
            }
        };

        let served = |code: u16, payload: &str, switched: &str, load_ms: u64| {
            common_web::Reply::json(code, payload)
                .header("x-served-by", &combo.box_id)
                .header("x-model-loaded", &combo.pack)
                .header("x-switched", switched)
                .header("x-load-ms", &load_ms.to_string())
        };

        // Only a box with a controller can be told anything. The others already run the one
        // pack the row names, so there is nothing to do but forward.
        if combo.switchable {
            let depth = std::sync::atomic::AtomicUsize::new(0);
            let q = self.queue();
            let guard = match q.as_ref() {
                Some(q) => q,
                None => return served(500, "{\"error\":\"router has no queue\"}", "no", 0),
            };
            match guard.admit(&combo.box_id, &depth) {
                route::Admit::Full(b, n) => {
                    let msg = format!(
                        "{b} has {n} requests already waiting for a model switch and its depth is {}; refused rather than queueing more",
                        self.queue_depth
                    );
                    return served(429, &common_json::error_object(&msg), "no", 0);
                }
                route::Admit::In => {}
            }
            let outcome = route::ensure(&self.cfg, &combo);
            guard.release(&combo.box_id);
            let (switched, load_ms) = match outcome {
                route::Loaded::Already => ("no", 0u64),
                route::Loaded::Switched(ms) => ("yes", ms),
                route::Loaded::Busy(e) => {
                    return served(409, &common_json::error_object(&e), "no", 0);
                }
                route::Loaded::Failed(e) => {
                    // The box could not be put into the state the name asked for. Report the
                    // box's own words; do not try another box.
                    return served(502, &common_json::error_object(&e), "no", 0);
                }
            };
            // "Started" is not "loaded": the model still has to read its weights before
            // anything answers on the port, and forwarding into that window is a connection
            // failure reported against a healthy engine. The budget is the cold-load cost
            // already shown on the menu, plus a margin for the rest of the start-up.
            let budget = if switched == "yes" {
                combo.load_ms / 1000 + 90
            } else {
                20
            };
            if let Err(e) = route::wait_ready(&self.cfg, &combo.via, budget) {
                return served(
                    504,
                    &common_json::error_object(&format!(
                        "{} is loading and did not answer in time: {}",
                        combo.key, e
                    )),
                    switched,
                    load_ms,
                );
            }
            return self.send(&combo, &body, served, switched, load_ms);
        }
        self.send(&combo, &body, served, "no", 0)
    }

    fn send(
        &self,
        combo: &plan::Combo,
        body: &str,
        served: impl Fn(u16, &str, &str, u64) -> common_web::Reply,
        switched: &str,
        load_ms: u64,
    ) -> common_web::Reply {
        let engine_name = combo.pack.clone();
        let out = match route::rewrite_model(body, &engine_name) {
            Some(rewritten) => route::forward(&self.cfg, &combo.via, "/v1/chat/completions", rewritten.as_bytes()),
            None => return served(400, &common_json::error_object("no `model` field to rewrite"), "no", 0),
        };
        match out {
            Ok((code, bytes)) => served(code, &String::from_utf8_lossy(&bytes), switched, load_ms),
            // The box named in the row, and nothing else: a failure that mentioned another
            // machine would be the failover this router refuses to do. The switch facts are
            // passed through — a 502 that says "no switch happened" after a 55 s switch is a
            // false statement about the thing the caller is waiting for.
            Err(e) => served(502, &common_json::error_object(&e), switched, load_ms),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> String {
        let dir = std::env::temp_dir().join(format!("llmhub-{}", std::process::id()));
        std::fs::create_dir_all(&dir).ok();
        dir.join(name).to_string_lossy().to_string()
    }

    fn body_of(r: common_web::Reply) -> String {
        String::from_utf8_lossy(&r.body).to_string()
    }

    #[test]
    fn a_probe_writes_a_state_file_the_status_and_page_paths_can_read() {
        // The two halves of the service meet only through this file, so the round trip
        // *is* the contract: a page that cannot parse what the prober wrote is a page
        // that says "no probe yet" forever, which is indistinguishable from a fresh box.
        let eps = tmp("endpoints.json");
        std::fs::write(
            &eps,
            "{\"endpoints\":[{\"id\":\"nowhere\",\"name\":\"nowhere\",\"baseUrl\":\"http://127.0.0.1:1/v1\"}]}",
        )
        .expect("writable");
        let state = tmp("state.json");
        let _ = std::fs::remove_file(&state);
        assert_eq!(cmd_probe(&eps, &state, "curl", 1), 0);
        let text = std::fs::read_to_string(&state).expect("written");
        assert!(text.contains("\"generatedUnix\""), "{text}");
        let cards = snapshot::read_json(&text);
        assert_eq!(cards.len(), 1);
        // Nothing listens on port 1, so the card must *say* that rather than being
        // absent from the file or silently empty.
        assert_eq!(cards[0].id, "nowhere");
        assert!(cards[0].error.is_some(), "{:?}", cards[0]);
        // And the same file answers both routes.
        assert_eq!(handle("/state", &state).status, 200);
        assert_eq!(handle("/", &state).status, 200);
        assert_eq!(cmd_status(&state), 0);
    }

    #[test]
    fn the_page_and_the_state_route_answer_from_the_same_file() {
        let state = tmp("state2.json");
        std::fs::write(
            &state,
            "{\"generatedUnix\":1000000600,\"cards\":[{\"id\":\"strata\",\"name\":\"services2\",\"note\":\"\",\"baseUrl\":\"https://strata.int/v1\",\"modelsUrl\":\"https://strata.int/v1/models\",\"propsUrl\":\"https://strata.int/props\",\"modelsHttp\":\"200\",\"propsHttp\":\"200\",\"askedUnix\":1000000600,\"keptSinceUnix\":null,\"error\":null,\"models\":[{\"id\":\"m\",\"contextWindow\":262144,\"contextSource\":\"v1/models meta.n_ctx\",\"input\":[\"text\"],\"inputSource\":\"x\",\"reasoning\":true,\"reasoningSource\":\"y\",\"loaded\":null}]}]}",
        )
        .expect("writable");
        let html = handle("/", &state);
        assert_eq!(html.status, 200);
        assert!(html.content_type.starts_with("text/html"), "{}", html.content_type);
        assert!(body_of(html).contains("262,144"));
        let json = handle("/state", &state);
        assert_eq!(json.status, 200);
        assert!(body_of(json).contains("\"contextWindow\":262144"));
        // And a route that is neither is a 404, not an empty 200: a page that 200s on a
        // typo is a page a check reads as healthy.
        assert_eq!(handle("/nope", &state).status, 404);
    }

    #[test]
    fn a_missing_state_file_is_said_not_invented() {
        // Empty, and *saying* so: a page that renders a bare heading on a box where the
        // prober has never run looks like a fleet that runs nothing, and a feed that
        // answers 200 `{}` looks the same to a check.
        let missing = "/nonexistent/llm-hub-state.json";
        assert!(body_of(handle("/", missing)).contains("has not written a state file"));
        assert_eq!(handle("/state", missing).status, 503);
        assert_eq!(cmd_status(missing), 1);
    }

    #[test]
    fn an_endpoint_file_with_no_usable_row_is_a_failure_not_an_empty_hub() {
        // A hub that wrote an empty state file would render as "the network runs no
        // models", which is a claim about the fleet and not about a broken config.
        let eps = tmp("empty.json");
        std::fs::write(&eps, "{\"endpoints\":[{\"id\":\"nope\"}]}").expect("writable");
        let state = tmp("state3.json");
        assert_eq!(cmd_probe(&eps, &state, "curl", 1), 1);
        assert!(std::fs::metadata(&state).is_err(), "and it wrote nothing");
    }

    #[test]
    fn a_dead_endpoint_is_one_line_about_the_failure_rather_than_silence() {
        // The journal is the only place most operators will look, and `--probe` exiting
        // 0 with a dead engine is deliberate (module header), so the sentence naming the
        // failure has to be in what it printed.
        let eps = tmp("dead.json");
        std::fs::write(
            &eps,
            "{\"endpoints\":[{\"id\":\"nowhere\",\"baseUrl\":\"http://127.0.0.1:1/v1\"}]}",
        )
        .expect("writable");
        let state = tmp("state4.json");
        let hub = snapshot::probe_all(&endpoints::load(&eps).expect("loads"), &[], "curl", 1, 1000000600);
        assert_eq!(cmd_probe(&eps, &state, "curl", 1), 0);
        let line = card_line(&hub.cards[0], 1000000600);
        assert!(line.contains("nowhere"), "{line}");
        assert!(line.contains("HTTP"), "{line}");
        assert!(line.contains("error:"), "{line}");
        // And the summary counts what was carried, because "0 of 1 answered" is the
        // sentence that belongs next to a kept answer.
        assert!(summary(&hub).contains("0 of 1"), "{}", summary(&hub));
    }

    #[test]
    fn a_non_loopback_bind_is_refused_before_anything_listens() {
        // The whole point of the gate is that it is a predicate `main` checks without
        // binding, so the assertion is about the predicate rather than a socket.
        assert!(is_loopback("127.0.0.1"));
        assert!(is_loopback("[::1]:8197"));
        assert!(!is_loopback("0.0.0.0"));
        assert!(!is_loopback("10.3.1.20"));
        assert!(!is_loopback("127.example.com"));
    }
}
