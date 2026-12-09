# network-status frontend

Dioxus (wasm) single-page app for the `network-status` backend (`network-info.int.leighhack.org`), served by `gw`. It polls the backend's JSON API every 5 seconds and renders per-interface bandwidth, nftables conntrack entry counts, CPU/memory/load, the connection table, the DHCP lease table, the Servers table and "potential issues" on hand-rolled canvas charts.

It was a SolidJS + TypeScript SPA until 2026-10-30. The port is the reason this directory now has a `Cargo.toml` instead of a `package.json`.

## Stack

- **dioxus 0.7** (`web` feature) — the only runtime dependency. No router, no state library, no charting library (charts are plain `canvas`).
- **`common-rs/ui`** — the vendored `dioxus-components` subset (`docs/component-library.md`). The tabs are `common_ui::tabs`, the "moving now" control is `common_ui::checkbox`, the direction and lease "show" filters are one `toggle_group` each, and a lease's countdown is `common_ui::progress`; the roles, `aria-selected`, `aria-pressed`, `aria-valuenow`, the roving focus and the `data-state` the CSS keys on belong to those primitives, so they are not written here. **They ship no CSS**, so `index.html`'s sheet is the styling and it keys on what they announce — an app-side class that no rule mentions is a bug, and the suite's last check refuses one.
- **gloo-net / gloo-timers / js-sys / web-sys** — fetch, the poll timer, `Date`, and `CanvasRenderingContext2d`. No `web-sys` feature beyond the canvas and the window.

`dioxus` must stay at the version `common/crane.nix` pins the `wasm-bindgen-cli` against (AGENTS.md rule 18): the generated glue is schema-versioned, so a crate/CLI mismatch is a build failure.

## Layout

```
index.html    HTML shell + the one stylesheet; loads /assets/network_status_web.js
build.sh      calls common/frontend-build-spa.sh network_status_web (the shared recipe)
src/
  lib.rs      module list + the wasm entry point
  app.rs      root component: the tabs and the one panel that is shown
  state.rs    reactive store (signals), the poll loop, hashchange + resize listeners
  api.rs      wire types + fetchers (/api/config, /api/snapshot, /api/history,
            /api/connections, /api/leases, /api/servers)
  connections.rs  the "Active connections" panel: filters + flow table
  leases.rs       the "DHCP leases" panel: filters + lease table with countdowns
  servers.rs      the "Servers" panel: the dial, the lease, the traffic window, the verdict beside each target, and the one Wake button
  wan.rs          the "Uplink" panel: the WAN supervisor's ranking, verbatim from its status file
  format.rs       byte / rate / time / duration formatting
  chart.rs        dependency-free canvas drawing + sparkline
  charts.rs       Bandwidth / Connections / Load average components
  panels.rs       header, status banner, interface cards, issues
```

`connections.rs` and `leases.rs` are the only components that own poll state of their own (the filters), and `state.rs` is the only place that polls. Each table is a second and third endpoint that can fail on its own, so each carries its own error into its panel rather than leaving a screen of nothing where an answer was. The flow table and `charts.rs`'s conntrack graph are different things: one is a table of flows, the other is the size of the kernel's conntrack table over time.

The page is **tabbed** — `Overview`, `Uplink`, `Connections`, `DHCP leases`, `Servers`, `Interfaces & issues` — by question rather than by widget. The active tab lives in the URL fragment (`#leases`), so a reload keeps it and a link can point at one; the tab and the fragment are the same fact in `state.rs`, with `hashchange` making the browser's own history drive the tab.

The lease table's countdown is computed against the **router's** clock: `/api/leases` carries the `now` it read, `state.rs` keeps the offset from the browser's clock, and `Store::router_now` is the only place either is read. A browser whose clock is hours fast would otherwise draw every lease as already lapsed.

Every data table carries the `stack` class and a `data-col` beside each `td`: below 760 px the sheet's `@media` block restacks each row into a card whose cells name their column from that attribute (never `nth-child`, which a reorder would silently mislabel). A new table joins the pattern by carrying both; the phone-width check in `tests/suite.mjs` walks every table screen at 390 px and refuses a table that opted in but did not restate, or restacked without labelling.

## What the port preserved, and the three things it changed

Preserved, because these are the behaviours the imperative version guaranteed and a reactive rewrite loses first:

- a failed fetch keeps the last data and names the panel that failed;
- a draw waits for the mount, then re-runs on every data change, and reads the tab so a chart in a hidden panel is not left at the size it had when it was hidden;
- the lease table's freshness verdict is the **backend's**: `stale` is decided in `crates/network-status/src/leases.rs`, and this page only translates the reason it chose (`STALE_WHY` in `leases.rs`) into a banner, plus `written Ns ago` in the healthy case. The two must not be able to disagree, so there is no second definition of freshness here.
- device-supplied strings (lease hostnames) are text, not markup — the old files needed an `esc()` because they built HTML, and the vnode layer escapes text nodes;
- "moving now" is a **backend** filter (`min_bps`), applied before the row limit, so the first hundred idle rows cannot hide the traffic that is actually moving.

Changed on purpose:

1. **A panel that keeps stale data now says so.** The SolidJS page rendered an error only in its `!data` branch, so once a panel had answered once, later failures left the old table on screen with nothing saying it was old. `connections.rs` and `leases.rs` now add "last attempt failed: <reason>" to the summary line while keeping the rows.
2. **Tabs are the library's, and the suite asserts what the primitive actually promises.** The vendored `tabs` moves the *roving focus* on the arrow keys; it does not activate. Activation is the click, and `app.rs`'s `choose` is what writes the fragment. The old page activated on arrow keys because it had its own tab implementation, so the port is a small behaviour change — a keyboard user activates with Enter/Space on the focused tab.

3. **A dropped stylesheet is invisible to a passing suite.** This item used to read "the markup uses the names the stylesheet defines", claiming the port had fixed the pill and `.warn-text`. It had done the opposite: the SolidJS `styles.css` — which was keyed on what the components emit, because the components were ported from it — was replaced by a sheet written from scratch against names the Rust does not use (`.pill.ok`, `.issues li`, `.controls select`), and it lost the rules for `iface`, `iface-grid`, `dot`, `rates`, `legend`, `sw`, `chart-head`, `conn-*`, `ctl`, `q`, `who`, `addr`, `lapsed` and `low` outright. Everything still rendered, so all ten checks kept passing, for nine days, on a page whose interface cards had no card, whose legend swatches were zero-width, whose rate bars set `width` on an inline element (ignored), whose "all good" pill could not turn green, and whose Uplink tab was never styled at all. Restyled 2026-11-09; the detector is check 12 of `tests/suite.mjs` and the reasoning is in `docs/component-library.md`.

## Build

```bash
just build-frontend network-status      # from the repo root, in the wasm devShell
```

`dist/` is **git-ignored** and built by the flake: `build.rs` (`common-rs/build-spa`) embeds it in the `network-status` binary, which serves it under `/assets/`. This directory used to be the repo's exception — its `dist/` was committed because the npm dependencies were not nixpkgs-cached and the flake could not rebuild it offline (AGENTS.md rule 19). It is now built like the other four SPAs, so that exception is closed.

The binary serves the bundle as **bytes**: `common_web::Reply` carries `Vec<u8>` because one of the assets is a wasm binary, and a bundle decoded as UTF-8 is either an error or a mangled one. See `crates/network-status/src/serve.rs`.

The frontend is its own cargo workspace (`[workspace]` in `Cargo.toml`) and is **not** a member of `crates/Cargo.toml`: it builds for `wasm32-unknown-unknown`, and a member would unify `wasm-bindgen` features against the pinned CLI. Its `Cargo.lock` therefore pins `wasm-bindgen 0.2.128` by itself — the same version `build.sh` runs the CLI at — because a lock that resolves a newer crate is the version mismatch recorded in `docs/building-rust-code.md`.

Tests: `crates/network-status/tests/` — `just network-status-test`.

## API (consumed by this SPA)

| Endpoint        | Returns                                             |
| --------------- | --------------------------------------------------- |
| `GET /api/config`   | `{"wan":"ppp0","title":"Network — router","connections":{…},"leases":{…}}` — the flow table's defaults and the prefixes it calls "ours", and the lease table's `ttl`, row limit and VLAN list |
| `GET /api/snapshot` | latest snapshot JSON (or 503 before first probe)  |
| `GET /api/history`  | full rolling history JSON (ts, per-if rates, conntrack, load) |
| `GET /api/connections` | the flow table: `{connections, hosts, totals, filter, defaults, tracked, active, matched, returned, unaccounted, unparsed, ts, interval}` — see `machines/gw/network-status.nix` and `docs/services.md` for the query contract (`min_age`, `min_bytes`, `min_bps`, `q`, `kind`, `sort`, `limit`) and what each direction means |
| `GET /api/leases`   | the DHCP lease table: `{leases, vlans, networks, vlan_labels, filter, defaults, now, lease_ttl, file, total, skipped, matched, returned, expired, unknown_ttl, generated, max_left}` — query contract (`q`, `vlan`, `net`, `max_left`, `sort`, `limit`) and why a lease's length is recovered rather than read are in `docs/services.md` |
| `GET /api/servers` | the Servers tab: one row per target (`{name, ip, verdict, dial, lease, traffic, status_url, wake}`), each with the evidence beside its verdict, plus the UPS block — the design is `docs/ups-and-fleet-shutdown.md` §8 |
| `POST /api/wake/<name>` | the tab's one write verb: sends the router's magic packet to that target and answers `{ok, name, mac, dest, port, sent}`. `wake.offered` on the row is what decides whether the button is drawn; when it is not, `wake.reason` is the backend's own sentence for which fact is missing, and the cell prints it. The credential is **not in the bundle** — the front door injects `X-Status-Token` (`lanToken = true` on the `network-info` row in `common/front-door.nix`), so the page cannot leak it and no cross-origin page can forge it; a 403 or 429 is shown in the cell, verbatim. Never press it from a test: `tests/suite.mjs` drives the 403 instead. §8's 2026-12-08 amendment is the decision. |

Both tables are polled on the same 5 s tick as `/api/history`. The lease table re-reads dnsmasq's file on the router side (a 3.5 KB read for ~50 rows), so polling it is cheap and it keeps the countdowns honest without a second timer.

`/api/leases` answers **503 with the operating system's reason** when it cannot read the file, and the panel shows that as an error. It never answers an empty table for an unreadable file: "no DHCP clients" is a conclusion an operator would act on. `machines/gw/lease-reader.nix` is the module that decides who may read the file.
