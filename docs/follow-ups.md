# Follow-ups — the live backlog

Moved out of `AGENTS.md` on 2026-10-14. This file is the index: every item lives in a topic file under `docs/follow-ups/`, grouped by what it is about. **Add an item to the topic file it belongs to (with a date and what blocks it) rather than growing `AGENTS.md`** — that is what keeps the rules file a rules file, and this index keeps the backlog findable.

Narrative of work already finished: the current month's `docs/work-log-*.md`; a month that is closed gets absorbed into the live docs and deleted, and git history holds it.

---

## Nix and build — `follow-ups/nix.md`

- The gate / `nix flake check` (2026-12-20)
- Nix / build
- pi's web search (every box) — `docs/pi-web-search.md` owns it
- `just clippy` has been failing, unobserved, on services1 (found 2026-11-14)
- `cargo test --workspace --offline` cannot resolve on aibox (measured 2026-11-22)
- `cargo test --workspace` is red in `crates/switch-gui` on the hub (measured 2026-11-30)
- `nixos-rebuild switch` did not re-arm `auto-rollback.timer` on services1 (measured 2026-11-16)

## Strata and inference — `follow-ups/strata.md`

- llm-hub / one model on two boxes (2026-12-20)
- aibox / prefill (2026-12-06)
- Strata (services2, and aibox's engine since 2026-10-28)
- pi's inference endpoints (every box) — `docs/pi-agent-models.md` owns it
- Strata's engine corrupts its own store path, which is why aibox's substitution has kept failing (diagnosed 2026-11-14, while deploying `pi-agent`)
- aibox's strata paths: diagnosed and repaired 2026-11-17; two things still open
- services3's Strata engine (the Pascal box) — measured 2026-11-22, `machines/services3/README.md` owns the table
- The inference inventory — `llm.int.leighhack.org` (built 2026-11-28, **not deployed**)

## Machines and the fleet — `follow-ups/machines.md`

- aibox / the cache hub is dead (found 2026-12-31)
- services3 / reachability (2026-12-17)
- Fleet / kernels (2026-12-17)
- services2 / hardware
- services3 / context (2026-12-10)
- services3 / engine (2026-12-11)
- services4 / retirement (2026-12-19)
- Machines / access
- Nightly units that are red on services1 (found 2026-11-03 while reading `is-system-running`)
- Drive wear (fleet) (2026-12-20)
- aibox's own system depends on the Pi Room image's whole desktop closure, so aibox switches rebuild browsers
- `update-containers.service` fails every night on services1 (found 2026-11-17, pre-existing)
- services4 — the fourth services box (adopted 2026-12-03, `machines/services4/README.md` owns it)

## Network and power — `follow-ups/network.md`

- DNS / monitoring
- Router (gw)
- Switches / RADIUS
- UPS and the power-cut path (gw) — `docs/ups-and-fleet-shutdown.md` owns it
- The wake tier: what has to be measured before any of it is switched on
- The Thread border router and the Matter controller (services1) — planned 2026-11-26, corrected 2026-11-27, **both services enabled 2026-12-09** (`infra.matter.enable`, then `infra.thread.enable`), `docs/thread-border-router-2026-11-26.md` §12 owns what was added, §13 what was refused wrongly, §14 the stick in a port and the verbs' four bugs, §15 the Matter-without-Thread decision and the Thread-only BLE correction, §16 the flag that formed the network
- netd — the dnsmasq replacement (built 2026-11-26, not deployed)
- ssh known_hosts / IPv6 (2026-12-12) — the pin holds no AAAA or ULA lines

## Services and apps — `follow-ups/services.md`

- Postgres
- Print servers
- The paper printers, and the Pi Room image that prints to them (`docs/paper-printers.md` owns the evidence)
- Authentik
- The hackspace Slack bot (services1) — `docs/slack-agent-2026-11-16.md` owns it
- The intercom (services1, off Proxmox on 2026-11-16) — `docs/pbx-on-services1-2026-11-16.md` owns it
- The voice assistant (2026-11-16): the four things left open
- The streaming voice turn (built 2026-11-22): shipped in the tree, unmeasured on the network
- The space calendar (services1) — `docs/space-calendar.md` owns it
- The door latch and its feed (services1) — measured 2026-12-01, `docs/home-assistant-on-services1-2026-11-16.md` §"The door's feed" owns the evidence
- Prose — Simplified Technical English (`docs/simplified-technical-english.md` owns it)

## Cameras — `follow-ups/cameras.md`

- Cameras (OpenIPC, VLAN 226) — `cameras/README.md` owns the fleet
- The Slack camera feed (services1) — `docs/camera-slack-feed.md` owns it
- Frigate detection quality (services1) — `docs/frigate-false-positives-2026-11-12.md` owns it
