//! The hub's own request path: name a row, run the guards (the queue, the controller's lock,
//! the readiness wait), and deliver the answer — whole, or relayed as the engine sends it.
//!
//! `Router` itself and its queue are declared in `main.rs`, because the depth is a flag's
//! value there and the struct is what the modes build; the *decisions* this module owns are
//! the row a name selects, the refusal when a name does not select one, and which delivery
//! runs. `route.rs` owns the box's half of the same request (the ssh, the queue verb, the
//! forward to the door) and `plan.rs` owns the menu, so a name's meaning, the switch, and
//! the answer each have one home and one file to be wrong in.
//!
//! The methods are `pub` rather than the crate-root default: this impl lives in a module now,
//! and the routing table in `main.rs` is not its child.
use crate::Router;
use crate::plan;
use crate::route;
use crate::read_state;
use std::net::TcpStream;
use crate::Outcome;
use crate::Route;

impl Router {
    /// Put one box into the state one row asks for, and wait until the engine behind it
    /// answers. Shared by `/v1/chat/completions` and `/models/load` on purpose: the queue
    /// depth, the controller's lock and the readiness wait are the endpoint's rules, not one
    /// request shape's, and a client that loads a model before it sends a message must not be
    /// able to step outside them. Nothing here chooses a box (`route::resolve` already refused
    /// to) and nothing here waits longer than the cost the menu publishes.
    pub fn attempt(&self, combo: &plan::Combo) -> Outcome {
        if !combo.switchable {
            // Nothing to switch: the box's own unit started this engine, so the row is
            // servable as it stands, and no ssh is asked.
            return Outcome::Ready("no".to_string(), 0);
        }
        let depth = std::sync::atomic::AtomicUsize::new(0);
        let q = self.queue();
        let guard = match q.as_ref() {
            Some(q) => q,
            None => return Outcome::NoQueue,
        };
        match guard.admit(&combo.box_id, &depth) {
            route::Admit::Full(b, n) => {
                let msg = format!(
                    "{b} has {n} requests already waiting for a model switch and its depth is {}; refused rather than queueing more",
                    self.queue_depth
                );
                return Outcome::Full(msg);
            }
            route::Admit::In => {}
        }
        let outcome = route::ensure(&self.cfg, &combo);
        guard.release(&combo.box_id);
        let (switched, load_ms) = match outcome {
            route::Loaded::Already => ("no", 0u64),
            route::Loaded::Switched(ms) => ("yes", ms),
            route::Loaded::Busy(e) => return Outcome::Busy(e),
            route::Loaded::Failed(e) => return Outcome::Failed(e),
        };
        // "Started" is not "loaded": the model still has to read its weights before anything
        // answers on the port, and forwarding into that window is a connection failure reported
        // against a healthy engine. The budget is the cold-load cost already on the menu, plus
        // a margin for the rest of start-up.
        let budget = if switched == "yes" {
            combo.load_ms / 1000 + 90
        } else {
            20
        };
        if let Err(e) = route::wait_ready(&self.cfg, &combo.via, budget) {
            return Outcome::Timeout(
                format!("{} is loading and did not answer in time: {}", combo.key, e),
                switched.to_string(),
                load_ms,
            );
        }
        Outcome::Ready(switched.to_string(), load_ms)
    }

    pub fn queue(&self) -> std::sync::MutexGuard<'_, Option<route::Queue>> {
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
    pub fn rows(&self, state_path: &str) -> Vec<plan::Row> {
        plan::join(&self.combos, &read_state(state_path))
    }

