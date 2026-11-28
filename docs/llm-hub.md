# The inference inventory — `llm.int.leighhack.org`

Built and wired on **2026-11-28**, and **not yet deployed**: the units exist
(`machines/services1/services/llm-hub.nix`, `infra.llmHub.enable = true`), the crate and its
guard compile, and **no unit has run on any machine** — no generation carrying them has been
switched, so `llm.int.leighhack.org` does not resolve. That is a narrower statement than
"untested": the whole loop was run **by hand** against the live engines with the
flake-rendered endpoint file, and §7 is that receipt.

Every number below was measured on 2026-11-28 from services1 through the front door; the
phrase "measured" means exactly that. Everything else is a design decision, and says so.

The one question it answers: **what models do we have, and what is the largest context
each one takes?** — where "have" means *an engine answers `GET /v1/models` for it right
now*, and the answer is keyed to the endpoint that served it, not to the model.

* The service: `machines/services1/services/llm-hub.nix` (units, paths, port, account).
* The crate: `crates/llm-hub` — `endpoints.rs` (what to ask), `snapshot.rs` (one pass, and
  the state file that survives a restart), `page.rs` (the HTML), `main.rs` (the three
  modes, the loopback gate, the atomic write).
* The reader: `crates/common-rs/llm` — the two dialects, `/props`, and the provenance
  field every number rides with. Shared with `crates/pi-agent-sync` (AGENTS.md rule 2).
* The rows: `common/llm-hub-endpoints.nix`; the guard:
  `common/check-llm-hub-endpoints.nix`.
* The verbs: `just llm-hub-probe`, `just llm-hub-status`, `just llm-hub-door`.

---

## 1. What the engines said when asked (measured 2026-11-28 19:46 UTC, from services1)

