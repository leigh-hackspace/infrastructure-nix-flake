# night-warden

One pass a night: the flake's tables asked of the live network, the facts that moved, the small repairs the action table allows, and the narrative a model wrote when something changed. `machines/services4/night-warden.nix` runs it on `services4` at 03:17 and serves the page on `:8094`.

It is the census's shape with a second half. `crates/census` proves a box agrees with the tables and reports; this crate can also **act**, through the verbs the flake declared — which is why everything here is a table read by the runtime rather than a decision made inside the code. A rule cannot grant itself a verb. A model cannot either.

## The order of a pass

```text
read the rule table
  → ask every rule, once, at the source that owns the fact
  → compute the baseline from the nights before tonight
  → report: a change-only rule that said the same thing as last night is not a finding
  → act, only where the table names an action and its tier is allowed, and verify it
  → narrate, only if something changed (the change gate)
  → read the reply back: a model's proposal the table allows is executed as a second, bounded round
  → write the state, the journal, the report and the progress file
```

Three things about that order are not incidental:

- **the baseline is computed before tonight's line is appended**, or tonight is compared with itself and every night looks normal;
- **the second round is bounded by the same budget as the first** (`maxLlmCalls` is 1), so the loop is "ask once, then do what the table allows", not "ask until the model is happy". An unbounded loop on a network is an outage with a nice interface;
- **a POST is not a fix.** Every action is verified by a second read of the fact, on a path that bypasses the pass's own cache — the cache holds the answer the action replaced. A request that returns 200 while the fact is still wrong records "the request worked and the network did not", and that is the row a person needs.

## What the state words mean, and what they do not

| word | means | does not mean |
| --- | --- | --- |
| `ok` | the fact matched the expectation | the source was healthy, or that anyone looked |
| `fail` | the fact did not match, **or the comparison could not be evaluated** | that a repair was attempted |
| `quiet` | nobody answered | zero, or a device that is off |
| `unknown` | something remembered but unevaluable, a missing file, an arm with no case | a clean network |
| `stale` | the answer is the last known one, not tonight's | a measurement |

`quiet` and `unknown` are states, not numbers, and they are kept distinct from `ok` and `fail` at every layer: `ask.rs` never stores a connection failure as a measured zero, `prom.rs` treats an exporter series it never published as absent, `store.rs` keeps `null` as `null` through a JSON round-trip, and `page.rs` prints `no baseline yet` rather than `0`.

A rule with `gate = true` reports only when its answer moved; a rule with `gate = false` reports every night. That distinction is what keeps a nightly report readable as the fleet grows, and `--status` prints which of the two a finding was.

## The two halves

**The deterministic half** is the pass: rule table, families, baseline, gate, action table, verification. It runs without a model (`--no-llm`) and its summary is a different claim, not a worse one — the page labels it `no model` so a reader can tell which they are reading.

**The model's half** (`say.rs`) is bounded three ways:

- **the change gate.** No model is dialled when nothing changed. That is not cost: it is the reason the report stays readable. A nightly agent that narrates an unchanged network produces a page nobody reads, and a page nobody reads is the same as no page. `--force-llm` overrides it so a prompt can be read.
- **capability-matched selection.** The route order and the base URLs come from `common/llm-endpoints.nix` verbatim, and no model id is written in this crate — the model is the one the hub reports, discovered on the pass (`docs/pi-agent-models.md`).
- **the prompt version rides on the output.** Every narrative records model, route, prompt version, call time and elapsed milliseconds, so a change in wording can be compared with the reports it produced. `parse_reply` can only produce an action *id*, and `approve` looks the id up in the action table: a sentence that reads like a command is a proposal, and the proposal is on the page whether or not it was allowed.

The contract is plain text rather than JSON, because a model asked for JSON puts a fence around it, and a fence is a parse failure at 3 a.m.

## Gates, in the order they are checked

1. tier in the allowlist (`--allow-tiers` may only **narrow** the table's declared tiers),
2. action id resolves to a row in the action table,
3. unit or target not on the deny list,
4. per-pass and per-day caps,
5. dry run — which records and performs nothing, and still refuses what the table refuses,
6. verification after the fact.

A run with no token refuses rather than sending an empty credential. A tier the table never declared narrows to nothing: the pass still reports, it just cannot act — and that is an answer, not an error.

## Facts, and where each one lives

The rule table is `common/night-warden-rules.nix`, guarded by `common/check-warden-rules.nix`. Each rule names the table that owns the fact, the URL the fact is read from, and the verb it may use. Three kinds of source, and the reader dispatches on the scheme:

- **a socket on the LAN** — `common_http`, GET-only by construction, which refuses `https` by design;
- **a front-door `*.int` name** — `common_llm::fetch`/`post`, the only TLS in this crate, in one place, with the flag set that keeps a 502 body readable (the body is the only thing that says which upstream died);
- **a file this box's own module renders** (`file://`) — not a network call, so a missing pin file is `unknown`, not `quiet`: the failure is this box's, not a device that chose not to answer.

The families are `self`, `clock`, `dns`, `leases`, `ssh`, `units`, `power`, `prom`, `llm`, `wake`. Each is an arm, not a table: the arms read what the exporter or the API answers tonight.

## Reading the page

Seven panels: now (the phase and how old the answer is), the headline, what it found, what it cannot fix, what it did, what it suggested, provenance. The page is served by this crate's own read-only server and it dials nothing, so a pass that is stuck cannot take it down — every panel is a file, and a file that is old is labelled as old rather than redrawn as current.

`/health` and `/metrics` answer to anyone who can reach them: a scrape target should not need a credential and those values are counts, not facts about the network. Everything else needs the front door's `X-WEBAUTH-USER`, or this crate's token in `X-Warden-Token`. There is no write route: the crate can act, but it does not act because somebody asked the page.

## Verbs

`--plan` (eval-only, prints the rule table), `--ask <rule>` (one rule, one read, writes nothing), `--pass` (the nightly pass), `--serve` (the page, the APIs, `/metrics`), `--status` (the last pass from the state file), `--mcp` (one JSON-RPC body on stdin, one answer on stdout). Six modes, and only `--pass` dials or writes — which is what lets the test suite run without a network: `FakeResolver`, `FakePoster`, and test-only `put`/`put_after` make verification testable without dialling.

`just warden-plan`, `warden-load`, `warden-status`, `warden-ask`, `warden-run`, `warden-tool`, `warden-page`.

## Open items

- The page is LAN by address and deliberately unnamed: a `*.int` name is two rows (`common/int-dns.nix` + `common/front-door.nix`, rules 14 and 24), and naming it is a decision about the door. `machines/services4/status.nix` is the precedent for a box's own page staying unnamed.
- The tiers start at `observe` alone. `wake` and `restart` are rows in the action table, and each row naming one still has to clear the deny list, the caps and the verification read. Nothing is allowed to reach anything until a tier is added on purpose.
- `/metrics` is not scraped yet: `machines/services1/services/observability.nix` carries no row for `:8094`. A metrics endpoint nothing scrapes is the same as no metrics endpoint, so the scrape row is added when the first pass has produced numbers worth scraping.
- Nothing here writes outside its own three directories, and the pass never writes to another box: the verbs go through the endpoints that already exist for them, because a second implementation of a write verb is a second place where the gate can disagree with the decision.
- The first night has no history, so it has no baseline. That is reported as `no baseline yet`, and `self/passAgeS` is the rule that says whether the timer ran at all.
