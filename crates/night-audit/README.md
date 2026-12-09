# night-audit

One pass a night: the evidence this box can gather without dialling an API, the open questions a script cannot answer, and the narrative a model wrote about what it saw. `machines/services1/services/night-audit.nix` runs it on `services1` at 03:19 and serves the page on `:8099`.

It is night-warden's shape with the action half removed. `crates/night-warden` turns each rule row into a fact with a state and can *act* through verbs the flake declared; this crate only investigates — it gathers evidence, asks an open question of a model, and writes what it saw. Nothing here acts, and nothing here writes outside its own directories. A finding is a table row; a proposal is a sentence.

## The order of a pass

```text
read the config document
  → gather every fact, once, at the source that owns it (exporter metrics, a file this box renders, the crate's own state)
  → compare each answer against the comparison the row declares (`cmp`/`threshold`) — that is what makes `ok` mean something
  → compute the baseline from the nights before tonight (before writing tonight's line)
  → report: a question whose answer said the same thing as last night is not a finding
  → narrate, only if something changed (the change gate) — plain text, not JSON, bounded by one call
  → write the state, the journal, the report and the progress file
```

Two things about that order are not incidental:

- **the baseline is computed before tonight's line is appended**, or tonight is compared with itself and every night looks normal;
- **the model call is bounded before it happens, not after.** `maxLlmCalls` is one, so the pass is "gather once, then say what the evidence says", not "ask until the model is happy". A cap that is never read is a cap that exists only in the document, so `say::should_call` reads it — and a change the guard can see still narrates, while a spent budget does not.

A change is **two things**, and a gate that only looks at the first reports an outage as "nothing moved": the number moved, or the *state word* moved. A source that answered `ok` last night and `unknown` tonight has no number to compare, so the state word is the whole of the evidence. `crates/night-audit/src/pass.rs` checks both, and the prompt carries last night's state word (`say::prompt`) so the model is not asked to judge a change it cannot see.

## What the state words mean, and what they do not

| word | means | does not mean |
| --- | --- | --- |
| `ok` | the value it read satisfied the comparison the row declared | that the source was healthy, or that anyone looked |
| `fail` | it answered, and the comparison did not hold (including an error answer like a 502) | that a repair was attempted |
| `quiet` | nobody answered, or an exporter published no series under the labels the row named | zero, or a device that is off |
| `unknown` | nothing there to evaluate: no number in the body, a missing file, no previous pass, a scheme with no case | a clean network |
| `stale` | the answer is the last known one, not tonight's | a measurement |

`quiet`, `unknown` and `stale` are states, not numbers, and they are kept distinct from `ok` and `fail` at every layer: `evidence.rs` never stores a connection failure as a measured zero, `store.rs` keeps `null` as `null` through a JSON round-trip, and `page.rs` prints `no baseline yet` rather than `0`. A series the exporter never published is `quiet` — absent is not zero, and a row that read absence as 0 would answer `ok` against an `lt` threshold forever.

A question with `gate = true` reports only when its answer moved; a question with `gate = false` reports every night. That distinction is what keeps a nightly report readable as the evidence grows.

## The two halves

**The deterministic half** is the pass: config document, evidence reads, comparison, baseline, gate, narrative summary. It runs without a model (`--no-llm`) and its summary is a different claim, not a worse one — the page labels it `no model` so a reader can tell which they are reading.

**The model's half** (`say.rs`) is bounded three ways:

- **the change gate.** No model is dialled when nothing changed. That is not cost: it is the reason the report stays readable. A nightly agent that narrates an unchanged box produces a page nobody reads, and a page nobody reads is the same as no page. `--force-llm` overrides the gate so a prompt can be read — it does not override the budget, which is the difference between a cap and a suggestion.
- **a declared model, asked for by name.** The base URL is `common/llm-endpoints.nix`'s `llm-hub` row (`https://llm.int.leighhack.org/v1` — one OpenAI-shaped address whose menu rows are the engines), and the model is `common/llm-plans.nix`'s qualified `<box>/<pack>` key, so `services2/qwen4-35b-a3b-balanced` is the qwen4 quality row and the hub switches the card before it forwards. This is a deliberate end to the discovery lottery: `GET {base}/models` answered **one** pack per box under the old per-engine `agentOrder`, so `first()` was harmless, but on the hub `first()` is whichever row `/v1/models` lists first — crediting a narrative to a card nobody chose, on a crate whose whole output is a night-to-night comparison. The key is a **guarded menu row, not a model id**: `common/llm-plans.nix`'s header forbids declaring an id ("**Never a model id** … The one exception is `pack` … it is the *join key* the box's own pack file uses") and `common/check-llm-plans.nix` refuses a row whose pack is not in that file, so the id itself stays the engine's to state (`docs/pi-agent-models.md`). `common/check-audit-questions.nix` refuses a key the menu does not have, and more or less than one `bases`/`agentOrder` entry, because the pass dials `bases.head` while `route` records `agentOrder.head`.
- **the empty key is refused on the call path, not at `load`.** `Config::model` absent is an empty string and the pass records `no model key declared` on the narrative with the deterministic summary intact — a field only the call path reads must not kill the half that dials nothing (`load` refusing the document over it would make the two halves inseparable, which is the contract the plain-text boundary exists to keep).
- **the prompt version rides on the output.** Every narrative records model, route, prompt version, call time and elapsed milliseconds, so a change in wording can be compared with the reports it produced. `parse_reply` can only produce a *finding* line; there is no action table here, so a sentence that reads like a command is a proposal, and the proposal is on the page whether or not anyone allowed it.

The contract is plain text rather than JSON, because a model asked for JSON puts a fence around it, and a fence is a parse failure at 3 a.m. It is also what makes the two halves separable: `parse_reply` is pure and testable, `chat` is the only part that runs a tool, and the suite runs without dialling anything.

## Evidence, and where each one lives

The config document is rendered by `machines/services1/services/night-audit.nix` out of `common/night-audit-questions.nix`. Each row names the source that owns it, the series it reads, and the labels the table declared. Four kinds of source, and the reader dispatches on the scheme:

- **a socket on the LAN** — `common_http`, GET-only by construction, which refuses `https` by design. A row that names a `metric` reads the exposition through `crates/common-rs/prom` (the parser night-warden uses too; it moved out of that crate when this became its second caller, because rule 2 is about code that has already started to drift); a row that names none takes the body as the fact itself.
- **a front-door `*.int` name** — `common_llm::fetch`, the only TLS in this crate, in one place, with the flag set that keeps a 502 body readable. The value a `https` row compares is the answer code, so the fact is "the door answered with 200" and not the body.
- **a file this box's own module renders** (`file://`) — not a network call, so a missing file is `unknown`, not `quiet`: the failure is this box's, not a device that chose not to answer. The value is the lines counted, because that is the fact a file row declares (the pin file against `common/ssh-known-hosts.nix`: the table's own size is the expectation, not a number this file guessed).
- **`self`** — the one fact this crate can measure about itself, the age of the pass that last wrote its state file. On a first night there is no previous pass, and that is `unknown` rather than an age of "now": an age computed from zero is a number the pass did not measure.

## Reading the page

Six panels: now (the phase and how old the answer is), the headline, what it found, what it saw that no question asked for, what it suggested, provenance. The page is served by this crate's own read-only server and it dials nothing, so a pass that is stuck cannot take it down — every panel is a file, and a file that is old is labelled as old rather than redrawn as current.

The page reads the **journal line**, not the report's first line: a summary read off a prose file would have to throw away the findings, observations and proposals the model named, and those are the half a person comes to the page for. The model's line for a question is matched by question id rather than by position, because a reply can name its findings in a different order than the pass asked them, and printing a sentence against the wrong fact is the page lying. An empty panel is still an answer: "the model was not dialled" and "the model saw nothing the document had thought to ask about" are different facts.

`/health` answers to anyone who can reach **the crate's own port**: a scrape target should not need a credential and the value is a count, not a fact about the network. Everything else needs this crate's token in `X-Audit-Token`, or the front door's identity in `X-WEBAUTH-User`. Both header names are **lowercase** in the lookup, because `common_web`'s `read_request` inserts keys with `to_ascii_lowercase` — a mixed-case spelling never finds anything, which is how every request but `/health` used to answer 401. There is no write route: the crate investigates, but it does not act because somebody asked the page.

**The open `/health` is a fact about `:8099`, not about the name.** Measured 2026-12-13 through `night-audit.int.leighhack.org`: `GET /health` answers **302** to `login.leighhack.org`, because an `sso` row gates its whole vhost — the gate's `auth_request` lives in `location /`, and the only exception mechanism in `common/nginx/front-door.nix` (`llmApiKeyOpen`) belongs to a different kind of row. So the scrape row the open item below adds dials `http://10.3.1.20:8099/health`, the raw address, like every other scrape row on this network (`:9100`, `:9633`), and a person who wants the page unauthenticated is not the reader this name is written for.

**Which component answered a 401 is the thing to check, because the two look alike.** `proxy_intercept_errors` is set nowhere in `common/nginx/int-vhost.nix` (`grep -c` on `gw`'s rendered `nginx.conf`: **0**), so an `sso` row's `error_page 401 = @error401` catches only the 401 that `auth_request` *itself* raises — an **upstream** 401 is forwarded verbatim, body included. That is why this host is in `common/nginx-sso-config.nix`'s `gateHosts` list alongside `night-warden.int`: excluded from every `@_anonymous` rule_set, it falls through to `@_authenticated`, so the *gate* raises the 401 on every network (a LAN `^10.3.`, a tailnet `^100.64.`/`^fd7a:`, a home-side `^2a02:801[01]:`) and the login redirect is what a browser sees. Before that, a source the gate passed anonymously reached this crate and was served its own 401 page. Read the answer by `content-type`, not by a byte count: `302` **with** `content-type: text/html` is the door's `@error401` page, while this crate's own 401 carries **no `content-type` header at all** (measured on `:8099`, 2026-12-13 — `web::respond` sends a body without one), so the *presence* of the header is the tell. Neither verdict is a byte count: `content-length: 138` is a fact about one Tuesday's `@error401` markup, not about which component answered.

## Verbs

`--config` (the config document, eval-only), `--ask <question>` (one question, one read, writes nothing), `--pass` (the nightly pass), `--serve` (the page and the APIs), `--status` (the last pass from the state file). Five modes, and only `--pass` dials or writes — which is what lets the test suite run without a network: the fakes in `evidence.rs` and `say.rs` are `#[cfg(test)]`, so the binary does not carry a resolver that answers canned numbers.

`just audit-plan`, `audit-load`, `audit-status`, `audit-ask`, `audit-run`, `audit-page`.

Test fixtures go in `/tmp` keyed by pid and an atomic counter, not in the crate directory: cargo runs the tests in parallel inside one binary, so a fixture named `config.json` is the same file for every test and one test's write lands inside another's read — which surfaces as a parser error on a half-written file rather than as a test bug.

## Open items

- The page is now named: `night-audit.int.leighhack.org`, added on 2026-12-13 as **two rows** (`common/int-dns.nix`'s `names` + a `direct` row in `common/front-door.nix`, upstream `http://10.3.1.20:8099`, `sso = true`). Both halves are guarded at eval time — `machines/gw/int-dns.nix` compares the table against the door's vhost names, and `machines/services1/int-dns.nix` compares this box's origin vhosts against the `origin` rows only, so a `direct` row adds nothing here and the guard does not move. The DNS record is rendered on `gw` by `machines/gw/dns.nix`, with no command to run (rule 14), and the cert needs no work: `*.int.leighhack.org` already covers it.
- Nothing here acts: the action half of night-warden is deliberately left out, because an investigate-only agent cannot become an outage with a nice interface by proposing verbs nobody declared. `common/check-audit-questions.nix` refuses a table that carries one.
- `/health` is not scraped yet: `machines/services1/services/observability.nix` carries no row for `:8099`. A health endpoint nothing scrapes is the same as no health endpoint, so the scrape row is added when the first pass has produced numbers worth scraping.
- The rows that would answer "look for hacking attempts" are not in the table yet, because the counters they need do not exist: `nginx-sso`, `anubis` and sshd publish no per-credential failure series, so such a row would answer `quiet` forever — the shape the guard refuses. The exporter row is the first half of that work.
- The first night has no history, so it has no baseline. That is reported as `no baseline yet`, and `self/passAgeS` is the row that says whether the timer ran at all.
- Nothing here writes outside its own three directories, and the pass never writes to another box. `store.rs` creates a file but not its parent, so `StateDirectory=` in the module provisions `history/`, `journal/` and `reports/` with the unit's owner; without them the first nightly pass fails on `ENOENT`.