`GET https://<name>.int.leighhack.org/v1/models`, then `/props`, through the front door,
which is what injects the engine key (`common/nginx/front-door.nix`'s `strataBearer`) —
neither this crate nor any of its units holds an LLM credential.

| Door name | Card (`common/llm-hub-endpoints.nix`) | `/v1/models` id | `meta.n_ctx` | `input_modalities` | `status.value` | `/props` `n_ctx` | `modalities.vision` | `<think>` in template |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `strata.int` | services2 — RTX 3060 | `qwen3.8-flash-next-coder-iq1m` | **262144** | text, image | loaded | 262144 | true | yes |
| `strata2.int` | aibox — Radeon iGPU | `qwen3.8-flash-next-iq2xs` | **262144** | text | loaded | 262144 | false | yes |
| `strata3.int` | services3 — GTX 1080 Ti | `qwen3.8-flash-next-coder-iq1m` | **131072** | text | loaded | 131072 | false | yes |

Four facts come out of that table, and none of them is guessable from the flake:

1. **The same model id answers on two cards with two different context windows** —
   services2 and services3 both serve `qwen3.8-flash-next-coder-iq1m`, at 262144 and
   131072. That single fact decides the shape of everything here: **a card is keyed by
   endpoint, never by model id**, in the state file, in the page and in the guard. A hub
   that keyed on the id would show one row and lose the only comparison the page exists
   to make.
2. **Only services2 reports an image modality**, and it reports it in both places
   (`architecture.input_modalities` and `/props modalities.vision`). "Which of our engines
   can read a picture" is therefore a discovered fact with two independent sources, not a
   line in a config.
3. All three templates carry `<think>`, so **reasoning is `true` everywhere** — and the
   reason it is read from the *template* rather than from `reasoning_format` is in
   `crates/common-rs/llm`'s `props_from`: on these engines `reasoning_format` is a
   request-parsing knob, not a capability.
4. The `chat_template` is ~10 KB per engine (9993 characters as measured). The reader
   tests it for one substring and never echoes it, which is the only reason asking it is
   cheap.

### `/props` lives at the origin, not under `/v1`

Measured in the same pass, on all three engines: **`/props` → 200 and `/v1/props` → 404.**
That is why `common-rs/llm::model_list_url` and `::props_url` are one pair of functions
rather than one: a hub that derived `/props` from the model-list prefix would print a
source line — `default_generation_settings.n_ctx` — for a request that never ran.
`common/pi-endpoints.nix` already had to carry a `probeRoot` for the same reason.

Today `/props`'s `n_ctx` agrees with `/models`'s `meta.n_ctx` on all three engines, which
is exactly why the one-direction rule needs a test and not a shrug: an agreement is not
the same thing as a tie. `apply_props` fills a model the list left blank and **never
overwrites one the list filled** (`props_completes_a_model_the_list_left_blank_and_never_overwrites_one_it_filled`),
because a `/props` number describes *whatever that engine happens to have loaded right
now* — a fact about the process's moment, which is the class of fact `docs/pi-agent-models.md`
is about.

---

## 2. Why a crate, when `pi-agent-sync` already read this

`pi-agent-sync` already asked every engine `/v1/models` and `/props` and wrote pi's
`models.json`. When the page needed the same answers, there were two options: copy the
reader, or share it. The history that decides it is `docs/pi-agent-models.md`: a
hand-written copy of these facts existed under pi's name on four boxes and **every class
of it had already drifted** — aibox reported 262144 against its file's 131072, and one row
named a model no engine served.

So `crates/common-rs/llm` is the reading — transport, both dialects, the fill, the
per-field provenance — and what stayed with each caller is *policy*:

| | `pi-agent-sync` | `llm-hub` |
| --- | --- | --- |
| Unusable ask | keep the previous list, silently | keep the previous list, **and print its age** |
| Output | one merged `models.json` per box, for pi | one state file, rendered as HTML and as `/state` |
| Failure it optimises against | a dead socket erasing a good answer | a stale number reading as a fresh one |

The Slack bot's engine probe (`crates/slack-agent/src/engine.rs`) was **not** folded in:
it ranks candidates for a chat turn and needs only model ids, so the shared reader would
have acquired a failover-order policy neither of the two real callers has a use for.

**The crane trap this crossed** (`common/pi-agent.nix`): `CRANE.crate`'s `sharedCrates`
list is transitive and hand-maintained, so `pi-agent-sync` now lists `["json" "llm"
"service"]`. `cargo test` cannot see a wrong list — it always sees the real workspace — so
the only check is the Nix build (`cannot find function … in crate common_llm`).
`crates/llm-hub`'s own list is `["json" "llm" "service" "web"]`.

---

## 3. What the page claims, and how it keeps that claim honest

Plain HTML from `common-rs/web`, not a Dioxus bundle: every number here is learned at run
time, so there is nothing for a client-side app to compute, and a bundle would only add a
build step between a person and the answer. The layout keeps `network-status`'s discipline
— one card per endpoint, and under every number a dimmed line naming the **field it came
out of**:

```
max context   262,144   v1/models meta.n_ctx
input         text, image   v1/models architecture.input_modalities
reasoning     yes   /props chat_template <think>
state         loaded   v1/models status.value
```

Above the models, the card's own evidence: the two URLs, each one's HTTP status, the
failure text if there was one, and **when**. Those are state, not a config lookup — a card
that carried only numbers could not distinguish "this engine says 131072" from "we asked
somewhere else".

Three rules the tests hold:

* **Unreported is not `false` and not zero.** A context window nobody reported prints
  `not reported`; `loaded` from an Ollama-style list prints `unknown`, because that
  dialect has no status field and printing `no` would accuse an engine of not running on
  the evidence that it failed to say. The same three-valued rule survives the state-file
  round trip (`three_valued_fields_survive_the_round_trip`).
* **A page's clock is the file's clock.** Ages are rendered against the snapshot's
  `generatedUnix`, not the wall clock, so the page describes one measurement rather than
  ageing itself out from under it.
* **A carried answer says so.** If a pass could not be used, the card keeps the previous
  models, sets `keptSinceUnix`, and prints *"models below are from 20 min — this ask
  returned no model list, and an empty page is not the truth about an engine that is
  loading."* Both halves are asserted together
  (`a_dead_ask_carries_the_previous_models_and_says_when_they_were_measured`), and that
  test asks a dead socket rather than trusting a hand-built struct.

That last rule is not theoretical. During this work the front door answered **502 for
`/props` on `strata.int` while `/v1/models` on the same name answered 200 seconds
apart** — the door's own page, `check the error log`, from an engine that was alive. A
page that re-asked on demand would have shown that moment as an engine with nothing to
show; the hub shows the last good numbers and their age, which is the same distinction
`Report::usable()` makes for pi.

`/state` serves the same snapshot as JSON, with the same source fields, so the page a
person reads and the feed a check reads cannot disagree (gatus watches `/state`:
`common/monitoring-endpoints.nix`).

---

## 4. Two units, one file, and the port

* `llm-hub-probe.service` (+ `.timer`, 5 min) — asks everyone, writes
  `/var/lib/llm-hub/state.json` atomically (temp + rename: the server reads that file on
  every request, so a half-written one would be a page with half a fleet on it), prints
  one line, **exits 0 with dead endpoints on purpose**: a non-zero exit from a timer is a
  failed unit whose only effect is to bury the sentence naming the dead engine.
* `llm-hub.service` — `GET /` and `GET /state`, reading the file per request. No shared
  memory between the two modes, so a probe pass wedged on a dead engine cannot take the
  page down, which is the moment someone is most likely to be looking at it.

Both run as one static system account, `llm-hub`, because they share that file: two
`DynamicUser` units are two uids, so the page would either read nothing or the directory's
ownership would flap between starts — and "reads nothing" renders as *"no model reported"*,
the one false statement this crate goes out of its way not to make. (Compare
`machines/gw/network-status.nix` + `conntrack-reader.nix` for the other half of the rule:
a unit that owns its own files may be dynamic.)

**Port 8197**, loopback only: 8191–8195 are `hackspace-mcp`, the agent health socket, the
voice gateway, `slack-agent listen` and the wake listener on this box, and 8196 is
`otbr-agent`'s REST port (`machines/services1/services/thread-router.nix`) — parked, but a
collision discovered when Thread is switched on is a bad day to discover anything. The bind
is refused in two places: a module assertion (so a wrong bind is a build failure rather
than a unit exiting 2 at start) and `common_service::is_loopback` in the binary, which
parses an address rather than matching a prefix (`127.example.com` is refused).

Why loopback, in one sentence: the engines are reached *via* the door, which injects the
shared `strata_api_key`, so a hub answering the LAN would be a second, ungated path to
whatever that key can read. `llm.int.leighhack.org` is an `origin` row in
`common/front-door.nix` and a name in `common/int-dns.nix`; its vhost is
`CONFIG.ROUTER_ONLY`, and the LAN ACL is on the door.

---

## 5. The guard, and what a green one does not prove

`common/check-llm-hub-endpoints.nix` runs at three entry points — `just check-eval` (so
the router can run it), a `flake.nix` check, and a module assertion in the service — one
implementation, because a guard that runs in one place is a guard that is not running
(`common/radio-tables.nix` is the precedent). It refuses:

* a row whose host is not a `*.int.leighhack.org` label in `common/int-dns.nix` — the
  router would not answer it, and the card's failure would look exactly like an engine
  being down;
* a row the door does not serve, and a door row that does not `strataBearer` (the hub has
  no key, so that case is a **401 wearing a dead-engine costume**);
* duplicate ids, and the same URL twice.

Both halves of "refuses" were checked by mutation: a row named `ghost` produced the
`int-dns` sentence, and repeating `services3` produced both duplicate sentences
(`docs/nix-dev-workflow.md`'s rule that a guard must be seen to bite).

What it cannot see, by design: that an engine is up, that it reports a model, or what its
context window is. A build that asked a socket would be AGENTS.md rule 22's forbidden
eval-and-build, and the router could no longer run the check. `just llm-hub-status`
answers the live half, and `just llm-hub-door` proves the whole path — DNS, door, origin
vhost, loopback socket — from any box on the LAN.

---

## 6. Two tables of endpoint URLs, which is a debt, written down

`common/llm-endpoints.nix` (chat failover: an order, plus pi's request vocabulary) and
`common/llm-hub-endpoints.nix` (a display name, one line of provenance, a URL) hold the
same three addresses. That is deliberate: the hub's file is not a status page for chat's
failover list, and copying the whole endpoint row would put a thinking-style map on a
wall. But two tables that must agree are exactly the kind of pair this repo usually
merges, and the only thing keeping them honest today is that **a drifted address fails in
front of someone** — a red card on the page and, if the name leaves the DNS table, a
refused build. The merge that would be safe is to make the hub's renderer read
`common/llm-endpoints.nix` and add only `name`/`note`, which is what `common/pi-endpoints.nix`
already does for `name`/`baseUrl`. Open in `docs/follow-ups.md`.

`strata-zen3` (`llm.ai.chrisdell.info`) is deliberately **absent**: it is off-network by
design, several boxes have no route to it, and a card that is red because of a routing
decision nobody is making is the same noise as `firewall.int`'s dead upstream — a check
that is red by design teaches people to ignore the board.

---

## 7. Receipt: the whole loop, run by hand (2026-11-28 20:02 UTC, on services1)

Not a deployment — the prober and the server, run as the operator, with the file the flake
actually renders, writing to `/tmp`. It is the proof that the two units have nothing left to
discover about each other:

```
$ BIN=$(nix build --no-link --print-out-paths \
    .#nixosConfigurations.services1.config.infra.llmHub.package)/bin/llm-hub
$ EP=$(nix build --no-link --print-out-paths \
    '.#nixosConfigurations.services1.config.environment.etc."llm-hub/endpoints.json".source')
$ $BIN --probe --endpoints $EP --state /tmp/llm-hub-state.json \
       --curl /run/current-system/sw/bin/curl --timeout 25
llm-hub: 3 of 3 endpoints answered, 3 model(s) listed, 0 carried over

$ $BIN --serve --bind 127.0.0.1 --port 8199 --endpoints $EP --state /tmp/llm-hub-state.json &
GET /      -> 200 (3851 bytes)     # three cards, every number with its source line
GET /state -> 200
GET /nope  -> 404
```

The binary in that run is the one the unit will run: `ExecStart` in the rendered
`llm-hub.service` names `/nix/store/vnp6iv1hmjq4ypsyjxwfp6wmx1nnk894-llm-hub-0.1.0/bin/llm-hub`,
the same store path the manual run used — and `nixos-rebuild build --flake .#services1`
succeeded, so the units, the `llm-hub` account, the `StateDirectory`, the timer and the
origin vhost all render (the vhost reads `proxy_pass http://127.0.0.1:8197` inside
`allow 10.3.1.1; deny all;`, which is `CONFIG.ROUTER_ONLY`, and
`/etc/llm-hub/endpoints.json` is the store path `common/llm-hub-endpoints.nix` rendered).
What that does **not** prove is any of the runtime half: that systemd starts the units as
that account, that the timer fires, or that the door resolves and proxies the name. Those
are the switch's to prove.

Two things that only a real run could show:

* The page put **262,144** and **131,072** side by side under two cards carrying the *same*
  model id (`qwen3.8-flash-next-coder-iq1m`), which is the comparison the endpoint-keyed
  design exists to keep; a model-keyed hub would have shown one card and one number, chosen
  by hash order.
* `/state`'s `keptSinceUnix` was `null` on all three cards, and the summary said
  **`0 carried over`** — the honest report of a fleet that answered, which is the same
  sentence in the machine-readable shape a check reads.

And one thing a real run could not show: a **carried** answer, a 502 mid-ask, or an engine
loading a model. Those are the paths §3's tests cover against a dead socket and the captured
front-door page, and they stay the part of this that has never met the real door.
