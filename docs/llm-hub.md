# The inference router — `llm.int.leighhack.org`

Built on **2026-11-28** as an inventory, **deployed on 2026-11-30 on `gw`** as a router: `machines/gw/llm-hub.nix` (`infra.llmHub.enable = true`), running `--route`, and `llm.int.leighhack.org` is a `direct` row on the door (`common/front-door.nix`) instead of an origin one. It offers four pseudo-models (§8) and switches services2's single RTX 3060 between two of them on request, so Qwen Coder and Inkling 2 Mini are both reachable at one endpoint even though only one of them is ever resident.

§1–§7 are the inventory half as designed on the 28th — where "measured" still means measured *then*, from services1 through the front door — and §8 is the deployed router and what real traffic corrected in it. The Inkling numbers (decode, prefill, batch, what DSpark and `--turbo-max` actually do) are in `docs/work-log-2026-11.md`; a design doc keeps the decisions, not the sweep.

* The service: `machines/gw/llm-hub.nix` (units, paths, port, account), `machines/services2/llm-node.nix` (what the other end of the hop may run, and why the account is not the boundary), `common/llm-hub-identity.nix` (the key, and why it is not the hop key).
* The crate: `crates/llm-hub` — `endpoints.rs` (what to ask), `snapshot.rs` (one pass, and the state file that survives a restart), `page.rs` (the HTML), `plan.rs` (the menu), `route.rs` (the switch, the readiness wait, the forward), `main.rs` (the modes, the loopback gate, the atomic write).
* The other end: `crates/llm-node` — one engine at a time on one card, and a record of which.
* The reader: `crates/common-rs/llm` — the two dialects, `/props`, and the provenance field every number rides with. Shared with `crates/pi-agent-sync` (AGENTS.md rule 2).
* The rows: `common/llm-hub-endpoints.nix` (what the probe asks) and `common/llm-plans.nix` (what the menu offers, and the address each box is dialled at); the guards: `common/check-llm-hub-endpoints.nix`, `common/check-llm-plans.nix`.
* The verbs: `just llm-hub-probe`, `just llm-hub-status`, `just llm-hub-door`.

The one question the inventory half answers: **what models do we have, and what is the largest context each one takes?** — where "have" means *an engine answers `GET /v1/models` for it right now*, and the answer is keyed to the endpoint that served it, not to the model. The router half adds the second question a person actually has: **which name do I put in `model` to get it** — and that is the pseudo-model id, §8.

---

## 1. What the engines said when asked (measured 2026-11-28 19:46 UTC, from services1)

