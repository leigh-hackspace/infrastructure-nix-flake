# Leigh Hackspace Infrastructure Nix Flake

Provides the configuration for various servers running Leigh Hackspack infrastructure.

## Layout

```text
crates/        every Rust crate; one cargo workspace (crates/Cargo.toml)
  common-rs/     the shared in-tree crates (json, oidc, web, pg, service, …)
  <program>/     one directory per service or tool; its Dioxus SPA in frontend/
                 (seven are not workspace members: the four SPAs' `frontend/`s,
                 `whisper-ws/`, `voice-wake/` and `common-rs/ui/` — the reasons are at
                 the top of `crates/Cargo.toml`)
common/        Nix modules shared by every machine (crane helpers, hosts, nginx)
               (every file in here starts by saying what kind of file it is:
                `MODULE` a NixOS module · `DATA` a plain table read by `import`
                · `HELPER` a function modules call (arriving as INFRA/CRANE, or
                imported) · `CHECK` a plain-eval assertion file · `PACKAGE` a
                package `callPackage`d by path — `grep -l '^# DATA' common/*.nix`)
machines/      one directory per machine; services/ one file per service
               (`pi-room-sys/` is the image aibox netboots the Pi Room with, so it
               runs on no box of its own, and `gw/` **is** the network's router —
               live at 10.3.1.1 since 2026-10-21, machines/gw/README.md)
cameras/       the camera fleet's own notes and pins (the firmware is documented in
               the firmware's own repository — AGENTS.md rule 30)
radios/        `firmware-pins.json`: the OpenThread RCP firmware pinned by digest
               (the binaries live outside the flake source; see AGENTS.md rule 30
               and `docs/thread-border-router-2026-11-26.md`)
secrets/       sops-encrypted
windows/       the two scripts a Pi Room board's *Windows* install runs, and nothing
               else: the flake builds the netboot half and owns no Windows service
               (`docs/pi-room-windows.md`)
just/          the recipes, one file per job, imported by the root `justfile`
               (AGENTS.md rule 26: the single justfile was 2338 lines and rule 26's own
                guard could not see it — `git ls-files` was given extensions, and a bare
                justfile has none. It scans `justfile` and `just/*.just` now.)
docs/          reference docs, write-ups and post-mortems — the index of every one of
               them, with what each owns, is the table at the bottom of this file
```

A name that exists in `machines/<m>/` **shadows** the same name in `common/` — `import ./containers.nix` inside `machines/services1/` means that machine's file, while the `./common/containers.nix` in `flake.nix` is the other one. `containers.nix`, `int-dns.nix`, `networking.nix`, `configuration.nix`, `status.nix`, `strata.nix` and `sops.nix` all exist on both sides of that rule.

Build anything in `crates/` with `cargo build -p <name>` from there; `just test` and `just clippy` run the whole workspace. `AGENTS.md` is the rules file — the detail it points at lives in `docs/` (services, builds, DNS, switches, backups, follow-ups).

## Where a fact lives

The question a first change has to answer is "where does this setting come from", and the answer is a five-layer chain: `flake.nix` (the machine list, the inputs, the shared module list) → `machines/<m>/default.nix` (hostName, build farm, the import list) → `machines/<m>/configuration.nix` (stateVersion, kernel, what differs) → `common/base.nix` (timezone, bootloader, sudo, autoRollback) → `machines/<m>/services/*.nix` (the apps). All five can define the same option, and `flake.nix`'s module list is the only place that says which of them a machine gets.

So: one fact, its owner, the other places it is written, and what catches a mistake. Three rows say `nothing`, which is the honest answer and the reason the check cells matter.

| Fact | Owned by | Also written in | Caught by |
| --- | --- | --- | --- |
| A machine's address | `common/hosts.nix` | `common/dns-records.nix` (the reservation) and `common/vlans.nix` (`ipv4`, for the router) | `machines/gw/lib/check-network-tables.nix` — one direction only: every `hosts.nix` address is answered by *some* reservation |
| The NAS address | `common/hosts.nix` (`nas`) | `common/nas.nix`'s `infra.nas.host` **default**, `"10.3.1.6"`, which nothing anywhere overrides | nothing |
| A `*.int` vhost name | `common/int-dns.nix` | ~150 literal `int.leighhack.org` strings across ~45 `.nix` files | `machines/services1/int-dns.nix`: services1 refuses to evaluate unless that table equals the `*.int` vhosts it serves |
| The zone suffix | `CONFIG.LOCAL_DOMAIN` (`common/config.nix`) | the same literals | the router's checks use `LOCAL_DOMAIN`, so the literals are the drift; `docs/follow-ups.md` owns the conversion |
| Which devices exist and keep an address | `common/dns-records.nix` | — | `machines/gw/lib/check-network-tables.nix` |
| Which VLANs and blocks exist | `common/vlans.nix` | the ACL in `common/config.nix` (as nginx text, re-parsed by `machines/gw/lib/network-tables.nix`) | the same check |
| The load/memory rule that makes a box's Servers row amber | `common/health-thresholds.nix` (`loadFactor = 2`, `memAvailMinPct = 10` — the two numbers the fleet calls a box busy or starved by) | `machines/services1/services/observability.nix` builds the `HighLoad`/`LowMemory` exprs **from** it, so the alert board and the page are one rule; `machines/gw/network-status.nix` hands it to the tab's flags; the *numbers* themselves come from each box's `node_exporter` on 9100 (`common/exporters.nix`), which is the same socket those scrape rows read | nothing yet — the crate half is open (`docs/follow-ups.md`'s Servers-tab health item owns the plan and why it was not landed from the router), so only a hand-written expr that stops reading the table is unchecked, and that is the drift this table exists to prevent |
| A runtime secret's path | `common/config.nix` (the `*_FILE` options) | per-service `CONFIG.X` reads, and `machines/<m>/sops.nix` | nothing — a typo is a missing `/run/secrets/<name>` at runtime |
| A build-time secret's name | `infra.buildTimeSecrets` in `common/sops.nix` — one name, one sentence saying why it must be inside a *built* file | the files that `builtins.readFile` a `config.sopsSecretText` path at eval time | the eval throws on a name not in that attrset (and reading a derivation at eval time is what makes `just check` machine-dependent: AGENTS.md rule 22) |
| Which services run | `machines/services1/services/default.nix` | `docs/services.md` (by crate, not by machine) | `nix flake check`, for the *imported* ones only — a parked module is not evaluated at all |
| Which endpoints the **inference inventory** asks, and what each card is called | `common/llm-hub-endpoints.nix` (id, display name, one line of provenance, URL) — and **no model id or context window anywhere**: `crates/llm-hub` asks `/v1/models` and `/props` through the same reader pi uses | the chat-failover rows in `common/llm-endpoints.nix` (the hub, plus the engines `slack-agent` still dials directly) — a decision with its receipt in `docs/llm-hub.md` §6 and an open merge in `docs/follow-ups.md` | `common/check-llm-hub-endpoints.nix` (one implementation, three entry points: `just check-eval`, a flake check, a module assertion) refuses a row the router will not name or the door will not authorise; `just llm-hub-status` prints what the engines said *and* how old it is |
| Which models pi may dial, and their context windows | **the running engines** — `crates/pi-agent-sync` asks `GET {base}/models` and `/props` on every box | the endpoint rows in `common/pi-endpoints.nix` (URL, dialect, verified `compat`, output-limit policy). Nothing else: the checked-in `machines/aibox/pi-models.json` is deleted, because every hand-written copy had drifted | `just pi-agent-status` prints each number *and where it came from*; `docs/pi-agent-models.md` |
| Which store a box substitutes from, and what makes a path acceptable there | `common/build-cache.nix` — the hub's address is `common/hosts.nix → aibox`, and the **public** half of the signing keypair is a literal in that module (`infra.buildCache.trustedPublicKeys`) | the **secret** half is the sops secret `fleet-cache-key` (`secrets/fleet-cache.yaml`, its own file so it dirties no other unit); `machines/aibox/default.nix` says `hubRoots = true`, `machines/gw/default.nix` says `push = false`; `common/nix-gc.nix`'s `keep-outputs` is what keeps the published layers collectable-but-alive at all | the module's own assertions: `hubRoots` is refused on any box `hosts.nix` does not call aibox, and `nix.settings.require-sigs = false` **fails the eval** — the wrong fix when a copy breaks is a write-port on every store on the network. Live read: `just cache-status`, `nix config show \| grep -E 'substituters\|trusted-public-keys\|secret-key-files'` |

| What network tooling a box has | `common/network-tools.nix` — nine packages, one list, read by **both** `commonModules` and `routerModules` | `common/tools.nix` (the non-diagnostic half: an LDAP client and a bandwidth test) and `machines/gw/wan-backup.nix` (the USB/serial half plus `netstat`, the one package name this file refuses to put on every box because its `ifconfig` collides with inetutils'); `ping` and `traceroute` arrive from `inetutils` and the default profile and are deliberately not re-listed | nothing — a tool that is not declared is only noticed when a fault needs it, which is how the 2026-12-04 services2 NIC fault had to be read through `/proc/interrupts` and sysfs because `ethtool` existed on exactly one box (`machines/services2/README.md`, "Network") |

## The four commands

```bash
just check      # the gate: evaluates everything, formats, builds NOTHING
just fmt        # alejandra over every tracked .nix (the only formatter)
just switch     # build + apply + confirm in one chain, on THIS machine
just deploy m   # the same, on machine `m`: ssh in, fetch the commit, build and confirm THERE
```

`just switch` resolves the machine from **`hostname`** — nixos-rebuild-ng's default attr is this box's name — and a session may be running on any box of the fleet, so read `hostname` before anything sshs: every flake machine has this repo and the hop key, so a hop to the box you are standing on succeeds silently into a shell that kept none of the state you had read outside it. `docs/nix-dev-workflow.md` ("Which box am I on?") and AGENTS.md rule 27.

Two things bite, and both are load-bearing:

- **`just check`, not `nix flake check`.** The bare flake idiom *builds* — the devShells, `packages.strata`, `strata-cuda` and `whisper-ws`, ~10 minutes on a lock bump — and a build on `gw` is a compile on the box that answers DNS for the network. `just check` runs the standalone assertion evals, `nix fmt -- --check`, and `nix flake check --no-build`. **That last step is not eval-only in practice**: evaluating the machines reads a derivation (the crane SPA source stubs — the lock-file half closed 2026-10-25), so on a flake source nothing has evaluated yet it needs one trivial source copy, and `--no-build` refuses to do it. Which means it fails on *any* box with a cold store for that source, and permanently on `gw`, which refuses builds by design — so `just check` **skips it on `gw` and prints why**, and `just check-eval` (the evals + format, no machine evaluated) is the router's real gate. A green `just check` on `gw` therefore covers less than a green one on aibox; say so when you quote one. `docs/nix-dev-workflow.md`, "Closed 2026-10-25", has the class, the honest detector, and the decision not to buy the dependency wiring that would close it. The build-shaped recipes (`just check-build`, `just test`, `just clippy`, `just build-frontend`, `just switch-gui-test`, `just network-status-test`) refuse to run on `gw` via `_build-host-guard`. `nix develop` itself now builds nothing — the pinned wasm-bindgen-cli that the four Dioxus bundles need lives in `nix develop .#wasm`, which is a cargo build on a cold box — so `nix develop` at least is safe on the router.
- **Confirm in the same shell invocation as the switch.** Every deployable machine sets `system.autoRollback.enable = true`: activating arms a five-minute timer that reboots into the last *confirmed* generation. `just switch` chains `sudo bash common/confirm-generation.sh` with `&&` for exactly that reason; a confirm in a later session can mark the old generation good, and a confirm of a failed activation disarms the only safety net. The script stops the timer, moves `system-good`, pins the systemd-boot default to the running generation, and refuses unless `/run/current-system`, the `system` profile, `system-good` and the boot default all name one store path — equal is the evidence the box is safe. A generation the bootloader does not boot re-arms the timer on every boot: that is the five-minute reboot loop measured 2026-12-19 (`docs/nix-dev-workflow.md`).

Then, when anything is built rather than just evaluated, `just check-build` (`nix build` of all six deployable machines' system toplevels — compiles everything, activates nothing, writes no boot entry; it is *not* `nixos-rebuild dry-build`, which builds nothing). Budget ~75 min for a nixpkgs bump.

## Applying Config

The rest of the recipes, beyond the four above:

```bash
just boot               # Build for next reboot (chains the confirm script)
just switch-netboot     # Rebuild/switch the netboot setup and restart clients
just deploy gw          # Any machine deploys itself: ssh in, fetch, switch, confirm there
just hard-reboot        # sysrq hard reboot — no orderly shutdown

just confirm            # Mark the running generation good: timer, system-good, boot default
list-generations        # The last "good", the current, and what was booted
```

## Machines

### Services 1

Path: `machines/services1`

Various hackspace services for members. See [README.md](machines/services1/README.md).

### AI Box

Path: `machines/aibox`

Experimental machine with LLMs and Stable Diffusion. Was the network's build machine from 2026-10-17 to 2026-11-23 — it is the 59 GiB box the Strata engine lives on now, and that is what the builds were competing with ([STRATA.md](machines/aibox/STRATA.md)). Always hosts the netboot server for the Pi Room computers. Since 2026-11-29 it is also the fleet's **build cache** — its store is what every other box substitutes from (`common/build-cache.nix`) — and the only box that will build for another, one named machine at a time, with its AI workload parked for the duration and a timer that puts it back (`machines/aibox/offload.nix`, `just cache-warm`). That ordering is not incidental: warming is cheap precisely because the engines can be stopped, and they can be stopped safely because nothing about a warm leaves them stopped.

### Services 2

Path: `machines/services2`

Strata's CUDA engine on the RTX 3060, plus its own status dashboard. Its RAM is the engine's; it was the network's build machine until 2026-10-17, and every box has built for itself since 2026-11-23. See [README.md](machines/services2/README.md) and [STRATA.md](machines/services2/STRATA.md).

### Services 3

Path: `machines/services3`

Strata's CUDA-12 engine on the GTX 1080 Ti (`strata-services3.int`), on a box that came off **another fleet** and had to be moved onto a cable: [README.md](machines/services3/README.md) is the worked example of adopting and relocating a machine — the arrival reading, the account that a first switch would have deleted, the bad DIMM, the trunk-port experiment that had to run *before* the deploy, and the two lists (`shutdownTargets`, a GitHub deploy key) a box is deliberately absent from until something is established about it.

### Services 4

Path: `machines/services4`

The fourth services box, adopted 2026-12-03: an ASUS X99 / i7-5820K workstation that arrived as a fresh NixOS 26.05 **desktop** install on a dynamic lease and now answers `10.3.1.23` on wired VLAN 225. Its first role is `census` — the flake's network tables rendered to one file and asked of the live network on a timer (`machines/services4/census.nix`, `crates/census/README.md`) — which is a *measurement* role: it dials, verifies, and reports, and owns nothing anyone else depends on. [README.md](machines/services4/README.md) owns the arrival reading, the name-and-address decisions, the fact that its switch port carries VLAN 225 *untagged* (unlike every other services box, and `machines/services4/networking.nix` asserts it), and the deploy order the first switch needs (reservation on `gw` first, sops age key and hop key before activation, uid 1000 → 1234 before the switch, and a boot after it).

### The router

Path: `machines/gw`

**The** router since 2026-10-21, at 10.3.1.1: dnsmasq and nftables generated from the shared network tables, the AAISP tunnel, the tailnet client. It leases every address in the building, so read [README.md](machines/gw/README.md) before changing anything here.

### The Pi Room netboot image

Path: `machines/pi-room-sys`

A real `nixosConfiguration` that runs on no box: aibox builds it and serves its kernel, initrd and store over iPXE + NFS. See [README.md](machines/pi-room-sys/README.md).

## The docs

One row per file in `docs/`, which is the whole point: `common/check-doc-pointers.nix` refuses an evaluation where a doc is referenced by nothing, so a write-up cannot be created and then forgotten. `AGENTS.md` is the rules file and its table points at most of these from the task that needs them; this is the map of all of them. A dated write-up whose headline has been falsified, whose hardware is gone, or whose experiment ended in "don't" is **deleted**, with its durable facts folded into the doc that owns the topic first — `git log --diff-filter=D -- docs/<name>.md` is the archive, and `docs/follow-ups.md` is where an open item survives instead.

Every `.md` in this tree, including `AGENTS.md` and this file, is stored as **one line per paragraph**: `common/check-markdown.nix` (`just check-md`, and a step of `just check-eval`) refuses hand-wrapped lines, forced breaks, glued headings/lists/fences and ragged tables. Soft wrap is the viewer's job — the lines are long on purpose and there is no line-length cap — and `.editorconfig` tells editors not to re-flow the source.

| Doc | What it owns, and when to read it |
| --- | --- |
| `services.md` | What runs where — every service by crate, its flags, ports and deploy shape. Read before changing any service's behaviour |
| `building-rust-code.md` | How Rust reaches the store: crane, the transitive `sharedCrates` list, `subSource`, the SPA bundles, why a one-line edit rebuilt 40 derivations before it was fixed — and what a 22-minute deploy actually spends its time on, measured |
| `nix-dev-workflow.md` | What `just check` actually does on each box, the two secret models, the big lock and its holders, detached builds, "which box am I on", the five-minute rollback window, "sharing the store is not delegating" (the cache hub, `just cache-warm`, the parked-AI window), and "never replace a file a daemon has open" |
| `network-upgrade-runbook.md` | A full-fleet repin and deploy, in order, with the gates and what must not move |
| `follow-ups.md` | The open items — the **index**. Each item lives in a topic file under `docs/follow-ups/`, grouped by what it is about; this file lists every section so a pointer that names one still resolves. The backlog this tree keeps, and where a spent post-mortem's durable facts land |
| `work-log-*.md` | The current month's log. A closed month is absorbed into the live docs, then deleted — not archived |
| `router-and-dns.md` | The DNS/DHCP tables, the VLAN blocks, which uplink each VLAN leaves by, the wildcard cert and its checks |
| `router-front-door-migration.md` | The door/origin split as deployed (`gw` terminates, `services1` is a plain-HTTP origin), phase by phase, with the deploy findings |
| `router-ha.md` | Whether the router can be redundant: what CARP-style HA maps to on Linux, the AAISP question that is the real gate, and the four things it does not fix |
| `wan-manager-2026-11-09.md` | Every WAN: how each is discovered, ranked, and re-installed every 5 s, and the break-glass path |
| `netd-2026-11-26.md` | The dnsmasq replacement — built and **not deployed**: the four faults it makes inexpressible, the config contract, the cutover runbook |
| `procurve-switches.md` | The three switches: access, privilege, and the RADIUS root cause behind `Can't reach RADIUS server.` |
| `nas-and-borg.md` | The NAS appliance, its passwordless-sudo trap, and the borg pipeline |
| `ssd-write-endurance.md` | How much a box writes, what its drive reports, and the log levels, the boot-entry limit and the router's exporters that came out of the measurement |
| `monster-proxmox.md` | The hypervisor, its VMs and their storage — nothing there is declarative, and "the flake no longer references it" is not "it is off" |
| `monster-powercut-runbook.md` | What to do with `monster1` and its VMs after an outage |
| `unifi-os-server.md` | The UniFi controller, and why its `.unf` backups are encrypted with a key that is not on disk |
| `pbx-on-services1-2026-11-16.md` | The intercom: five extensions, two handsets, eight WAVs, and no trunk — never was one |
| `home-assistant-on-services1-2026-11-16.md` | HA as a podman unit on services1, the legacy-address forwarder, and the clients it catches dialling `10.3.1.30` |
| `camera-slack-feed.md` | How a Frigate detection reaches `#cameras`: the 2026-12-12 dependency outage that made it silent, the Slack v2 upload sequence and the three ways it can lie, and what `/health`'s verdicts do and do not prove |
| `space-calendar.md` | The space calendar: an event from a ticket page to the public feed, and why the file is not where you write one |
| `events-sync-plan-2026-11-24.md` | The open events plan (Eventbrite as a source, HA as the merge point, `/events` vs `/calendar`) — read before building any second calendar |
| `paper-printers.md` | The two paper printers and the CUPS queues on the netboot image, and why a queue exists whether or not its printer does |
| `printer-servers.md` | The two 3D print servers and why their exporter dials fixed IPv4 |
| `thread-border-router-2026-11-26.md` | Thread/Matter: the radios, the channel rules, the firmware pins, the unit-level traps, and why the flag stays off |
| `pi-agent-models.md` | Which inference endpoints pi may dial, and where every number in its config comes from |
| `pi-web-search.md` | The Brave key, the pinned pi package, and the `"!cat /run/secrets/…"` source that keeps the secret out of the store |
| `slack-agent-2026-11-16.md` | The hackspace Slack bot: design, build receipt, and the two behaviours that must never go through an LLM |
| `voice-assistant-2026-11-16.md` | The voice pipeline, its latency table, and what is proven versus guessed |
| `esp32-voice-satellites.md` | The wire contract for any new audio endpoint — what the gateway offers and what does not exist |
| `llm-hub.md` | The inference inventory: what models are served, the largest context each takes, and what a green guard does not prove |
| `frigate-false-positives-2026-11-12.md` | The measured anatomy of Frigate's false `person` tracks, why a Pascal card can never be this build's detector, and the one lever that measures |
| `homeassistant-frigate-via-device-2026-11-02.md` | Why HA's `via_device` became fatal, and which camera entities it took with it |
| `mqtt-int-legacy-answer-2026-11-02.md` | The socket behind a `*.int` name, the three dials in off-flake runtime files, and the group that answers it now |
| `camera-thingino-migration-2026-10-31.md` | The thingino units: where their endpoints moved to, the mandatory data-partition wipe, and the overlay-shadowing failure mode |
| `camera-thingino-build-deploy-2026-10-31.md` | This repo's half of thingino: the pins, the artifact hashes, the verbs, and what a payload update costs |
| `camera-wifi-cells-2026-10-31.md` | Why two identical cameras delivered 22× different throughput: read the cell before the camera |
| `camera-sd-card-firmware-flash.md` | The OpenIPC flash procedure, measured, including what each U-Boot command destroys |
| `camera-wifi-recovery.md` | An OpenIPC camera that boots with no WiFi |
| `authentik-container-migration.md` | The IdP as the podman stack on services1: the procedure, the receipts, and the four things that are easy to get wrong |
| `authentik-oidc-notes.md` | Every OIDC provider here and the three invisible bites — read before creating any app |
| `auth-posix-logins.md` | How authentik becomes Unix accounts, and why every uid is the ACL on somebody's home directory |
| `pi-room-windows.md` | The Pi Room boards' **other** OS: what pGina's `Locked in Session N` really reports, the four meanings of one TCP timeout, and why one address has two host keys |
| `component-library.md` | The vendored Dioxus primitives, what was measured and rejected, and the gate a new module must pass |
| `thirtyfile-migration.md` | The ThirtyFile container, its first-run folder space, OIDC callbacks and backup paths |
| `grep-dropin.md` | `grep` as ugrep in compat mode: the four classes of difference from gnugrep, and the receipt behind each |
| `ups-and-fleet-shutdown.md` | The UPS, `upssched`'s countdown, the fleet shutdown order, and the wall notice that did not arrive on 2026-11-28 |
| `mail.md` | How mail leaves the space: authentik's reset path to Google's relay, why no credentials are needed, and what `mx1` was |
| `services2-memory-outage-2026-12-27.md` | The services2 memory outage: the OOM kill, the timeline, the ruled-out NIC fault, and the limits of the evidence |
| `simplified-technical-english.md` | The style for text a human reads: the sentence limits, the words not approved, and the counting script |