    /// The menu, as the dialect every client of this endpoint reads it — `plan::items` owns
    /// the shape and why each field is there (`meta.n_ctx` per row, `architecture.input_modalities`,
    /// `status.value` in llama's vocabulary, and the hub's own provenance next to them).
    /// What is left out is deliberate: an unreported window is absent, never zero, because the
    /// fallback in every client that reads this is a documented default rather than a refusal.
    pub fn menu(&self, state_path: &str) -> common_web::Reply {
        let cards = read_state(state_path);
        let rows = plan::join(&self.combos, &cards);
        let items = plan::items(&rows, &plan::unplanned(&self.combos, &cards));
        common_web::Reply::json(
            200,
            &common_json::emit(
                &common_json::object(
                    vec![
                        ("object".to_string(), common_json::string("list")),
                        ("data".to_string(), common_json::array(items)),
                    ],
                ),
                0,
            ),
        )
    }

    /// The dialect's load verb: name a row, put that box into the state the row asks for, and
    /// report what that cost — without answering for the model.
    ///
    /// It exists because the request path made the switch on its own, and a client that can
    /// browse models but cannot load one discovers that half a minute into a completion, when
    /// the switch is already inside it. The guards are the completion's, unmodified: the queue
    /// depth, the controller's lock, the readiness wait, and the refusal to touch any box but
    /// the named one.
    ///
    /// There is no `/models/unload`, and there will not be one: `docs/llm-hub.md` §8's rule is
    /// that nothing ever unloads to save a card, because the alternative to a resident pack is
    /// a 55 s surprise for whoever asks next. Freeing the GPU is not a service anyone here wants,
    /// and a client that can request it can turn a working endpoint into a cold one.
    pub fn load(&self, state_path: &str, req: &common_web::Request) -> common_web::Reply {
        if req.method != "POST" {
            return common_web::Reply::json(405, "{\"error\":\"/models/load is a POST\"}");
        }
        // The body's `model` field, in llama.cpp's own form (`{"model": "<name>"}`): a
        // qualified menu id resolves to one row and a bare one is refused unless exactly one
        // row answers it, which is `route::resolve` — the same resolver the completion path
        // uses, so the two cannot disagree about what a name means.
        let body = req.body_text();
        let want = match common_json::parse(&body) {
            Ok(doc) => doc.get("model").and_then(|j| j.as_str()).unwrap_or("").to_string(),
            Err(e) => return common_web::Reply::json(400, &common_json::error_object(&format!("unreadable JSON body: {e}"))),
        };
        let combo = match route::resolve(&want, &self.rows(state_path)) {
            route::Decision::Serve(c) => c,
            route::Decision::Refuse(m) => {
                // 404 rather than a guess, and the reason carries the menu: a typo is one
                // round trip rather than a bug report.
                return common_web::Reply::json(404, &common_json::error_object(&m));
            }
        };
        let answered = |code: u16, payload: &str, switched: &str, load_ms: u64| {
            common_web::Reply::json(code, payload)
                .header("x-served-by", &combo.box_id)
                .header("x-model-loaded", &combo.pack)
                .header("x-switched", switched)
                .header("x-load-ms", &load_ms.to_string())
        };
        match self.attempt(&combo) {
            Outcome::Ready(switched, load_ms) => {
                let mut pairs: Vec<(String, common_json::Json)> = vec![
                    ("success".to_string(), common_json::boolean(true)),
                    ("model".to_string(), common_json::string(&combo.key)),
                    ("switched".to_string(), common_json::string(&switched)),
                    ("load_ms".to_string(), common_json::number_from_int(load_ms)),
                ];
                if !combo.switchable {
                    // The truth this row deserves: nothing was asked of the box, because its
                    // own unit started the engine that runs this pack.
                    pairs.push(
                        (
                            "note".to_string(),
                            common_json::string("this row's engine is started by its own unit; the box was not asked to do anything"),
                        ),
                    );
                }
                return answered(
                    200,
                    &common_json::emit(&common_json::object(pairs), 0),
                    switched.as_str(),
                    load_ms,
                );
            }
            Outcome::Full(reason) => return answered(429, &common_json::error_object(&reason), "no", 0),
            Outcome::Busy(e) => return answered(409, &common_json::error_object(&e), "no", 0),
            Outcome::Failed(e) => return answered(502, &common_json::error_object(&e), "no", 0),
            Outcome::NoQueue => return answered(500, "{\"error\":\"router has no queue\"}", "no", 0),
            Outcome::Timeout(reason, switched, load_ms) =>
                return answered(504, &common_json::error_object(&reason), switched.as_str(), load_ms),
        }
    }