`GET https://<name>.int.leighhack.org/v1/models`, then `/props`, through the front door, which is what injects the engine key (`common/nginx/front-door.nix`'s `strataBearer`) — neither this crate nor any of its units holds an LLM credential.

| Door name | Card (`common/llm-hub-endpoints.nix`) | `/v1/models` id | `meta.n_ctx` | `input_modalities` | `status.value` | `/props` `n_ctx` | `modalities.vision` | `<think>` in template |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `strata.int` | services2 — RTX 3060 | `qwen3.8-flash-next-coder-iq1m` | **262144** | text, image | loaded | 262144 | true | yes |
| `strata2.int` | aibox — Radeon iGPU | `qwen3.8-flash-next-iq2xs` | **262144** | text | loaded | 262144 | false | yes |
| `strata3.int` | services3 — GTX 1080 Ti | `qwen3.8-flash-next-coder-iq1m` | **131072** | text | loaded | 131072 | false | yes |
| `qwen4.int` | services4 — no GPU, CPU only | `qwen4-35b-a3b-iq1s` | **8192** | text | loaded | 8192 | false | yes |

The fourth card joined on **2026-12-04** and is the only one with no GPU behind it; its row was measured that day, not on the 28th, and both context sources agree on 8192 because `--ctx-size 8192` is the only context the unit ever sets (`machines/services4/llm-qwen4.nix`).

Four facts come out of that table, and none of them is guessable from the flake:

1. **The same model id answers on two cards with two different context windows** — services2 and services3 both serve `qwen3.8-flash-next-coder-iq1m`, at 262144 and
   131072. That single fact decides the shape of everything here: **a card is keyed by endpoint, never by model id**, in the state file, in the page and in the guard. A hub that keyed on the id would show one row and lose the only comparison the page exists to make.
2. **Only services2 reports an image modality**, and it reports it in both places (`architecture.input_modalities` and `/props modalities.vision`). "Which of our engines can read a picture" is therefore a discovered fact with two independent sources, not a line in a config.
3. All three templates carry `<think>`, so **reasoning is `true` everywhere** — and the reason it is read from the *template* rather than from `reasoning_format` is in `crates/common-rs/llm`'s `props_from`: on these engines `reasoning_format` is a request-parsing knob, not a capability.
4. The `chat_template` is ~10 KB per engine (9993 characters as measured). The reader tests it for one substring and never echoes it, which is the only reason asking it is cheap.

### `/props` lives at the origin, not under `/v1`

Measured in the same pass, on all three engines: **`/props` → 200 and `/v1/props` → 404.** That is why `common-rs/llm::model_list_url` and `::props_url` are one pair of functions rather than one: a hub that derived `/props` from the model-list prefix would print a source line — `default_generation_settings.n_ctx` — for a request that never ran. `common/pi-endpoints.nix` already had to carry a `probeRoot` for the same reason.

Today `/props`'s `n_ctx` agrees with `/models`'s `meta.n_ctx` on all three engines, which is exactly why the one-direction rule needs a test and not a shrug: an agreement is not the same thing as a tie. `apply_props` fills a model the list left blank and **never overwrites one the list filled** (`props_completes_a_model_the_list_left_blank_and_never_overwrites_one_it_filled`), because a `/props` number describes *whatever that engine happens to have loaded right now* — a fact about the process's moment, which is the class of fact `docs/pi-agent-models.md` is about.

---

## 2. Why a crate, when `pi-agent-sync` already read this

`pi-agent-sync` already asked every engine `/v1/models` and `/props` and wrote pi's `models.json`. When the page needed the same answers, there were two options: copy the reader, or share it. The history that decides it is `docs/pi-agent-models.md`: a hand-written copy of these facts existed under pi's name on four boxes and **every class of it had already drifted** — aibox reported 262144 against its file's 131072, and one row named a model no engine served.

So `crates/common-rs/llm` is the reading — transport, both dialects, the fill, the per-field provenance — and what stayed with each caller is *policy*:

| | `pi-agent-sync` | `llm-hub` |
| --- | --- | --- |
| Unusable ask | keep the previous list, silently | keep the previous list, **and print its age** |
| Output | one merged `models.json` per box, for pi | one state file, rendered as HTML and as `/state` |
| Failure it optimises against | a dead socket erasing a good answer | a stale number reading as a fresh one |

The Slack bot's engine probe (`crates/slack-agent/src/engine.rs`) was **not** folded in: it ranks candidates for a chat turn and needs only model ids, so the shared reader would have acquired a failover-order policy neither of the two real callers has a use for.

**The crane trap this crossed** (`common/pi-agent.nix`): `CRANE.crate`'s `sharedCrates` list is transitive and hand-maintained, so `pi-agent-sync` now lists `["json" "llm" "service"]`. `cargo test` cannot see a wrong list — it always sees the real workspace — so the only check is the Nix build (`cannot find function … in crate common_llm`). `crates/llm-hub`'s own list is `["json" "llm" "service" "web"]`.

---

## 3. What the page claims, and how it keeps that claim honest

Plain HTML from `common-rs/web`, not a Dioxus bundle: every number here is learned at run time, so there is nothing for a client-side app to compute, and a bundle would only add a build step between a person and the answer. The layout keeps `network-status`'s discipline — one card per endpoint, and under every number a dimmed line naming the **field it came out of**:

```
max context   262,144   v1/models meta.n_ctx
input         text, image   v1/models architecture.input_modalities
reasoning     yes   /props chat_template <think>
state         loaded   v1/models status.value
```

Above the models, the card's own evidence: the two URLs, each one's HTTP status, the failure text if there was one, and **when**. Those are state, not a config lookup — a card that carried only numbers could not distinguish "this engine says 131072" from "we asked somewhere else".

Three rules the tests hold:

* **Unreported is not `false` and not zero.** A context window nobody reported prints `not reported`; `loaded` from an Ollama-style list prints `unknown`, because that dialect has no status field and printing `no` would accuse an engine of not running on the evidence that it failed to say. The same three-valued rule survives the state-file round trip (`three_valued_fields_survive_the_round_trip`).
* **A page's clock is the file's clock.** Ages are rendered against the snapshot's `generatedUnix`, not the wall clock, so the page describes one measurement rather than ageing itself out from under it.
* **A carried answer says so.** If a pass could not be used, the card keeps the previous models, sets `keptSinceUnix`, and prints *"models below are from 20 min — this ask returned no model list, and an empty page is not the truth about an engine that is loading."* Both halves are asserted together (`a_dead_ask_carries_the_previous_models_and_says_when_they_were_measured`), and that test asks a dead socket rather than trusting a hand-built struct.

That last rule is not theoretical. During this work the front door answered **502 for `/props` on `strata.int` while `/v1/models` on the same name answered 200 seconds apart** — the door's own page, `check the error log`, from an engine that was alive. A page that re-asked on demand would have shown that moment as an engine with nothing to show; the hub shows the last good numbers and their age, which is the same distinction `Report::usable()` makes for pi.

`/state` serves the same snapshot as JSON, with the same source fields, so the page a person reads and the feed a check reads cannot disagree (gatus watches `/state`: `common/monitoring-endpoints.nix`).

---

## 4. Two units, one file, and the port

* `llm-hub-probe.service` (+ `.timer`, 5 min) — asks everyone, writes `/var/lib/llm-hub/state.json` atomically (temp + rename: the server reads that file on every request, so a half-written one would be a page with half a fleet on it), prints one line, **exits 0 with dead endpoints on purpose**: a non-zero exit from a timer is a failed unit whose only effect is to bury the sentence naming the dead engine.
* `llm-hub.service` — `GET /` and `GET /state`, reading the file per request. No shared memory between the two modes, so a probe pass wedged on a dead engine cannot take the page down, which is the moment someone is most likely to be looking at it.

Both run as one static system account, `llm-hub`, because they share that file: two `DynamicUser` units are two uids, so the page would either read nothing or the directory's ownership would flap between starts — and "reads nothing" renders as *"no model reported"*, the one false statement this crate goes out of its way not to make. (Compare `machines/gw/network-status.nix` + `conntrack-reader.nix` for the other half of the rule: a unit that owns its own files may be dynamic.)

**Port 8197**, loopback only: 8191–8195 are `hackspace-mcp`, the agent health socket, the voice gateway, `slack-agent listen` and the wake listener on this box, and 8196 is `otbr-agent`'s REST port (`machines/services1/services/thread-router.nix`) — parked, but a collision discovered when Thread is switched on is a bad day to discover anything. The bind is refused in two places: a module assertion (so a wrong bind is a build failure rather than a unit exiting 2 at start) and `common_service::is_loopback` in the binary, which parses an address rather than matching a prefix (`127.example.com` is refused).

Why loopback, in one sentence: the engines are reached *via* the door, which injects the shared `strata_api_key`, so a hub answering the LAN would be a second, ungated path to whatever that key can read. `llm.int.leighhack.org` is an `origin` row in `common/front-door.nix` and a name in `common/int-dns.nix`; its vhost is `CONFIG.ROUTER_ONLY`, and the LAN ACL is on the door.

**The public twin.** `llm.leighhack.org` is the same socket, the same limits and the same `proxyBuffering = false`, with `acl = "none"` — the world may dial it, and `llmApiKeyGate = true` is the one field that makes it safe. The hub holds no LLM credential of its own, so the engine gets `strataBearer` whatever a client sent; on a `*.int` row that is fine because the LAN ACL is the gate, and on an open row it is a free path to every card on the network. The gate therefore lives at the door — the box holding the client's connection — and compares the header the client *did* send against `strata_api_key` rather than injecting anything (`common/nginx/front-door.nix`'s `if ($http_authorization != "Bearer …") { return 401; }`, a literal string comparison, not a regex, and a 401 rather than the `sso` row's redirect). Measured 2026-12-12 on services2: `Authorization: Bearer <that secret>` answers **200** on `http://10.3.1.21:8080/v1/models` and no header answers **401**, so the public endpoint is gated by the same credential the LAN path injects. `common/sops.nix`'s audit line names it as the one place the secret gates a caller instead of being handed to an app, and the wiki tells members that key *is* the space WiFi password (`wiki.leighhack.org/infrastructure/llms/`), so the two rotate together and a leaked API key list is a leaked wireless passphrase.

**The page is open; the API is not** (`llmApiKeyOpen`, 2026-12-13). The `if` above sits in `location /`, where the proxy lives — so in the first form of this row `GET /` answered the same 401 as a completion, and the one artifact on this name that publishes nothing the engines do not publish to any LAN client (§3's argument for `llm.int` existing at all) was unreadable by the members it is written for. The row now names four paths — `/`, `/index.html`, `/state`, `/health`, the set `main.rs`'s `handle()` answers before it reaches the router — and `common/nginx/front-door.nix` renders each as its own `location = /path` built from the *same* `vhostArgs` with `extraConfig = ""`: the ACL, the body cap, the timeouts, `proxyBuffering = false` and `recommendedProxySettings` are one binding, because a second list of those six lines is a second thing to get subtly wrong on the box that terminates everything, and only the `if` differs. Two halves of that shape are load-bearing. **Exact, not prefix:** a prefix `/models` would match `/models/load` and open the card-switching surface, and `/v1` cannot be listed at all, so a route the hub grows tomorrow is behind the gate by default. **The list is checked where the table is read:** `common/front-door.nix`'s `checkRow` refuses it on an ungated row, on a non-absolute entry, and on any entry naming `/v1…`, `/models…` or `/props`. That guard's first version was `builtins.mapAttrs checkRow names`, which is **lazy** — `check-llm-hub-endpoints.nix` reads the four `*.int` names the hub dials and never `llm.leighhack.org`, so the row's `throw` sat unevaluated and the first mutation test printed `ok` for all three refusals. `checkNames` now forces every row through a `filter` predicate before returning the attrset (`builtins.length` alone forces only a list's spine), which is rule 22's "inert, not off" seen from a guard rather than a module, and `docs/nix-dev-workflow.md`'s "a guard must be seen to bite" is what caught it: the three refusals were then re-run by mutation and all three sentences reach `just check-eval`, the router's gate, which evaluates no machine and so reaches this only by importing the table.

---

## 5. The guard, and what a green one does not prove

`common/check-llm-hub-endpoints.nix` runs at three entry points — `just check-eval` (so the router can run it), a `flake.nix` check, and a module assertion in the service — one implementation, because a guard that runs in one place is a guard that is not running (`common/radio-tables.nix` is the precedent). It refuses:

* a row whose host is not a `*.int.leighhack.org` label in `common/int-dns.nix` — the router would not answer it, and the card's failure would look exactly like an engine being down;
* a row the door does not serve, and a door row that does not `strataBearer` (the hub has no key, so that case is a **401 wearing a dead-engine costume**);
* duplicate ids, and the same URL twice.

Both halves of "refuses" were checked by mutation: a row named `ghost` produced the `int-dns` sentence, and repeating `services3` produced both duplicate sentences (`docs/nix-dev-workflow.md`'s rule that a guard must be seen to bite).

* **that the router has been told.** `common/llm-plans.nix` is a build-time file, so the menu a client sees is the `/etc/llm-hub/plans.json` of `gw`'s *running* generation, and a row that is in the flake and green through the guard is simply **absent** until `just deploy gw`. Measured 2026-12-06: `services2/qwen4-35b-a3b-compact` was on the box (`llm-node packs` named it), in the plan table and through `check-llm-plans` since 17:27, while the router — last switched at 15:54 — still served six rows, so pi's menu had no model to name on a box that was answering it. Nothing failed anywhere: no unit was red, no status line mentioned it, and `just check-eval` was green. AGENTS.md rule 20 seen from the other side — not a box ahead of its checkout but a checkout ahead of the box, with a *client-visible* symptom; the read-back that settles it is `curl …/v1/models` against the running router, or `just llm-hub-status`.

What it cannot see, by design: that an engine is up, that it reports a model, or what its context window is. A build that asked a socket would be AGENTS.md rule 22's forbidden eval-and-build, and the router could no longer run the check. `just llm-hub-status` answers the live half, and `just llm-hub-door` proves the whole path — DNS, door, origin vhost, loopback socket — from any box on the LAN.

---

## 6. Two tables of endpoint URLs, which is a debt, written down

`common/llm-endpoints.nix` (chat failover: an order, plus pi's request vocabulary) and `common/llm-hub-endpoints.nix` (a display name, one line of provenance, a URL) hold the same three addresses. That is deliberate: the hub's file is not a status page for chat's failover list, and copying the whole endpoint row would put a thinking-style map on a wall. But two tables that must agree are exactly the kind of pair this repo usually merges, and the only thing keeping them honest today is that **a drifted address fails in front of someone** — a red card on the page and, if the name leaves the DNS table, a refused build. The merge that would be safe is to make the hub's renderer read `common/llm-endpoints.nix` and add only `name`/`note`, which is what `common/pi-endpoints.nix` already does for `name`/`baseUrl`. Open in `docs/follow-ups.md`.

`strata-zen3` (`llm.ai.chrisdell.info`) is deliberately **absent**: it is off-network by design, several boxes have no route to it, and a card that is red because of a routing decision nobody is making is the same noise as `firewall.int`'s dead upstream — a check that is red by design teaches people to ignore the board.

---

## 7. Receipt: the whole loop, run by hand (2026-11-28 20:02 UTC, on services1)

Not a deployment — the prober and the server, run as the operator, with the file the flake actually renders, writing to `/tmp`. It is the proof that the two units have nothing left to discover about each other:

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

The binary in that run is the one the unit will run: `ExecStart` in the rendered `llm-hub.service` names `/nix/store/vnp6iv1hmjq4ypsyjxwfp6wmx1nnk894-llm-hub-0.1.0/bin/llm-hub`, the same store path the manual run used — and `nixos-rebuild build --flake .#services1` succeeded, so the units, the `llm-hub` account, the `StateDirectory`, the timer and the origin vhost all render (the vhost reads `proxy_pass http://127.0.0.1:8197` inside `allow 10.3.1.1; deny all;`, which is `CONFIG.ROUTER_ONLY`, and `/etc/llm-hub/endpoints.json` is the store path `common/llm-hub-endpoints.nix` rendered). What that does **not** prove is any of the runtime half: that systemd starts the units as that account, that the timer fires, or that the door resolves and proxies the name. Those are the switch's to prove.

Two things that only a real run could show:

* The page put **262,144** and **131,072** side by side under two cards carrying the *same* model id (`qwen3.8-flash-next-coder-iq1m`), which is the comparison the endpoint-keyed design exists to keep; a model-keyed hub would have shown one card and one number, chosen by hash order.
* `/state`'s `keptSinceUnix` was `null` on all three cards, and the summary said **`0 carried over`** — the honest report of a fleet that answered, which is the same sentence in the machine-readable shape a check reads.

And one thing a real run could not show: a **carried** answer, a 502 mid-ask, or an engine loading a model. Those are the paths §3's tests cover against a dead socket and the captured front-door page, and they stay the part of this that has never met the real door.

---

## 8. The router: one endpoint, one card, two models (deployed 2026-11-30)

`llm-hub serve --route` answers `/v1/models` with the **menu** and `/v1/chat/completions` by switching the card and then forwarding. The menu is the join of what the flake declares (`common/llm-plans.nix`) and what the probe last saw, joined **outer in both directions**: a declared row nothing reported is listed with `state: "not reported"` rather than hidden, and a reported endpoint nothing planned is listed under *unplanned* and is **not** routable. Hiding either half is how an inventory becomes a lie — the first makes a missing box look absent rather than down, the second lets a box that grew a card quietly become invisible to the thing people dial.

The ids are `<box>/<pack>`, and they are pseudo-models for one reason: OpenAI clients send exactly one `model` string, so a fleet with two cards running the same pack has to smuggle the box in the model name. `common/llm-plans.nix`'s `order` is the list and `just llm-hub-render` is how to read it; as of 2026-12-10 it carries nine rows, including `services2/qwen3.8-flash-next-coder-iq1m` and `services3/qwen3.8-flash-next-q2_0` — **the same model family at two different tiers on two different cards**, which is the worked example of why the key is `<box>/<pack>` and never the bare pack name. **The same day grew the sharper case:** `services2/qwen3.8-flash-next-q2_0` and `services3/qwen3.8-flash-next-q2_0` are one pack id, one engine, one model — and two different boxes, at 262144 and 131072, on 30 GiB of RAM with an NVMe tier and 39 GiB of RAM without one. A bare `qwen3.8-flash-next-q2_0` is now a 404 that names both, which is §8's refusal doing its job on a pair no one had to rename anything to produce.

**Resolution, and the refusal to choose.** A qualified id must match one row. A bare id is accepted only when exactly one row answers it; `qwen3.8-flash-next-coder-iq1m` matches two, so it is refused with both named, and that 404 is the whole design: the user picks the box, always. An unknown name is refused listing the menu. A down box is a 502 that names **only** that box — a message mentioning another machine would be a failover this router does not do. There is no ranking, no fallback, no "fastest", no cost model; a queue of `--queue-depth` (default 10) per box exists to shed load, and over depth is a 429, not a wait.

**The hop, and where the boundary actually is.** To load a model the router sshs to the box and runs three verbs (`status`, `packs`, `ensure <pack>`) through a forced command; `common/llm-hub-identity.nix` has the key and the reasoning, `machines/services2/llm-node.nix` has the wrapper. The router dials the **address** from `common/hosts.nix`, carried in the plan file as `addr`, never the box label: this process runs on the box that answers every `*.int` name in the fleet, so a router that resolved labels would be one DNS edit away from telling the wrong machine to move its GPU. It then forwards the completion to the **door** name with `--resolve` pinning the door's address, so no LLM credential lives in the router and `strataBearer` still does its job (§1).

**Loaded, not loaded, and no idle unload.** A pack is either provided by a systemd unit (`strata.service` for the Coder pack — the controller only stops and starts it, so a broken controller cannot take down the endpoint the pi agents and Slack use) or started as a child it supervises (Inkling). State is `loaded`/`idle`/`dead` plus what was loaded last and when; nothing ever unloads to save the card, because the alternative is a 55 s surprise for whoever asks next.

**What only real traffic taught it.** Four findings, none of them visible to any test:

* `Command::spawn()` **inherits** stdout, so `wait_with_output()` read two empty pipes while `-w %{http_code}` went into the unit's journal: every forwarded completion was reported as "no HTTP response" for an engine that had just answered it. `output()` pipes for you; this path writes the body after the spawn, so it must pipe by hand.
* `--data-binary @/dev/stdin` cannot read a pipe — curl wants `@-`.
* `llm-node ensure` answers when the process is *started*, which is ~2 s from Inkling answering and ~55 s from the Coder pack (`machines/services2/strata.nix`, time to `ready:`). Forwarding into that window connects to a port that does not exist. So the router polls `/v1/models` through the door before it forwards, bounded by the cold-load cost the menu already publishes plus a margin, and the failure is a named 504 about a load rather than a connection error about a dead box.
* Root's `authorized_keys` on services2 is owned by a sops-fed tmpfiles rule and **no** declarative route reaches it, so the router's key sits in the operator account and the wrapper reaches root with `sudo -n`. See `machines/services2/llm-node.nix` — the account is not the boundary there, the forced command is.

**The menu is advertised in the dialect, not in the hub's own names.** `GET /v1/models` and `GET /models` answer the same rows with `data[].meta.n_ctx`, `architecture.input_modalities` and `status.value` — the names `common-rs/llm`'s `models_from` and pi-llama-cpp's context ladder read — because the numbers they carry were always measured per row, with the field they came out of: `plan.rs`'s `join` copies the engine's own `meta.n_ctx` into the row, so the rename is one number changing homes, not a fact asserted twice (`context_window` and `input` were *replaced*, not carried next to the dialect's names). `status.value` uses llama.cpp's vocabulary only where the hub has evidence for it: `loaded` and `unloaded` are said, `answers` (a dialect with no status field) and `absent` (a card that never answered) carry no `status` at all, and `not reported` is `unloaded` — the card answered and did not name the pack, which is precisely what invites a client to ask for it. `loading` and `sleeping` are never invented, and `failed` is never used, because a box that did not answer is not a model that failed to load.

What llama.cpp's server cannot do here, and this endpoint therefore does not either: answer `/props`. That body states **one loaded model's** settings — `model_alias` names which — and this socket answers four rows over three cards with three context windows (262,144; 131,072; and Inkling's 65,536 as deployed) of which at most one is resident, so one number would be stamped onto the rows that left it blank by `apply_props` and labelled `/props default_generation_settings.n_ctx`, which is §1's rule against a source line for a request that never ran, and the one fact §1 exists to keep apart, collapsed silently. llama.cpp's own router server meets the same point the same way: per-model numbers in the list, and a GET that names no model is refused (`model name is missing from the request`). So `/props` is refused here too, and its body names where the numbers actually are rather than presenting the route as missing — a client that reads a bare 404 falls back to a documented default context window, and that fallback is the lie this subsystem exists to prevent, so it has to be reachable, not merely absent. `POST /models/load` exists so a client can ask for the switch that `/v1/chat/completions` would otherwise pay mid-request, through the same queue depth, the same controller and the same readiness wait; `POST /models/unload` deliberately does not exist, because freeing a card is the 55 s surprise of the paragraph above rather than a service anyone here wants.

**Receipt: the dialect read back through the door (measured 2026-12-01 01:53–01:55 UTC, on `gw`).** `just cache-warm gw` built `z5lxm7…` on the hub with the engine parked and restored, and `just deploy gw` switched the path it published — `krgv4b0…-nixos-system-gw-27.05.20261129.ebe7efa` — with **2.2 s of activation** and no local build, which is rule 22's licence exercised rather than a rollback of it: the compile was paid on the hub, the router only copied. The read-backs below go through the door's name rather than the socket, because that is what a client dials and the socket is loopback by design:

```bash
curl -sk -m 8 https://llm.int.leighhack.org/health   # 200 {"status":"ok","api_key":false}
curl -sk -m 8 https://llm.int.leighhack.org/models   # 200, four rows, md5-identical to /v1/models
curl -sk -m 8 https://llm.int.leighhack.org/props    # 404 carrying the reason, not `{"error":"not found"}`
```

* `/v1/models` and `/models` are byte-identical (same md5, asked twice each) — one join, one file, so the two names a client may dial cannot disagree with each other or with the page.
* **2026-12-08: services2's menu grew a fourth row on that one card, and it is the box's boot pack.** `services2/qwen4-35b-a3b-balanced` is upstream's 24 GB tier running on a 12 GB card by pinning 10.15 GiB of experts in RAM (`machines/services2/STRATA.md` has the load lines and the trade: decode 26.5-28.5 tok/s against Compact's 63-68, sure-word changes 0.13 % against 3.69 %). It answers on the *same* door name and the *same* 262144 window as `services2/qwen4-35b-a3b-compact`, so no client's config moves — which is the property the `switchable` rows were built for. `gw` needs the deploy (`common/llm-plans.nix` is build-time, and `just deploy` fast-forwards the target's checkout from `origin/main`, so an uncommitted row deploys as nothing at all — measured here).
* Four rows, and the window travels per row as `data[].meta.n_ctx`: the Coder pack answers **262,144** on `services2` and **131,072** on `services3` — the same pack, the same engine version, two cards, two windows, which is the §1 pair restated in the shape a client reads — and **262,144** for `aibox/qwen3.8-flash-next-iq2xs`. Inkling carried **no `meta` at all**: its last probe pass saw that card running the Coder pack, so the row was `state: "not reported"`, `status.value: "unloaded"`, `switchable: true`. That was the honest half of the paragraph above — Inkling's deployed 65,536 is measured on the box and was *not* on the menu, because the only measured source of a window is an engine naming it in its own list, and an engine lists only what it is running. **Amended 2026-12-06:** an absent `meta` is not an absence downstream. A llama.cpp client's ladder is `meta.n_ctx` → `max_model_len` → `/props` → **128,000**, and pi computes its output limit as a slice of whatever window it was handed, so a cold row silently became 128,000 context and 16,384 output — see §9 for what that cost a live session and for the memory that closed it.
* `llm-hub.service`'s rendered `ExecStart` (rule 10) carries `--serve --route` with the plans file and the state file, and its binary is the store path the warm published; `llm-hub-probe.service` exited 0 on its first pass and `llm-hub-probe.timer` is `active (waiting)`.
* `just pending-reboot gw` after the switch still prints `running=6.18.63 generation=6.18.65` — the kernel debt the 2026-11-29 nixpkgs bump left on this box, not this change's. It is reported and unpaid: a router reboot is a network-wide event, and `docs/network-upgrade-runbook.md` Phase 5 owns the window it needs.

**Streaming, relayed rather than collected (measured 2026-12-01 13:11–13:40 UTC, on `gw`, through the door).** `POST /v1/chat/completions` answers in two shapes now, chosen by the request's own `"stream"` field (`plan::stream_requested`) and delivered by `route::pump`: a request that does not ask keeps the whole-body route it always had, and one that does is copied from the engine's stdout to the client's socket a chunk at a time, each chunk flushed, with `X-Accel-Buffering: no` and `TCP_NODELAY` (`common-rs/web::stream`'s two of three things, since the third — nginx's `proxy_buffering` — is the door's row). Measured on the same request, both ways, on the same card:

```bash
# before (buffered):  code=200 ttfb=26.14 total=26.14 size=76512 ct=application/json
# after  (relayed):   code=200 ttfb=0.41 total=14.66 size=114984 ct=text/event-stream   (517 events, ends `data: [DONE]`)
```

`time_starttransfer` equal to `time_total` was the whole finding: the hub read the engine's body into a file and answered once, so a client that renders tokens as they arrive — pi does, and its own request carries `"stream": true` — waited for the entire generation before its first word, and a long one paid a client timeout for an engine that had been answering the whole time. The second half of the same finding is in that table's `ct=` column: what was being served to those clients was a `text/event-stream` body under an `application/json` head, because `forward` stamps its own content type rather than copying the engine's. The relay copies it. A refusal is unaffected either way: a bad name on a streaming request is still the same 404 carrying the menu (measured), because a refusal is a decision about the request and not an answer, and both halves go through `Router::ask` — the resolver, the queue and the readiness wait — so asking for events is not a way past the guards. `Pumped`'s three cases are the only honest endings of a copy: answered, hub-answered-instead, or truncated (a head already promised a body, so the truncation is a journal line and never a second head).

**What the first version of that relay did wrong, both halves measured on the box within twenty minutes of the switch, and the one that cost the network service.** It is written here rather than quietly fixed because the failure was silent and the fix was not obvious from the code:

* **The head it reads is `HTTP/2`.** The door's `*.int` vhosts negotiate h2 over TLS, so curl's `-i` prints `HTTP/2 200 ` — first bytes, `od -c`: `H T T P / 2   2 0 0   \r \n` — and the parser compared that token against the literal `HTTP/1.1`. Every answer this route can be given therefore failed to parse, and failed as *"the engine sent no head"*, which is the least informative sentence this file could have written about a status line that was sitting in the buffer. `forward` never noticed because it reads its status from `-w %{http_code}`, which prints a number whatever the version: the flags that made the buffered route boring are exactly what made it correct. `parse_head` now accepts any `HTTP/<version>`, and `the_head_the_door_sends_is_http2_and_a_head_is_still_a_head_in_1_1` quotes the measured bytes.
* **The child may not be reaped while its stdout is still a pipe.** With the 502 path taken on every request (above), `pump` reached its error branch and called `child.wait()` while curl still had an answer to write. A pipe is 64 KiB and an inference answer is not, so curl blocked in `write()` and the hub blocked in `waitpid`: five hub threads in `do_wait`, five curls in `anon_pipe_write`, and clients at **zero bytes** — no head, no body, not even the hub's own 502 — for the whole `--max-time` of 3600 s. That is what "llm-hub is down, use an off-network model" looked like at 13:11. `relay` now owns the ordering in one place (drain to EOF, then reap; kill first if the client stopped reading, since pi hanging up mid-generation is the ordinary case), `abandon` exists so no call site can write `child.wait()` again, and `relay_drains_a_pipe_bigger_than_the_pipe_before_it_reaps_the_child` proves it with a 200 KB child and a 20 s channel timeout, so a regression fails the suite instead of hanging it.

