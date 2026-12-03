# census — the network's declared facts, asked of the wire

`common/hosts.nix`, `common/dns-records.nix`, `common/vlans.nix`, `common/int-dns.nix`, `common/front-door.nix` and `common/ssh-known-hosts.nix` are the flake's statement of what the network *is*: which name answers where, which address is reserved to which MAC, which vhost the front door serves, which key a box's SSH key is pinned to. The tree guards them exhaustively — `machines/gw/lib/check-network-tables.nix`, `machines/gw/int-dns.nix`, `machines/services1/int-dns.nix`, `common/check-machine-lists.nix`, `common/check-llm-hub-endpoints.nix` — and every one of those guards stops at the same line: **a build cannot ask and an eval must not** (AGENTS.md rule 31). So the one thing no guard can state is whether the running box agrees with the table that configured it.

This crate is that missing half. A timer on `services4` asks the router its own names, the door its own vhosts, the boxes their own pinned keys, and reports every fact whose answer contradicts the table — with the answer, the address it was asked at, and how old it is. It writes nothing, anywhere: no switch NVRAM (rule 16), no DNS record, no file on another box.

`machines/services4/census.nix` is the module (units, hardening, and the rows file's path); `docs/services.md` says which box does what; `common/census-rows.nix` is the helper that renders the tables into the one JSON document this reads (`just census-render` shows it). `README.md`'s doc index points here from the fleet's table.

## The question it answers, in one sentence

> *Did anything we declared stop being true, and when did we last know?*

Every row on the page is one declared fact, one measured answer, and the pair of clocks that make the difference between "broken" and "cannot ask" legible.

## Three verdict states, and why there are only three

`check::State` is `Ok`, `Fail`, `Unknown`, and nothing else. A fourth state — *stale*, *degraded*, *flapping* — would be an `age` **judgement** rendered as a fact, and `page.rs` already renders the age as text next to the state (`4 min`, `2 h`, `stale (70 min)`). A number the reader can see is not a state; a state is a claim this crate can defend.

The distinction that does the work is between `Fail` and `Unknown`:

```text
      declared 10.3.1.23
        │
        ├── the socket answered 10.3.1.23 ──────────────► Ok
        ├── the socket answered 10.3.1.99 ──────────────► Fail   "something answered and
        │                                                       contradicted the table"
        └── no answer: timeout / ICMP port unreachable /
            a truncated DNS reply / a dead TCP port /
            an absent key / a wedged subprocess ────────► Unknown "we do not know"
```

Silence is `Unknown`, and every unreachable target in the tree already says so: `common/dns-records.nix` records `NOENT` as *"the correct answer to 'has this name ever been seen?' — it cannot, and the test for that is `ip -6 neigh show` on the router"*, and `common/monitoring-endpoints.nix`'s gatus `fail_on: timeout` is the same shape from the other side. The reasoning is the whole of `docs/pbx-on-services1-2026-11-16.md`'s: a timeout is not evidence of a wrong answer, and a page that calls it one is a false alarm at 3am on the box that is merely busy.

The **one exception**, and it is deliberate: `dns/aaaa/<name>`. There, `NoResponse` is a `Fail`, because that is the only question in the set a *timeout* answers — a reserved address with no `macs` row and no `clientIds` has nothing to answer a NA at all, and `common/dns-records.nix` states the test:

> *"and 'inside the prefix but owned by nobody' it cannot, and the test for that is `ip -6 neigh show` on the router: `INCOMPLETE` means the address is unowned, which is what a `macs = []` reservation is."*

Asking the router — the box that owns the prefix, the RA flag and the DHCPv6 lease — whether it owns that address is the only check that can fail. An absent `INCOMPLETE` line means the table named no `macs`/`clientIds`/DUID anyone presented, so nobody owns it; and a `NoResponse` after `dns/attempts` sends is the same statement at the network layer. `check::verdict` says so again at the row, quoting the file and the word.

`docs/follow-ups.md` (2026-11-01, `gw`'s `fd23:…:c::2e`) is the real entry this exists to catch:

> *"**the flake's own tables say otherwise** … the router's address has drifted from the address the tree declares."*

## The pass, in one diagram

```text
  common/hosts.nix ─┐
  dns-records.nix ──┤
  vlans.nix ────────┼──▶ common/census-rows.nix ──(builtins.toJSON)──▶ /nix/store/…-census-rows.json
  int-dns.nix ──────┤                                                        │ (0444, no secret)
  front-door.nix ───┤                                                        │
  ssh-known-hosts ──┘                                                        ▼
                                                                        rows.rs::load
   check::jobs(rows, asked, now, interval)  ──▶  Vec<Job>  ◀── the *plan*: id, subject,
        │                                                       declared, source, cadence
        ▼
   pass::run(rows, jobs, cfg)  ──(threads = cores)──▶  Vec<Outcome>  ──▶ check::verdict
        │    every connect bounded: 2 s UDP/TCP, 8 s curl/openssl/ssh-keyscan (under
        │    `timeout(1)`), every panic caught as Outcome::Unavailable
        ▼
   state::Store::merge(previous, fresh, now, duration, interval)
        │    asked this pass → new value + `valueSince`; not asked → carried, same
        │    `valueSince`, `carried: true`; `pass.jobsRun/jobsPlanned/durationMs`
        ▼
   save(state.json)  ──▶  history::append(history-<UTC-day>.jsonl)  ──▶  prune(>400 days)
        │
        ▼
   stdout: "census: 232 facts, 8 asked, 224 ok, 0 fail, 8 unknown, 224 carried in 980 ms"
```

The page (`--serve`) reads `state.json` **per request** and never opens a socket, so a pass in progress — or a pass that died — cannot take it down. That is why a state file that will not parse is an `Err` and the renderer answers `503` rather than `500`: the page outlives the probe by design, and a torn read during `save`'s rename is a retry, not a crash.

## The families, and what each row's `measured` is

| Family (`check::Family`) | A row is | `measured` holds | Red means |
| --- | --- | --- | --- |
| `dns` | `dns/a/<name>`, `dns/aaaa/<name>`, `dns/ptr/<addr>`, `dns/soa/<zone>` | the A/AAAA/PTR answer, or the reason there is none (`NOENT`, `NOERROR-empty`, `SERVFAIL`, `truncated reply`) | the router answering for a name the flake declared differently — or, for `aaaa`, owning an address it has no identifier for |
| `door` | `door/a/<vhost>`, `door/https/<vhost>`, `door/403/<vhost>`, `door/404/<vhost>`, `door/aliases`, `door/refused` | the A answer, the HTTP status, or the alias the name answers as | the door does not answer at the address the tables give, or serves a vhost with a policy its row does not state |
| `socket` | `socket/tcp/<name>` | `open` / `refused` / `timed out` | a name `int-dns.nix` says is answered by a socket is not answering, or something answers where the table says nothing listens |
| `ssh` | `ssh/hostkey/<label>` | `<type> <base64>` from `ssh-keyscan`, or the reason there is none | a box answers with a key the pin file does not name — a reinstalled host, or an address serving the wrong machine |
| `cert` | `cert/notafter/<vhost>` | `days=N` to the leaf's `notAfter` | the leaf expires within 14 days, or `openssl` could read no certificate |
| `machine` | `machine/hostname`, `machine/time`, `machine/pass` | this box's static hostname, its clock offset vs `gw`'s HTTP `Date`, the pass's own numbers | the box's identity or clock drifted — the inputs to every timestamp on the page |

`machine/pass` is the row that makes the *absence* of data loud: it is red when no pass has completed, when the last one failed to record a duration, or when `pass.jobsRun < pass.jobsPlanned` (a pass cut short by `TimeoutStartSec` reports the rows it got, so the pass row going red is the only thing that makes the shortfall visible). `machine/time` re-uses the `dns/soa` probe (`dns::soa_serial` returns the server's `Date`) rather than shelling out to `curl`, and its ±15 s threshold is `docs/voice-assistant-2026-11-16.md`'s, for the reason that file gives: a signed request outside its window is refused by the gateway, and that surfaces as a 401 with nothing wrong with the token.

`machine/hostname` reads `/etc/hostname` and not `uname -n`: the kernel's nodename keeps the **old** name after a `nixos-rebuild switch` until a boot, which `machines/services4/README.md` step 7 measured on this very box.

## Cadence: which facts are asked when

One pass asks everything the interval says is due (`check::cadence`), and the intervals are not uniform, because the costs are not:

| Family / row | Floor | Why |
| --- | --- | --- |
| `dns/a`, `dns/ptr`, `dns/aaaa` | 900 s | ~250 names × 4.5 kB of router-side query cost; a name's answer does not move between passes, and a MAC change is a lease change |
| `dns/soa` | 300 s | one query, and the serial is the zone's own version number |
| `door/a`, `door/https`, `cert/notafter` | 300 s | ~55 vhosts × one TLS handshake each is the pass's heaviest load |
| `door/403`, `door/404`, `socket/tcp` | `interval` | one request per row; they detect a process that died since the last pass |
| `door/aliases` | 86 400 s | a *negative* fact — an alias must not resolve — that nothing can change between passes |
| `ssh/hostkey` | `interval` | the one thing in the set that is cheap, and the only one that detects a reinstalled box on the pass it happens |
| `machine/*` | `interval` | this box answers itself |

A floor longer than `interval` means the row is skipped (`State::Skipped`, invisible in `counts`), so the page's age column is the number that matters most on the slow rows and the `stale` marker is calibrated against `intervalSec` — two intervals, which for a `door/aliases` row is a day and a half and which `page.rs` therefore suppresses on a carried row whose `asked` is already older than the floor.

## The state file, and the two clocks

`state.json` is the page's only input, and two timestamps answer two different questions:

* `askedUnix` — when the row was **last asked**. `page::age` renders it, and it is what `machine/pass` and `/metrics`' `census_row_asked_seconds` use to answer "how stale is *this check*".
* `valueSinceUnix` — when the row's **current value was first seen**, carried through every pass that did not ask. `page::since` renders it and `/metrics`' `census_row_value_age_seconds` exports it, and it is the only number that can say *"the page has been telling you `10.3.1.23` for 19 days without asking since"*.

A carried row keeps its `valueSince` and sets `carried: true`; asking re-stamps both. Those two facts come from different code paths, so the page prints `carried` as text only on a row that is both carried and older than the value it shows — the flag would otherwise be noise on the slowest rows and miss the one case it is about: the page's `ok` is three days old.

History is append-only JSONL, one file per **UTC day** (`history-2026-12-03.jsonl`), pruned by whole files older than `historyDays` (default 400 > 365, so a year survives) — never a partial day, never a file whose name is not a date. A pass that asked 8 rows wrote 8 lines today; `--history <id>` and `/api/history?id=&limit=` read the newest lines back.

## What it cannot prove

Say this before trusting a green page.

* **It cannot state the router's own name.** `dns/a/router.int.leighhack.org` does not exist as a row: `common/dns-records.nix`'s header says the router *cannot* have a reservation for the address it answers from, so `router` is in no `addn-hosts` file the census compares against. Its door vhosts and its host key are checked; its name is not.
* **It cannot see a fact that is not in a table.** A vhost added to `front-door.nix` but not to `int-dns.nix`'s `names` is invisible (rule 24's third class of `*.int` name is guarded elsewhere, not here), and `KEYS.<label>` rows whose single `hostName` is a **name** rather than an address — GitHub's published keys, `github-com-*` — are skipped by `common/census-rows.nix`'s `oneHostName`, because the census dials **addresses**, never names: `may_dial` refuses what it cannot place inside `networks`, and a row naming `github.com` has no address to scan. Filtering on "names exactly one host" is *not* that rule and did not implement it: `github-com-*` has exactly one `hostName`, so a length-only filter emitted the row with `address = "github.com"` in the field the probe dials.
* **It cannot tell "absent" from "no entry".** `KEYS` has no entry for a machine no module names, `RECORDS` has no row for a box with no reservation, `hosts.nix` maps `router` and `gateway` to one address. So a missing `intVhostHosts` line is treated as `NoRecord` (`Fail`) rather than a parse failure, because every other consumer of that file (`check-network-tables.nix`) reads its absence as "the box has no address to answer with". `dns/a/switch1` — `switches` are in `hosts.nix` and in no `RECORDS` row — is red by that rule, and the page's `declared` column says `absent`, which is the sentence the row is making.
* **It cannot prove a name is *only* answered there.** `dns/a/<name>` asks one name at one address; nothing here asks the WAN, a cache, or a second resolver. `door/refused` is the closest thing to a negative control (a name in no table must answer `NXDOMAIN` *at this server*), and it proves only that this server does not answer it.
* **It cannot distinguish an outage from a misconfiguration.** "the router answers `SERVFAIL`" and "dnsmasq's conf on the router is wrong" are the same red row; which one it is, the journal and `just census-status` on the box decide.
* **It cannot ask about a service it has no row for.** This is a table, not a process manager: `frigate`, `home-assistant`, `moonraker` and every other service whose health `common/monitoring-endpoints.nix` dials are not here — this crate checks **declarations against answers**, not liveness.

## Zero external crates

`Cargo.toml` lists only `common-json`, `common-llm`, `common-service`, `common-web` — path dependencies inside the workspace, so `Cargo.lock`'s dependency graph is unchanged and no new `cargo vendor` entry, checksum or audit is introduced (`crates/census/README.md`'s own rule; `docs/building-rust-code.md` owns the build cost). That is why the crate has its own:

| Needed | In-tree answer |
| --- | --- |
| DNS wire format (A/AAAA/PTR/SOA, header flags, compression pointers) | `dns.rs` — 200 lines of `u16` reads over a `&[u8]`, bounded by a `pos < len` check at every field, refusing a pointer that points outside the packet rather than looping (`test_truncation_does_not_loop`) |
| JSON parse and emit | `common-rs/json` (`rows.rs`, `state.rs`, `history.rs`, `check.rs`, `metrics.rs`) |
| HTTPS GET through the door | `common-rs/llm::fetch` — the `curl` wrapper every other probe here uses, so one flag set decides what a status code means (`docs/authentik-oidc-notes.md`'s `-w '\n%{http_code}'`) |
| `Host:` for the vhost checks | `common-rs/http` is an **HTTP/1.0 client that refuses an `https://` URL** (its header says so), so `verdict::expect_for` decides what the row asserts and `dial.rs` passes the host, port and scheme it was given |
| `ssh-keyscan`, `openssl`, `curl`, `timeout` | `dial.rs` spawns them through `common-service`'s `PATH`, each wrapped in `timeout(1)` (`test_subprocess_is_killed_by_the_bound`), and a child killed by the bound is `Unavailable`, not `Fail` |
| Age formatting (`12 min`, `2 h`, `stale`) | `page::ago`, the crate's only formatter — one function, so a day/hour/minute boundary cannot differ between the page and `--status` |
| The page, `/api/*`, `/metrics` | `common-rs/web` (`read_request`, `respond`, `query_params`) — no `json.dumps` in a shell heredoc, no `awk` re-formatting `/proc/net/*` |

## The rows file's schema, and its one guardrail

`rows.rs::load` parses exactly the shape `common/census-rows.nix` renders and refuses a document whose *meaning* is broken, not merely its spelling: `networks` non-empty, `zone`/`dns`/`doorName` non-empty, every `reservations[].name` unique (a duplicate would silently lose a row to `by_name`), every `doorRows[].fqdn` unique, every `hostKeys[].blob` a `<type> <base64>` pair, and every `sockets[].fqdn` an `*.int` name `int-dns.nix` lists in `answeredBy` — the join that makes the port *mean* something (`test_socket_naming_no_answered_by_row_is_refused`). `may_dial` then refuses to build a job for any address outside `networks`, which is what lets the units carry `IPAddressDeny=any` and mean it: an out-of-network address meets an errno, not a packet.

The loader is also the crate's **version gate**: `version: 1` is checked against `ROWS_SCHEMA`, because a row set this version cannot interpret must not be answered with a verdict. `just census-jobs` is the read-only way to see whether the rendered file is the one the running crate expects.

## The verbs

| Command | Does |
| --- | --- |
| `just census-render` | Print the rows file the flake renders — the two `addn-hosts` bodies, the door's addresses, the VLAN prefixes, and the joined socket ports. Eval-only, so it runs on the router, where the tables live |
| `just census-jobs <box>` | The pass's job list as JSON on the box: what would be asked, of whom, against what, and from which table. Nothing dialed — the check that a *running* box has the rows file this crate version reads |
| `just census-status <box>` | `--once`'s line, from the state file, without asking anyone: total/ok/fail/unknown/carried, the last pass's age, and each failing row with its declared and measured values |

`--once`, `--serve`, `--status` and `--jobs` are the binary's four modes; the module wires the first two to `census-probe.timer` and `census.service`. `--once` exits `0` with red rows on purpose: it runs from a timer, and a non-zero exit there is a failed unit whose only effect is to hide the line that says *which* fact is red — what the network answered **is** the output. `--rows` and `--state` are required everywhere; there is no default path, because a wrong path is a page that shows the last state forever.

## Tests

`cargo test -p census` — 82 unit tests, no network and no `localhost`, because a suite that depends on a resolver is a suite that passes or fails depending on where it runs (`docs/pbx-on-services1-2026-11-16.md`'s `resolv.conf` lesson; `just check` on the router, where no test may build, is the reason these run in CI rather than against a live box). What they cover:

* `dns.rs` — every reply flag (`qr`, `aa`, `tc`, `rcode`), a pointer loop, a pointer past the packet, a label length byte missing, a truncated A record, an AAAA read as 16 bytes, and `test_query_is_a_header_and_one_question` pinning the request bytes (`00 01 01 00 00 01 …` plus the encoded name and the wire qtype) so the wire format cannot drift silently
* `dial.rs` — `Date` parsing across two month abbreviations, an `openssl` `notAfter` in both spellings (`261231235959Z`, `260101000000Z`), an `X509v3` section that must **not** leak its `Not After` into the leaf read, a subprocess killed by `timeout(1)` reporting `Unavailable`, an `ssh-keyscan` line with a comment stripped, and `connect_target` bracketing an IPv6 literal
* `check.rs` — the job list's shape: which families get which jobs, the per-family cadence (`dns` every pass, `hostkey` every 3rd, `cert` every 12th), a row with no history always being due, and no job dials outside `networks`
* `verdict.rs` — `NOENT` vs an empty `NOERROR` vs `SERVFAIL` vs a truncated reply vs silence; the `dns/aaaa` timeout-is-the-finding rule and its `v6` mirror; the `vhost` status classes (`4xx` served, `5xx` the door with no upstream, `503` allowed only for an `anubis` row); PTR names compared case-insensitively and against the whole declared set; the `cert` and `hostkey` comparisons; and a job and an answer of different families reporting itself rather than comparing nothing
* `rows.rs` — the schema refusals above, `may_dial` against a v4 and a v6 prefix, and `names_for_addr` returning both names of an address the tables name twice
* `state.rs` — the two clocks surviving a merge, a carried row keeping its value, an empty file meaning "no pass yet", and an atomic save's round-trip
* `history.rs` — day boundaries, `prune` keeping today and refusing a file named `history-notes.jsonl`, and an id with a `/` in it being quoted
* `pass.rs` — a panicking worker becoming one red `machine/pass` row rather than an exit code
* `page.rs` — `&` and `<` in an `evidence` string escaping, and the age/since formatters' boundaries

## The first pass: 35 red rows, 35 of them this crate's fault

Deployed and run for the first time on 2026-12-03: **343 facts, 308 ok, 18 fail, 17 unknown, in 388 ms.** Every one of the 35 non-ok rows was a defect in the checker, and none was a fact about the network — which is the whole reason the verdicts are written as tests:

| n | what it claimed | what it actually was |
| --- | --- | --- |
| 17 | `dns/ptr` red: table says `Henry-iDrac.int…`, wire says `henry-idrac.int…` | DNS names are case-insensitive (RFC 1035 §2.3.3, RFC 4343). A byte comparison had invented a rule the protocol does not have |
| 1 | `dns/ptr` red: `10.3.1.20` answered `mqtt.int…`, the table "says" `services1.int…` | The table says **both** — `mqtt` through `int-dns.nix`'s `answeredBy` — and a PTR reply is one name. The declaration is a set (`rows.rs::names_for_addr`) |
| 15 | `vhost` grey: `HTTP 404` | `common-rs/llm::fetch` reports any non-2xx as an error. Right for its other callers; here a 404 *is* the answer, and an unconfigured `*.int` name does not 404 at all — it never resolves |
| 2 | `cert` red on both of the door's IPv6 addresses: "s_client printed no certificate" | An IPv6 literal reached `openssl -connect` unbracketed, so it parsed no host and printed no chain; the same box completes the handshake seconds later (`dial::connect_target`) |

Two things worth keeping from it. First, **a first run of a new checker is a hypothesis, not a result**: each of these was only distinguishable from a real fault by reading the answer back against something independent — a browser for the 404, `openssl` by hand for the certificate, `dig` for the names. Second, the failure mode they share is *an expectation this crate invented* rather than one a table states (`2xx 3xx` for an app's root, one name per address, case as a fact), which is the argument for `declared` always naming its table and column.

The pass did not find a network fault on its first run. It is not evidence there isn't one: 308 rows agreed, and the one class that could have caught something new (`vhost`) was the one this crate was reading wrong.