    /// A `Reply` stamped with the row's own facts. One method rather than a closure inside
    /// each route, so an answer and a refusal cannot disagree about which box served them
    /// — the four headers are the whole contract of `x-served-by`, and `send_stream` puts the
    /// same facts on a streaming head through `facts` below.
    pub fn served(&self, code: u16, payload: &str, combo: &plan::Combo, switched: &str, load_ms: u64) -> common_web::Reply {
        common_web::Reply::json(code, payload)
            .header("x-served-by", &combo.box_id)
            .header("x-model-loaded", &combo.pack)
            .header("x-switched", switched)
            .header("x-load-ms", &load_ms.to_string())
    }

    /// The same facts, as the pair list `common_web::StreamReply` takes.
    pub fn facts(&self, combo: &plan::Combo, switched: &str, load_ms: u64) -> Vec<(String, String)> {
        vec![
            ("x-served-by".to_string(), combo.box_id.clone()),
            ("x-model-loaded".to_string(), combo.pack.clone()),
            ("x-switched".to_string(), switched.to_string()),
            ("x-load-ms".to_string(), load_ms.to_string()),
        ]
    }

    /// The route's shared front half: name the row, and run the guards — the queue, the
    /// controller's lock, the readiness wait — through the same `attempt` the dialect's
    /// `/models/load` makes. Both halves (`send`, `send_stream`) start here, so neither a
    /// streaming client nor a loading request is a way past them, and the switch facts are
    /// produced once for whatever the answer ends up being.
    pub fn ask(&self, state_path: &str, req: &common_web::Request) -> Route {
        let body = req.body_text();
        let want = match common_json::parse(&body) {
            Ok(doc) => doc.get("model").and_then(|j| j.as_str()).unwrap_or("").to_string(),
            Err(e) => {
                return Route::Refused(
                    common_web::Reply::json(400, &common_json::error_object(&format!("unreadable JSON body: {e}"))),
                );
            }
        };
        let combo = match route::resolve(&want, &self.rows(state_path)) {
            route::Decision::Serve(c) => c,
            route::Decision::Refuse(m) => {
                // 404 rather than a guess, and the reason carries the menu.
                return Route::Refused(common_web::Reply::json(404, &common_json::error_object(&m)));
            }
        };
        let (switched, load_ms) = match self.attempt(&combo) {
            Outcome::Ready(s, ms) => (s, ms),
            Outcome::Full(msg) => return Route::Refused(self.served(429, &common_json::error_object(&msg), &combo, "no", 0)),
            Outcome::Busy(e) => {
                // A switch in flight on that box, caused by the *other* request that is
                // waiting; that is the thing to report, and it is not this request's failure.
                return Route::Refused(self.served(409, &common_json::error_object(&e), &combo, "no", 0));
            }
            Outcome::Failed(e) => {
                // The box could not be put into the state the name asked for. Report the
                // box's own words; do not try another box.
                return Route::Refused(self.served(502, &common_json::error_object(&e), &combo, "no", 0));
            }
            Outcome::NoQueue => return Route::Refused(self.served(500, "{\"error\":\"router has no queue\"}", &combo, "no", 0)),
            Outcome::Timeout(reason, s, ms) =>
                return Route::Refused(self.served(504, &common_json::error_object(&reason), &combo, s.as_str(), ms)),
        };
        Route::Go(combo.clone(), body.clone(), switched.clone(), load_ms)
    }

    /// The only route that can change anything: name the row, get that row.
    pub fn completion(&self, state_path: &str, req: &common_web::Request) -> common_web::Reply {
        if req.method != "POST" {
            return common_web::Reply::json(405, "{\"error\":\"/v1/chat/completions is a POST\"}");
        }
        match self.ask(state_path, req) {
            Route::Refused(reply) => reply,
            Route::Go(combo, body, switched, load_ms) => self.send(&combo, &body, switched.as_str(), load_ms),
        }
    }