Getting out of it took two verbs and the first one failed: `just rollback` died on `file 'nixos-config' was not found in the Nix search path` (`--rollback` cannot take `--flake`, and root has no config source on this box — `docs/nix-dev-workflow.md` has the repair, which is to activate the previous generation's own `switch-to-configuration`), so the rollback was done by hand — `system-110-link/bin/switch-to-configuration switch && sudo nixos-confirm`, then `nix-env --profile … --set` because a hand-activated closure does not move the profile and the boot target would otherwise have stayed on the broken generation. Read back after the rollback: `61kkjsgn…` running and equal to `system-good`, zero stuck curls, `/v1/models` four rows, a streamed request answered in 9.4 s (slow, buffered, working) and pi answering through the hub again. The fixed generation is `ci2y44c…`, deployed and confirmed the same hour, with the read-backs at the top of this paragraph.

**Which rows carry a window is the card's, and it swaps (read back 2026-12-01 13:39 UTC, after the streamed probes above had switched `services2`).** The same `GET /v1/models`, two hours after the §8 receipt above, answers `services2/inkling-2-mini` with `"nctx": 65536, "state": "loaded", "reasoning": false, "reasoning_source": "/props chat_template <think>"` and `services2/qwen3.8-flash-next-coder-iq1m` with `"nctx": null, "state": "not reported", "reasoning": null` — the exact inverse of 01:53, when the Coder row carried 262,144 and Inkling carried nothing. Nothing in the menu changed; the card did. That is the outer join working as designed in both directions, and it is the strongest evidence in this file that `context_window` is a *measurement with an instant* rather than a property of a row (`asked_unix` rides with every one of them for exactly this reason). Two things it settles: Inkling's deployed 65,536 **is** on the menu when its pack is resident, so `docs/follow-ups.md`'s GGUF-metadata item is about the *cold* case only; and Inkling's thinking half is now measured rather than inherited — that card's own `/props` chat template carries no `<think>`, so its row says `reasoning: false`, which is the first `false` any row here has ever had and the reason the field is `Option<bool>` and its absence is never written as `false`.

## 9. The cold row's window, and the default it was leaving behind (amended 2026-12-06)

§8's own words named the failure and did not follow it out of the door: "a client that reads a bare 404 falls back to a documented default context window, and that fallback is the lie this subsystem exists to prevent". The same fallback is reachable without a 404 — through a `200` that simply omits `meta` — and it is not a lie a human sees, because the number appears in a file nobody reads until a session runs out of room.

**The measured symptom (2026-12-06, on `gw`).** A pi session selected `aibox/qwen3.8-flash-next-iq2xs` at 03:56 while aibox's card was on the Qwen4 boot pack, so the row was `state: "not reported"` with no `meta`, `pi-agent-sync` had no previous number to fall back to and wrote neither `contextWindow` nor `maxTokens`, and pi used its documented defaults: **128,000 context, 16,384 output**. That pair is the whole story of the session's compaction, which fired three times at `tokensBefore` **112,607 / 120,541 / 112,532** — 128,000 − 16,384 = 111,616, plus the one message that tipped it — and whose summary replies were **7,277 / 9,375 / 15,083** output tokens, the last within 8% of a ceiling no engine on this network has ever asserted. A 125B model with a 262,144-token window was being compressed as though it had an eighth of its memory and half the voice to describe it. The box was not misconfigured: `GET /v1/models` answered `meta.n_ctx: 262144` for that same row four hours later, and `models.json` says 262144/32768 now. The number was simply *absent at the moment a client needed it*, and absence is not a value a client can hold on to.

**The fix is a memory, not a new source.** `snapshot::Card` now carries `context_memory`: for each pack this card's engine has *named a window for*, the number, the field it came out of, and the pass that measured it (`ContextMemory`). `plan::join` reads it only for the half of the outer join that has no live model to join to — so a loaded row's number is always this pass's, `asked_unix` and unchanged, and the one-direction rule `apply_props` follows is kept: a fresh measurement replaces the memory, and a pass that named no window for a pack never deletes the entry (`a_pack_that_named_no_window_does_not_erase_the_number_it_named_before`, because "the dialect did not say this time" is not "the engine has no window"). A cold row therefore answers `data[].meta.n_ctx` with `context_source: "v1/models meta.n_ctx (last reported)"` and `context_asked_unix: <the pass that measured it>`, while `state`, `status.value: "unloaded"` and `asked_unix` keep describing *this* pass — rule 31's two halves, "keep the last known value while the socket is down, and say which of the two you are serving", with the two instants kept apart because `state` is this pass's answer and the window is not.

**What it does not do, and why that is still the right line.** No number enters the menu from the flake: `common/llm-plans.nix`'s header forbids a context window there and it still holds none, `common/pi-endpoints.nix` still states none, and `context_asked_unix` is the only way to tell a remembered number from a live one — a row whose engine has *never* named a window still carries no `meta`, still lands on a client's documented default, and `docs/follow-ups.md` keeps that half open (the GGUF-metadata read on the box's controller is the way to close it). A card that never answered remembers nothing, and one card never lends another its number: the §1 pair (262,144 and 131,072 for one pack id on two cards) stays two rows with two dates (`one_card_never_lends_another_card_its_number`), which is the same rule that keeps `/props` refused here.

**Also fixed the same day: `services4/qwen4-35b-a3b-iq1s` was `unplanned`, so it had no window to give.** The engine answers it (`docs/llm-hub.md` §1 measured `meta.n_ctx` 8192 and `/props` 8192 agreeing, because `--ctx-size 8192` is the only context that unit ever sets) but no row of `common/llm-plans.nix` named it, so the menu listed it as `"state": "unplanned — offered by no row, not routable"` with no `meta` — the only `contextWindow: null` left in pi's file, for the one card whose window has been measured twice and never disputed. It is a row now (`switchable = false`, because the box declares no `./llm-node-packs.nix` and so has no controller to switch — the guard's rule, not a preference; `via = qwen4.int.leighhack.org`, which is already `strataBearer` and already points at that address). Being routable is not being chosen: `common/llm-endpoints.nix` still keeps this card out of `agentOrder`, because ~3.8 tok/s on AVX2-only threads is not where a bot should land while a 3060 and a 1080 Ti answer, and the row's `note` says so. What changed is that a person who types the name gets the engine's own number instead of a client's guess.

**Owed.** The page at `/` still renders the inventory (§3) and does not print the four dial ids, so the menu is only machine-readable — the first thing a person asks for. No real llama.cpp client (pi's own integration, or the `pi-llama-cpp` extension) has been driven against `llm.int` yet, so the shape above is what the tests prove and what `curl` will show, not what a client has been seen to do; `docs/follow-ups.md` owns that half, including the two ways it can read a window that is not there. Streaming (`stream: true`) is relayed now (above) but the readiness wait and the queue are still request-shaped, not chunk-shaped, so a streamed switch holds a slot for the whole generation — and the silence during a cold load is unbroken, which is the open half of that finding (`docs/follow-ups.md`). And the probe still asks `common/llm-hub-endpoints.nix`, a second list of the same boxes: the join hides the duplication, does not remove it (§6 is that debt, still open).

## 10. The reasoning fact a cold row used to lose (changed 2026-12-08)

§9's memory fixed a cold row's *window* and left the row's other fact empty, and that one had teeth: with Balanced loaded on services2, the Compact row reached `pi` with **no `reasoning` field at all**, and pi's reader takes an absent field as *not* thinking — so the client stopped sending `thinking` for a pack that was one `ensure` away from being served, which is the exact model the operator switched *to* Balanced to stop losing.

**Why the card cannot answer it itself.** The fact is measured from `/props chat_template`'s `<think>`, and `/props` describes one loaded model: a switchable card has at most one resident pack, so it can at most answer for that one. §3's rule (read the template, never trust a claim) is still the only source — it just is not available for the pack that is not loaded.

**So it rides the memory §9 built.** `snapshot::Card` now carries `reasoning_memory` beside `context_memory`, written by the same pass, folded by the same rule (a pack that reported replaces its entry; one that said nothing leaves the old entry alone), served on a cold row labelled `(last reported)`, serialised in the state file and seeded from the previous pass so a restart or a deploy cannot blank it.

**Three-valued, still.** An entry exists only where an engine said. A pack nobody has asked keeps the field out rather than claiming `false`, because `false` is a claim about the model and the hub has no evidence for it.

**Measured on `gw` after the deploy, and the empty case is the interesting one.** The memory starts empty and fills only by loading a pack once: `services2/qwen4-35b-a3b-compact` carried no entry until it was `llm-node ensure`d for one probe pass, and kept it after the switch back to Balanced. So *a remembered reasoning fact requires one load of that pack*, which is the same cost §9's window memory pays.

**The deploy trap, again:** a `plans.json` change does not restart `llm-hub` — the unit's `ExecStart` path is unchanged, so systemd sees nothing, and a menu row can sit on `gw` without being in the menu. Restart it by hand and read `/v1/models` back.

## 11. A card is not always a box, and a pack id is not always the model's name (2026-12-08)

The hub's cards were keyed by box because a box ran one engine, and a plan row's join key was its pack id because the box's own pack file named the engine it starts. services2 broke both halves on one day: Magnitude now holds the card (a second engine, its own unit, its own name), and Magnitude names a model after the GGUF it read — `hf:magnitudedev/Qwen4-35B-A3B-GGUF/NVFP4/…-00001-of-00002.gguf`.

**So a row carries two optional names, and both default to the old meaning.** `card` says which card its facts come from (`Combo::card`; empty = the box), because `common/llm-hub-endpoints.nix` now has `services2-magnitude` beside `services2`. `modelId` says what the engine calls the same model (`Combo::model_id`; empty = the pack id), because a pack id may not contain `/` — the qualified menu id is `<box>/<pack>` and the router splits it once.

**Three passes resolve them, and the first two must agree with the third or a planned row is listed twice.** `join` matches a card's model to a row; `unplanned` lists what no row names, as `<card>/<model id>` for the page's "not in the menu" section; `answer` rewrites the outbound `model` field to the engine's name. The measured failure of the first version — `/v1/models` carrying `services2/qwen4-35b-a3b-nvfp4` *and* `services2-magnitude/hf:…`, with pi offering the second, which only 404s — was `unplanned` still comparing `box_id`/`pack`. It resolves `card` and `modelId` now, and a test pins it.

**`/props` is not universal either.** Magnitude answers it with 403 and states the same two facts in its model list: the window as a top-level `context_length` and thinking as `reasoning.default_enabled` inside a capability object. `crates/common-rs/llm` reads both, and the source field on the row says which it came out of (`v1/models context_length`, `v1/models reasoning.default_enabled`) — so a row's provenance is as visible as it was when everything came from `/props`.

**The path can be part of the upstream.** Magnitude serves the OpenAI dialect at `/inference/v1`; its `/v1/models` is the app's landing page and answers 403. The door's row therefore carries `upstream = "http://…:10100/inference/"` and nginx replaces the matched prefix, so `/v1/…` from every client here becomes `/inference/v1/…` once, at the door. `machines/gw/http.nix`'s assertion allows a path after the port for this reason — the thing it forbids is a *hostname*, and a name is still refused.