    pub fn send(
        &self,
        combo: &plan::Combo,
        body: &str,
        switched: &str,
        load_ms: u64,
    ) -> common_web::Reply {
        // The engine's own name for the model when it has one (`Combo::model_id`): a
        // pack id is the box's name for a row, and an engine is free to call the same model
        // something else — Magnitude calls it after the GGUF, and refuses anything else with
        // `model_not_found` (measured through the door, 2026-12-08).
        let engine_model = if combo.model_id.is_empty() { &combo.pack } else { &combo.model_id };
        let rewritten = match route::rewrite_model(body, engine_model) {
            None => {
                return self.served(400, &common_json::error_object("no `model` field to rewrite"), combo, "no", 0);
            }
            Some(r) => r,
        };
        match route::forward(&self.cfg, &combo.via, "/v1/chat/completions", rewritten.as_bytes()) {
            Err(e) => self.served(502, &common_json::error_object(&e), combo, switched, load_ms),
            // The engine's own status and body: the row's facts say which box they came from,
            // and the `x-switched`/`x-load-ms` pair says what it cost to get there.
            Ok((code, bytes)) => self.served(code, &String::from_utf8_lossy(&bytes), combo, switched, load_ms),
        }
    }

    /// The streaming half of the same route: the same rewrite, the same door, the same facts —
    /// the answer is *relayed* as the engine sends it rather than collected and sent, so this
    /// half owns the socket and ends it, and returns only what the journal should say. A
    /// refusal is still answered through the socket with the same `Reply` the buffered route
    /// would have produced, because it is a decision about the request rather than an answer.
    pub fn completion_stream(&self, state_path: &str, req: &common_web::Request, mut stream: TcpStream) -> Result<(), String> {
        if req.method != "POST" {
            let reply = common_web::Reply::json(405, "{\"error\":\"/v1/chat/completions is a POST\"}");
            if let Err(e) = reply.send(&mut stream) {
                return Err(format!("{e}"));
            }
            return Ok(());
        }
        match self.ask(state_path, req) {
            Route::Refused(reply) => {
                if let Err(e) = reply.send(&mut stream) {
                    return Err(format!("{e}"));
                }
                return Ok(());
            }
            Route::Go(combo, body, switched, load_ms) => {
                if let Err(e) = self.send_stream(&combo, &body, switched.as_str(), load_ms, stream) {
                    return Err(e);
                }
                return Ok(());
            }
        }
    }

    pub fn send_stream(
        &self,
        combo: &plan::Combo,
        body: &str,
        switched: &str,
        load_ms: u64,
        mut stream: TcpStream,
    ) -> Result<(), String> {
        let engine_model = if combo.model_id.is_empty() { &combo.pack } else { &combo.model_id };
        let rewritten = match route::rewrite_model(body, engine_model) {
            None => {
                let reply = self.served(400, &common_json::error_object("no `model` field to rewrite"), combo, "no", 0);
                if let Err(e) = reply.send(&mut stream) {
                    return Err(format!("{e}"));
                }
                return Ok(());
            }
            Some(r) => r,
        };
        match route::pump(&self.cfg, &combo.via, "/v1/chat/completions", rewritten.as_bytes(), self.facts(combo, switched, load_ms), stream) {
            route::Pumped::Answered => { return Ok(()); }
            // The hub already answered with its own 502 (`pump` writes it, with the same
            // facts on the head), so the string is for the journal and not for the client.
            route::Pumped::Own(e) => { return Err(e); }
            // Half an answer reached the client and the head already promised a body: a 502
            // written now would be a second head on a socket that is already mid-answer, so
            // the truncation is a log line, not a response.
            route::Pumped::Truncated(e) => { return Err(e); }
        }
    }
}
