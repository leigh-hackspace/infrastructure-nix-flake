# Work log — November 2026

The record of what changed and what the changes proved, for the month the fleet
became five machines. `AGENTS.md` is rules; `docs/network-upgrade-runbook.md` is the
procedure; this file is what happened, kept because three of its findings changed that
procedure. Still-open items live in `docs/follow-ups.md`.

## 2026-11-26 — the third silent IPv6 outage, and the watch that ends it

`ping -6 google.com` failed on `services1` and `services2` at 15:55. Both held their
`2001:8b0:1d14:225::/64` and ULA addresses and both had **no IPv6 default route**:
`router-lan` had lost carrier 11:08:28–11:13:26 that morning, dnsmasq's *unsolicited* RA
timer died with the flap, and the advertised default's 1200 s lifetime had expired four
times over since. Third occurrence (2026-10-21, 2026-11-19), and the interesting part is
how little was broken: dnsmasq running, answering DNS, DHCP and *solicited* RAs; every
`*.int` name answering on-link; no failed unit anywhere. A 70 s capture on `vlan225` held
zero type-134 frames, `systemctl restart dnsmasq` at 16:00 put an advertisement on the
wire inside seconds, and all three wired boxes re-installed `default … proto ra` without
being touched.

`machines/gw/ra-watch.nix` is the answer and `docs/follow-ups.md`'s open item is closed:
a timer that counts the advertisements themselves on every `ra`-advertising VLAN
(one `tcpdump -p -c 1` each, 150 s window), restarts dnsmasq when they stop, and posts to
Slack *and* fails its unit, because a red unit on gw is otherwise invisible
(`observability.nix` has no alertmanager receiver). The window is chosen against the
1200 s lifetime, so the repair lands before any client loses its route.

Two measurements corrected the plan in the follow-up item, and both are in
`machines/gw/README.md`:

* **`nstat Ip6OutMcastPkts` cannot answer the question.** In the 150 s that carried exactly
  three advertisements it moved 36379 → 36394 (+15), so ~40 % of its traffic is other IPv6
  multicast — a dead RA timer leaves it moving and the check would never fire. A guard that
  cannot fail is worse than none.
* **tcpdump *does* see this box's RAs.** The README said it could not, on the strength of
  two 90 s captures after the 2026-11-19 repair that held no type-134 frame; the real
  cadence is 51–52 s (measured 16:02:57.75, 16:03:49.75, 16:04:40.75), and the journal's
  35 s/64 s/304 s gaps are *solicited* replies. A capture is usable evidence in both
  directions, which is what the check relies on.

Also found while measuring, and not fixed here: **`aibox` (10.3.1.32) is off the network
entirely** — no ping, no ssh (`No route to host`) — which is unrelated to the flap and
needs a look at the box.

**Deployed and exercised on the box (2026-11-26).** The unit's first two runs took 38 s
(16:08:49) and 38 s (16:11:28) — the time the slowest VLAN's next advertisement took — and
the scheduled cycle settled into 11 s runs every 2 min. The repair path was then driven on
purpose, which is the only way to test it on a working box: the script takes
`<window> [<recheck>]` (documented in its header), so `sudo <store>/ra-watch 1 90` asked a
question it could not answer in a second — no RA in the window, a **real**
`systemctl restart dnsmasq` at 16:12:14, advertisements on all three VLANs back within
2.4 s, one Slack message, exit 1. All three wired boxes kept their `proto ra` default route
(`expires ~1195` straight after), `/api/leases` answered `"stale":null` with 66 leases, and
`systemctl --failed` was empty on gw.

That test found the first version's one bug, and it is the reason the test was worth doing:
`tcpdump -c 1` leaves a **1-byte newline** in its stdout when `timeout` kills it, so
`[ -s file ]` called every window a hit and four 1-second attempts all "passed". The test
is the word `router advertisement` in the line now, and the module says so where it does
it.

## 2026-11-15 — a whole-network repin and deploy: what a five-box upgrade actually costs

First **full-fleet** run since `services3` joined (2026-11-11), and the first where the
repin moved an **engine**. Commit range `63e7015` → `00a85f5`; run from `services1`
(`hostname` read first, as rule 27 demands), all five boxes ended on one commit and one
lock with clean trees.

**Inputs.** `nix flake update` (every third-party input at once, which is what was asked
for — Phase 2's "decide what moves" was overridden by the request, so the engine move
below was accepted rather than avoided). Moved: `nixpkgs` `319e4cebe` (2026-10-14) →
**`2074cc672` (2026-11-12)**, `crane` → `79fd63528`, `nixos-utils` → `246843f70`,
`sops-nix` → `11e5885d2`, `llama-cpp-upstream` `7bcbc04fb` → **`e574a17b0`**.
Did **not** move: `strata` (both engines untouched, so the per-card `STRATA.md`
measurements still describe what is deployed), the `llama-cpp` fork pin,
`door-entry-management-system`, `nix-software-center`, `nixos-appstream-data`.

**Result.** All five boxes `26.11.20261014.319e4ce` → **`26.11.20261112.2074cc6`**, 0
failed units everywhere, `cur == good` everywhere, endpoint probe **byte-identical** to
the Phase 0 baseline, prometheus 15 up / 0 down, `front-door-cert-check` green with
`issuer=C=US, O=Let's Encrypt, CN=YE2`. Postgres 17.11 → 17.12 (same major, restart
only). Order used: `services1` → `aibox` → `services3` → `services2` → `gw` (the
runbook's default, with `services3` inserted as the leaf it is).

**Kernels and drivers — three boxes needed a reboot, and only two got one yet.**
`6.18.56 → 6.18.63` on `services1`/`services2`/`services3`/`gw`, `7.2.10 → 7.3.4` on
`aibox`. The NVIDIA **driver** also moved: `services2` `595.104.02 → 595.112.07`,
`services3` `580.178.04 → 580.196.07`. That second fact is the one that bites, and it is
the three new findings below.

### 1. A GPU box cannot be *switched*; it has to be switched **and rebooted**

The runbook already says a kernel bump with out-of-tree modules wants a reboot, and
frames it as "the module will not load on the running kernel". Measured 2026-11-15, the
shape is worse and more visible than that: activation **restarts the GPU unit into a
userspace that no longer matches the loaded kernel module**, so the endpoint dies on the
spot. On `services3`, `llama-server` went `active → activating` and never came up;
`nvidia-smi` said `Failed to initialize NVML: Driver/library version mismatch`; the
engine's `/health` was empty and the door 502'd. Same on `services2` for `strata` a few
minutes later. Nothing had gone wrong with the configuration — the generation was fine,
`cur == good`, zero failed units; the *running kernel* was the problem.

So on a box with `hardware.nvidia` (or any out-of-tree module its services actually
open), the deploy is one invocation: `switch && nixos-confirm && reboot`. And once the
engine is mismatched, **the reboot is not a risk to be weighed, it is the repair** — the
endpoint is already down, so there is no outage to avoid, only one to shorten. `sudo
reboot` after the confirm, poll for ssh, then poll the engine's own health: `services3`
was back at `{"status":"ok"}` 17 s into the boot (model load took ~1 min more),
`services2` ~1 min in. Both then passed the check the module itself documents, which is
the point: `services3`'s embedded UI still returns the built HTML at 1.0.0, so the
silent-empty-asset-table fault did not return with the version bump.

The three boxes that are **not** yet rebooted (`services1`, `aibox`, `gw`) are healthy
because nothing restarted into a mismatch there — `services1`'s Coral keeps working on
the already-loaded `gasket`, and `aibox`'s `amdgpu` is in-tree. They each carry a new
kernel in their generation and will take it at their next reboot; `gw`'s reboot is a
network-wide DNS-and-front-door outage, so it needs a window, not an agent.

### 2. `just check-build` is a disk hazard on `services1`, and a GC throws the gate away

Two separate traps, both hit in one run, both expensive.

`check-build` builds **all five** toplevels from the box you stand on, and nix copies
every one of those closures *back to that box*. `services1` went from 72 % to **99 %
full (3.6 GB free)** mid-run — on the box holding postgres, nginx, SSO and frigate. It
is not "a full build costs ~25 GB" any more; five machines' system closures on a nixpkgs
that has moved a month is more than that, and the failure mode is a live box with no
space rather than a slow build. Recovery was `nix-collect-garbage` (99 % → 54 %, ~50 GB
back; `aibox` needed the same twice, 55 GB then 30 GB more).

Then the trap inside the recovery: **`nix build --no-link` — which is exactly what
`check-build` runs — creates no GC root.** A `nix-collect-garbage` between the gate and
the deploy deletes every output the gate produced, so the deploy recompiles from
scratch. That is how a "Phase 3 finished, nothing to build" `services1` switch ended up
recompiling ~700 derivations, and why the same happened on `services2`. The builder has
the same property in a nastier form: outputs `aibox` built *for other machines* are
unreachable **there**, so its own nightly GC collects them.

What to do instead, and what worked here: after a reclaim, **finish the gate on the box
that will run the closure** (`nix build .#nixosConfigurations.<m>...toplevel` *on* `<m>`,
or on the builder for `gw`, which cannot compile), and treat "GC" and "deploy" as
mutually exclusive steps — if you must GC, re-run the gate afterwards and expect the cost
in compile minutes rather than being surprised by it mid-activation.

### 3. The thing holding the big lock was not mine: `nixd` did it, twice

The docs' recipe for a hung nix command is "find the survivor of your aborted call and
kill it", with `pgrep -f "nix eval|nix build"`. On both `services1` and `services2` that
pgrep found nothing, because the holder was **`nixd`** — Zed's remote server starts it,
it forks `nixd-attrset-eval`, and each of those keeps a `nix-daemon` child that holds
`/nix/var/nix/db/big-lock`. On `services1` it had held the lock **1 h 56 min** while
`nixos-rebuild switch` sat motionless on `nix-instantiate --find-file nixos-system`;
`services2` showed the identical shape 90 s after its deploy started. Both unblocked
*inside one poll* of killing them.

Two things worth keeping: the detector is a `/proc/*/fd` scan for `big-lock` **printed
with the holder's ppid** (the ppid is what names it as an editor server rather than a
build), and `SIGTERM` does nothing — the workers were blocked in `flock`, so the
`nix-daemon` children had to be `kill -9`'d. Killing them costs an editor its Nix
IntelliSense until it respawns `nixd`, which is not a service and not anyone's session;
waiting it out costs the deploy. Recipe is now in `docs/nix-dev-workflow.md`.

### The repin moved `services3`'s engine, and two hand-copied facts had not followed

`llama-cpp-upstream` is tracked on its default branch on purpose, so a repin moving it is
correct — but `machines/services3/llama.nix` holds **copies** of two facts about that
tree rather than derivations of it, and both were stale: `npmDepsHash` (upstream changed
one UI dependency's `resolved` URL from a `codeload` tarball to a `git+ssh` ref, so the
lock hash moved and the build refused with `ERROR: npmDepsHash is out of date`, *inside*
a toplevel build — nowhere near the thing that caused it) and `version = "0.9.0"`, while
the tree's own `CMakeLists.txt` had moved to `1.0.0`. Same class as rule 31: a fact about
a moving thing, hand-copied, drifting silently.

The repin also **falsified the reason the input exists**, in four places at once. Every
copy of the sentence said nixpkgs' `llama-cpp` is 0.6.0 and has no `lfm3`; at the new
lock `pkgs.llama-cpp` is **0.9.0** (tag `v0.9.0`) and that tag ships `lfm3.cpp` *and*
`qwen35.cpp` — both arches this box serves. So the input now buys a *pin*, not a
capability, and `docs/follow-ups.md` has the collapse-onto-nixpkgs question open as the
engine decision it is (0.9.0 is a downgrade of a live endpoint whose flags are measured at
this pin). Corrected in `flake.nix`, `machines/services3/llama.nix`, its `README.md` and
`docs/services.md`, with the three curl-and-eval probes that re-verify it in seconds
without building.

### Two things the runbook said that this run proved better

- **The netboot dance is a pre-step, not a retry.** Phase 7 tells you to expect `aibox`'s
  switch to exit 4 on `exports-netboot-squashfs.mount` and to fix it with `umount -f -l` +
  `mount -a` + switch again. This run did the `umount -f -l` **first** (after checking
  `ss -tn sport = :2049` was empty), and activation then *started* the mount unit on the
  new store path and exited 0 — no exit 4, no armed rollback countdown, no retry. Same
  conclusion the doc reaches, but the cheap order is the one that never arms the timer.
- **`just deploy <machine>` is the right verb everywhere, including for the router.**
  All five went through it (`services1` via `just switch`, being the box in question), it
  chained every confirm correctly, and it degenerated to the local path exactly when
  appropriate. `gw`'s deploy still evaluated on itself and compiled nothing
  (`max-jobs = 0`, zero `rustc` on the box during its own deploy — re-measured).

### Checked, unchanged, and deliberately not touched

- `nix flake check --no-build` fails at the new lock on
  `…-sops-secret-pg_pass.drv is not valid` and at the **old** lock on
  `…-filestore-web-src.drv is not valid`. Same documented class (an eval reading a
  derivation, rule 22), verified against clean HEAD before being attributed to anything
  (rule 9). `just check-eval` is green at both locks.
- **`ai.int.leighhack.org` / `ai.leighhack.org` 502, and that is the designed steady
  state.** A 502 with no baseline looked like the run's fault; it is not.
  `machines/aibox/strata.nix` clears `llama-server`'s `wantedBy` because llama-server's
  ~33 GB of GTT and strata's 35.5 GiB arena cannot coexist, and its own comment says
  those two vhosts "502 while strata has the box". `llama-server.service` was stopped
  **2026-10-28** and has been `linked`/`inactive` ever since — 18 days before this run.
  The real finding is the gap around it: **no gatus check covers `ai.*`**, so a
  permanently-502'd origin row is invisible to every gate the repo has. Worth a row in
  `common/monitoring-endpoints.nix` that says *which* of the two engines is expected to
  own the box, so the check can be green for the right reason.
- `services1`'s pre-run failed unit `borgbackup-job-backup-srv` was cleared by the
  switch's unit reset; the borg timer itself is unchanged. Pre-existing known-bad
  endpoints (`3d-{1,2,3}.int`, `woodwork.int`, `status.leighhack.org`) were still
  known-bad and identical — the diff is against the baseline, not against green.
- Nothing imperative on the off-flake side moved: `monster1` untouched, the authentik
  appliance VM still stopped, switches untouched (no NVRAM write, rule 16), the Pi Room
  **clients not rebooted** — `aibox` re-exported `/exports/netboot-squashfs` from the old
  store path to the new one with zero NFS clients on `:2049`, so the ten clients pick the
  new image up at their own next boot.

## Part two — the inference outages, the safety net that worked, and what the checks missed

Written after the fleet had landed, because three things the morning's write-up could not
see turned out to be the part worth keeping.

### Both inference endpoints went down, and the reason was not the repin

`strata.int` (services2) and `llama.int` (services3) were both 502 from the front door while
every unit on both boxes read `active`, `just check-eval` was green, and each box's
generation read `cur == good`. The cause was neither the repin nor the front door:
**the switch had installed new NVIDIA user-space over the kernel module the old generation
loaded.** The repin moved both driver packages, and each box's running kernel was still
loaded with the previous module, so the CUDA/HIP stacks could not talk to the cards:

```
nvidia-smi: Failed to initialize NVML: Driver/library version mismatch
NVML library version: 595.112      ← user-space, from the new generation
/sys/module/nvidia/version: 595.112.01  ← kernel module, from the running kernel
config.hardware.nvidia.package: 595.112.07  ← what the new toplevel belongs to
```

The mistake in the reasoning was checking `strata.service` and finding it `active`. With
`INFRA.mkNeverGiveUp` a unit in this state does not crash — it starts, cannot initialise the
card, and the engine answers 502 or never finishes loading. **Unit state is not proof an
engine can see its GPU.** The fix was the reboot the runbook already told me to defer, and
it is exactly why Phase 9 exists — the procedure was sound, and I talked myself out of it at
02:55 to save a few minutes of inference downtime.

The same trap exists for a kernel bump that is not a driver bump. On the box with no failed
units, no disk problem and a green check, `uname -r` is the only thing that says whether the
generation you switched to is the generation you are running: services1 and gw are both on
`6.18.63` generations and were still running `6.18.56`.

### The fleet's own safety net fired, and I nearly walked into it

The first `just deploy services2` did not get as far as the switch. Its remote half died at
status 4, and the answer was not in the service logs but in `journalctl -u auto-rollback`:

```
Nov 15 03:41:01 aibox auto-rollback[472794]: aibox has been switched to a new generation
Nov 15 03:41:01 aibox auto-rollback[472794]: but the operator has not confirmed ...
Nov 15 03:42:31 aibox auto-rollback[472794]: REBOOTING into /nix/var/nix/profiles/system-good
```

aibox had been switched minutes earlier and left unconfirmed, so the five-minute countdown
expired and the box rebooted itself into `system-good` — correctly, exactly as designed
(`AGENTS.md` rule 4). Two consequences worth knowing: `just deploy aibox` then **fast-
forwarded its checkout while the box was mid-boot**, which is what made the following
services2 switch fail while its checkout was at `00a85f5` with no generation built from it;
and the deploy of whatever you are standing on can reboot under you without you having typed
anything. **The rule this teaches is not "be careful with `deploy`" — it is that a fleet-wide
run must land and confirm every box it switches, including its own, and confirm it in the
same invocation.**

### Three findings about how this repo is actually built

1. **The big lock was held for 1 h 56 min by an editor, not a build.** `just check-build`
   and `just deploy` both hung with no CPU and no output. The command this repo recommends
   for that symptom (`pgrep -f "nix eval|nix build"`) found nothing, because the holder was
   `nixd` (a Zed remote-server language server from a session opened earlier) driving
   `nix-daemon --stdio` children — the same shape on services1 and services2. `/proc/locks`
   names it directly: resolve the `big-lock` inode, match the `->  FLOCK` line, read the pid
   **and its parent**. `SIGTERM` did not release the lock (the daemon retried); `kill -9` on
   the daemon children did. `just store-lock` is that lookup.
2. **`check-build` is not disk-safe on a live services box.** Five fleet closures on
   services1 took `/:` 72 % → 99 % (3.6 GB free) while it served postgres, nginx, SSO and
   frigate. Recovery needs a GC, and a GC at that moment deletes the gate's own outputs —
   `nix build --no-link` writes no GC root, so "run the gate, reclaim space, deploy" is a
   trap: every later deploy recompiles. (Measured the hard way: after one GC, services1
   rebuilt ~700 derivations it had already built hours earlier, and services2 rebuilt its
   CUDA engine and a few hundred npm tarballs.)
3. **The remote-builder failure mode has changed, and the old workaround is obsolete.** The
   runbook's Phase 7 note described the hop dying with `kex_exchange_identification:
   Connection reset by peer` seconds in and needing a hand-written `/root/.ssh/config`. That
   fault is fixed — `common/ssh-known-hosts.nix` is now the pin and
   `common/ssh-hop.nix` writes `/etc/ssh/ssh_known_hosts` (rule 25), and this run's
   remote builds were clean. The failure mode now is *mid-build* (`builder dies during a
   long crate compile` → `error: cannot build ... on the remote machine`) which is harmless:
   `nix.distributedBuilds` falls back to local and the rebuild continues. So the note about
   root's ssh config is history and says so.

### What the checks did not cover

The gate proved it catches the class it was built for, and its limits are now written down:

- `just check-eval` is green while a **runtime** mismatch between kernel module and
  user-space is certain. No eval can see it; only a run-time check can (see the guard below).
- `nix flake check --no-build` cannot run on a *new* source path — the first build-shaped
  command after any tracked edit fails on `…-sops-secret-<name>.drv is not valid`, because
  every build-time secret drv is keyed to the flake source. So the flake step answers
  "has this source been built here yet?", not "does this lock evaluate?" — worth knowing
  before chasing it.
- `check-doc-pointers` §2 (every tracked file in a machine dir must be reachable from an
  import list) fired on the parked module and passed when it was imported, proving the
  `# PARKED` marker is the only thing that keeps such a module inert — a new parked module
  must go through the same two steps (import it so §2 is satisfied; mark its own header).
- gatus watched nothing in the inference group, so neither outage was visible on the board.

## What was made structural out of it

Written the same day, from the measurements above rather than from the narrative — each one
exists because this upgrade paid for it.

- **`common/gpu-driver-match.nix`** — `infra.nvidiaDriverMatchGuard.units = [ "strata" ]`
  (services2) and `[ "llama-server" ]` (services3) prepend an `ExecStartPre` comparing the
  version `config.hardware.nvidia.package.version` this system was **built** for against
  `/sys/module/nvidia/version` the running kernel **has**, and refuses to start with the
  reason and the fix. It fails loudly rather than silently because `INFRA.mkNeverGiveUp` is
  already on both units, so a refusal becomes a legible `activating` retry state that
  self-heals on reboot — and it replaces the "`strata.service` is active" reasoning that
  fooled the morning. It exits 0 when no module is loaded at all, because on a box where GPU
  passthrough is in flight that is not this fault. Both branches were exercised on the box
  before shipping: the match, and a copy of the rendered script with the expected version
  perturbed.
- **`just pending-reboot [machine]`** — running kernel vs the current generation's kernel,
  plus the NVIDIA module and whether `nvidia-smi` agrees. It answers "the deploy said
  Success and the inference is down", and it found three boxes (services1, aibox, gw) still
  running the previous kernel because the upgrade did not reboot them — a fact no unit
  state, profile listing, or `just check` expresses.
- **`just store-lock`** — resolves the `big-lock` inode through `/proc/locks` and prints the
  holding pid **and its parent**, which is the only way to see that an editor's `nixd` owns
  the store.
- **`just check-build` takes a machine and roots its output.** It was a hard loop over all
  five toplevels; it is now `check-build [machine|all]`, because the 2026-11-15 shape of the
  job was one box's service config, and there is no reason to assemble five fleet closures
  on the live services box to answer it. It refuses below a disk floor (`_disk-headroom`,
  overridable), prints free space as it goes, and symlinks each toplevel into
  `/nix/var/nix/gcroots/check-build/<m>`. Measured while writing it: an unrooted
  `nix build --no-link` output is deleted by the next GC, a symlink-rooted one is not
  (`nix store delete` refuses with *still alive*), and **a text gcroot file listing store
  paths is silently ignored** — the path was deleted anyway — which is worth knowing because
  the nix docs make you expect it to work. `just check-build-clean` drops the roots.
- **`just deploy` does the `aibox` netboot dance itself** (lazy-unmount the squashfs export
  before the switch, since a nixpkgs bump moves its store path and activation cannot restart
  a boot-generated mount onto the new one), prints the target's disk first, never confirms a
  failed switch on the local path, and finishes by printing `just pending-reboot <machine>`
  so "switched but not rebooted" is said when it becomes true rather than discovered at the
  endpoint.
- **Three inference endpoints are now watched.** `strata.int`, `strata2.int` and `llama.int`
  `/health` joined `common/monitoring-endpoints.nix` as an **Inference** group: both failures
  of this upgrade were engines 502-ing with zero failed units, and gatus had no row for any
  of them, so the board could not have shown either. The public `ai.*` names are deliberately
  absent — they answer 502 as the *designed* state while `strata` owns aibox's GTT, and a
  check that is red by design trains people to ignore the board; giving it a stated
  expectation is open in `docs/follow-ups.md`.
- **The builder's GC cost is specified rather than suffered** — `docs/follow-ups.md` carries
  the design (one symlink per machine under `/nix/var/nix/gcroots/deployed` on aibox,
  `ln -sfn` so the previous generation ages out automatically), the measurements that say why
  it is not in tree yet (aibox holds **zero** paths of the services3 generation running on
  services3, so there is nothing to root; a client→builder `nix copy` dies on `Too many
  authentication failures`, the `IdentitiesOnly` trap that same item lists), and the order
  the fix has to go in. It was written, tested, and **removed** rather than shipped
  half-working: a GC root pointing at a path the machine does not have protects nothing and
  reads like protection.

### End state, read off the boxes rather than asserted

All five deployable machines on `331f45a` with clean checkouts (services2, services3 and gw
needed the peer-fetch fallback — they have no GitHub key of their own, and `git fetch origin`
quietly failing is indistinguishable from "already up to date" unless the recipe says so,
which `just deploy` does). `cur == good` on all five; `systemctl --failed` empty on all five;
gatus reporting **37 of 37 endpoints UP**, which includes the three Inference rows answering
200 through the front door at 2–30 ms — a better end state than the pre-upgrade baseline, on
which `3d-{1,2,3}.int`, `woodwork.int` and `status.leighhack.org` were red. Three boxes are
**deliberately left pending a reboot** because the kernel moved and none of them can afford
the window yet: `services1` (`6.18.56` running, `6.18.63` wanted — it hosts postgres and the
IdP), `aibox` (`7.2.10` → `7.3.4` — the builder, whose netboot export the Pi Room clients are
booting from), and `gw` (`6.18.56` → `6.18.63` — the router, DNS and front door: rebooting it
drops every tunnel and every vhost for a minute). `just pending-reboot` names exactly those
three, which is the point of having it: the fleet now carries a list of what is not finished,
instead of that fact living only in whoever read `uname -r`.

## 2026-11-16 — a voice assistant, and the two things the camera cannot do

Asked for a smart speaker out of `cam8`, with the parsed request going to the bot that
already answers in Slack rather than a second brain, plus a web page so any phone or laptop
can be the speaker instead. Shipped: `crates/voice-assistant` (a loopback gateway — whisper,
the bot, piper — and a camera satellite), `slack-agent listen` (the bot's answer on a
loopback socket, no Slack, no token in its environment), and an Assistant card on
`whisper.int.leighhack.org` that does push-to-talk and hands-free on the wake word the page
already runs in WASM. **The camera's speaker is off**, and the page answers out loud.
Design in `crates/voice-assistant/README.md`, receipts in `docs/voice-assistant-2026-11-16.md`.

Four things were only knowable by measuring, and two of them killed a plan:

* **`cam8` has no ALSA.** No `/dev/snd`, no `/proc/asound` — SigmaStar MI driven by `rad`, and
  `rac record`/`rac play` are the only way in and out. One core, 36 MB. So nixpkgs'
  `services.wyoming-satellite` — the obvious "don't write it yourself" answer, sitting right
  there in the same pinned tree as `wyoming-piper` and `wyoming-openwakeword` — **cannot run
  on it at all**: its `arecord`/`aplay` have no device. The whole Wyoming/Home-Assistant route
  died on that one row, and with it the option of not writing this code.
* **No echo canceller, on either side** (`rac status`: `aec: false`, `ns: false`, `agc:
  false`). Not a tuning problem: a device that listens while it speaks transcribes its own
  answer into a new question. So the satellite is half-duplex by rule — audio captured during
  playback is dropped and counted — and the numbers a future server-side AEC needs
  (`audio_ms`, `played_at`) are recorded now so that work is not a guess.
* **The mic works and hears the wrong thing.** `rac record -d 3` → whisper in **2.7 s** →
  `' (soft music)
'`. The pipeline is right; the space has a stereo. That single transcript
  is why the gate is three features rather than an energy threshold, and why the release
  includes a verb whose whole job is to sit in the room and count
  (`just voice-probe` → `probe_false_positives`).
* **The turn's budget is the model.** whisper 2.7 s (on **CPU** — see below), piper 2.5 s,
  one-tool answer 7.7 s: ~13 s spoken end to end, and minutes if the model decides to be
  chatty. Hence `MAX_SPEECH_TOKENS = 200` against Slack's 700, a spoken system prompt that
  forbids bullets and URLs, `spoken.rs` as the backstop when it ignores them anyway, and the
  observation that the biggest available win is the deterministic `events_window` path that
  calls no engine at all.

Two documentation corrections fell out, both of the AGENTS kind (a comment believed longer
than the box): `machines/aibox/whisper.nix` asserted since 2026-09-02 that the unit "cannot
(re)start" because `--device 1` no longer exists. The live unit is `active`, `NRestarts=0`,
started 2026-11-15, and answering — it does not crash, it **silently falls back to CPU** (no
`/dev/dri` fd, its own `system_info:` line names CPU and no Vulkan, `--help` reports exactly
one Vulkan device and it is llama-server's). A stale "this is broken" comment had been
pointing at a service that had been quietly running on the other backend for two months,
which is the same failure shape as the `mqtt.int` row: the doc, not the config, was wrong.
The follow-up is now honestly stated as *decide the backend*, not *make it start*.

## 2026-11-21 — services3 becomes the network's third Strata engine (Pascal, CUDA 12)

The box on the bench had a GTX 1080 Ti doing 63 tok/s of a 9B model under llama.cpp and
40 GB of RAM doing nothing. It now runs **Qwen3.8-Flash-Next Coder IQ1_M** — the same pack
services2 serves — across the card, the RAM and the 476 GB NVMe that arrived holding a
previous owner's ZFS pool. `strata3.int.leighhack.org`, in place of `llama.int`.

What made it more than "copy services2's module", in the order it bit:

- **It is a different CUDA, and that is not a preference.** CUDA 13 dropped Pascal: `nvcc`
  fails CMake's compiler test with `compute_70`. GP102 is compute capability 6.1, so the
  build is **CUDA 12.8** (12.9's math headers clash with glibc >= 2.43 and this box runs
  2.44) with `-DSTRATA_EXPERIMENTAL_SM60=ON`, upstream's opt-in path for cards below
  sm_75, one arch (`61`). `machines/services3/strata-package.nix` is the third
  `strata-package.nix` in the tree for exactly this reason, and `.#strata-cuda12` is its
  flake output — building it is also the only way to know the toolkit choice is right,
  because the failure is in CMake's first test compile, not in the engine.
- **The card is not a small RTX 3060, it is a fast fp32 card with no half precision.**
  Consumer Pascal runs FP16 at 1/64 of FP32, so cuBLAS's FP16-operand GEMMs — the dense
  projection path — are the slowest thing on it. `STRATA_DENSE_F32=1` sends those through
  `cublasSgemm` on FP32 copies instead (upstream measured that on a Tesla P40, the other
  sm_61 card: 430-474 tok/s of prompt against 360-432). The fused int8 prompt kernels
  services2 deployed are **not** an option here: they need sm_80.
- **`--resident-experts`, not `--mmap-experts`.** The Coder arena is ~23.4 GiB and the
  card holds ~9 of them; the rest are copied into RAM once. 40 GB of RAM is what makes
  that the right shape, and it is why this box needed no swap (a swap file on the same
  NVMe that serves the 27 GiB PLE table would fight the one tier it is short of).
- **The name moved with the engine.** `llama.int.leighhack.org` was a row in
  `common/front-door.nix` with no injected key (that row's own note argued, correctly,
  that pointing an unrelated engine at `strata_api_key` widens a secret's audience).
  Strata *is* that engine, so the row became `strata3.int.leighhack.org` with
  `strataBearer = true`, the `llama` entry in `common/int-dns.nix` became `strata3`, and
  the gatus `/health` row and pi's `llama-services3` provider moved with them — five
  files, one fact, and the two evaluation-time guards are what say whether they agree.

What was **not** carried over: `llama-server` (parked, with its measurements, in
`machines/services3/llama.nix` — one GPU serves one engine), the four things it had
loaded into `/srv/models` (still there; nothing reads them), and any claim that this box
is quick. Its RAM is the engine's and its CPU pool is four Skylake cores, so it is the
network's slowest endpoint by construction and `docs/services.md` says so rather than
quoting the P40's numbers.

**It works, and the numbers are the point:** 18.2 tok/s decode and 464–539 tok/s
prefill on the live unit at **128K context** (Coder IQ1_M), with a needle at 60 % depth
of a 77,612-token prompt answered correctly in 152.8 s of prefill. At 32K the same
engine did 17.6–21.0 tok/s — the 128K KV moves ~1.35 GiB of expert cache to KV, which
costs about 13 % of decode and nothing measurable of prefill. 418 MiB of VRAM free after
the 77K request is the card's edge, and the engine says so; the two dials are in the
module. The 3060 does ~32 tok/s on the same pack, so this is the card's ceiling
being reached, not the box being misconfigured. One flag was learned by refusal: a
native (IQ) pack will not start without `--spec T (T >= 2)` — the suffix drafter's
verify window, which needs no MTP weights — and `--prefill auto` resolves after that
check, so the error named three things and wanted one.

**The box also crashed once, and it is not resolved.** 17:50, ~30 min into the
download: three Oopses at the same address, `kmem_cache_alloc_noprof` inside
`alloc_buffer_head`, a faulting pointer one bit from canonical, filesystem wedged,
journald watchdog, down. It did not reproduce in the 90 minutes of downloading, pack
prep and model load that followed. No ECC on this board, no NVMe error, no MCE — "bad
RAM" and "a kernel bug that overwrote its own freelist" are both still open, and the
discriminators (slub_debug=F, then the pinned nixpkgs' 6.12 LTS) are written down in
`machines/services3/README.md` rather than guessed at here.

The bring-up, with what the first boot actually measured, is
`machines/services3/README.md`; the flags and the VRAM budget are
`machines/services3/strata.nix`'s header.

### 2026-11-22 — merging that branch back, and the two things the branch could not have known

`services3`'s commit arrived on a box that had kept working, so `main` had to take it without
having been able to test it against anything. Two findings, both of the "the branch was true
when it was written" kind:

* **`main` had moved the one input all three Strata engines share.** The box was built on
  `13eedf552`; `main` is on `3142b66b9`, past upstream's 0.2.16 layout move and with the input
  declared `flake = false`. So the third `strata-package.nix` arrived configuring a root CMake
  project that no longer exists, copying `serve/` from a path that is now `terminal/serve/`,
  and carrying its own `fetchFromGitHub` of llama.cpp next to a tree that vendors it — and
  `strata.outPath` on an input that is now a bare source path. Reconciled with services2's
  working package (`cmakeDir = "../engine"`, the `terminal/` copy list, the vendored gguf-py,
  the second pin deleted). The Pascal half was checked against the pinned tree rather than
  assumed: `STRATA_EXPERIMENTAL_SM60` and the sub-sm_75 refusal it lifts are still there in
  `engine/cmake/backends/cuda.cmake`, and `docs/OLDER_GPUS.md` still gives the CUDA-12 recipe.
  **What is not proven is the build itself**: nothing has compiled the sm_61 arm at the new
  pin, and the box is live on engine 0.1.59.1 (read out of `strata.log`, and its
  `ExecStart` names `…-strata-unstable-sm61`, which lives in **aibox**'s store — services2,
  warm for CUDA 13, does not have it). `docs/follow-ups.md` owns the order.
* **the commit's own last claim is false, and measuring it took one `curl`.** It said
  "`llama.int` is dead either way; that name is retired, not broken" — but Strata took
  llama.cpp's port 8080, and neither the door table nor dnsmasq had moved yet, so from `gw`:
  `https://llama.int.leighhack.org/health` answers **200** with
  `{"service":"strata","model":"qwen3.8-flash-next-coder-iq1m","api_key":true}` and `/v1/*`
  answers **401**, because that row deliberately injects no key. A retired name that resolves
  is worse than one that does not: the gatus `Inference` row for "Llama (services3, Vulkan)"
  is green, and it is green about a different engine. `strata3.int` does not resolve yet
  (the merge is not deployed), so the network is in the interval where both names point at one
  engine and only one of them says so. That interval is the item to close, and it is written
  up as one — `docs/follow-ups.md`, "`strata3.int` is declared and not deployed".

## 2026-11-22 — one commit on every box, and the fleet on the current Strata pin

The follow-up from the morning: land `services3`'s engine work, then everything the merge
touched, on every box. What that turned out to involve, in the order it happened.

**Two boxes held work nobody had pushed.** Phase 0's `git log -1` per box showed `aibox` on a
commit `main` had never seen; fetching each box's `main` found **four** `paper printers`
commits there and services3's one engine commit (already merged). A reset-to-one-rev, which
is what the runbook's Phase 1 step 2 tells you to do, would have **deleted** aibox's four.
That probe is now in Phase 0 as its own bullet, with the loop, because nothing else in the
runbook asks the question. Both stacks rebased onto `main` — aibox's with zero conflicts,
services3's with five, all of them append-mostly rows in `AGENTS.md`, the month's log,
`docs/services.md`, the new `common/llm-endpoints.nix` and the box's own README.

**The push was rejected, and correctly.** `origin/main` had moved to the same four printers
commits aibox was holding, so my rebased copies were duplicates by content and divergent by
SHA. Collapsing them (`git rebase --onto origin/main`, then proving the tip trees identical
with `git diff tmp/collapse main` empty) is what `git cherry` is for: it said every aibox
commit was already upstream (`-`) and services3's **was not** (`+`) — because I had edited
inside it during the merge. Patch-id equality is not the same question as tree equality, and
the two boxes needed different answers (`just deploy` could fast-forward aibox; services3 got
a safety ref and a reset).

**The gate refused to run where the runbook says to run it.** `just check-build` on aibox died
on `door-entry-management-system`'s `__noChroot` — which is not a new finding, it is
`docs/follow-ups.md`'s own item, quoted in advance ("that failure is this item, not your
change"). services1 is the box that may build it, so the gate ran there, per machine, so each
machine got its own exit code: services1 0, services2 0, services3 0, and it spent real time
compiling CUDA 13 from source on aibox for services2's engine because the 2026-11-21 bump had
since GC'd it — the lesson in `machines/services2/STRATA.md` ("build the CUDA half where the
toolchain is warm") is about *timing*, not just toolchain choice.

**A detached unit's `sudo` is a separate program from an interactive shell's.** Three launches
died with `sudo: /run/current-system/sw/bin/sudo must be owned by uid 0 and have the setuid
bit set`, and `NoNewPrivileges=no` proved it was not the usual cause: NixOS's setuid sudo is
the **wrapper** at `/run/wrappers/bin/sudo`, and my `--setenv=PATH=/run/current-system/sw/bin:…`
resolved the bare, un-setuid binary in `sw/bin`. It bit exactly once per shape — a `just`
recipe that calls `sudo`, run as a unit — and it is worth noting what it did *not* do: the
`just deploy gw` attempt died **before** activation, so nothing was switched, nothing was
confirmed, and `auto-rollback` was never armed. Documented in `docs/nix-dev-workflow.md`, in
the same bullet list that already warns about shebangs and `HOME=/root`.

**Landed, in this order, each one read back:** `gw` first, because it owns the interval — the
rendered `nginx.conf` gained the `strata3.int` block and lost every `llama.int` byte,
dnsmasq answers the name on all three door addresses, `getent hosts llama.int…` returns
nothing, and from the router through the door `/v1/models` answers **200 with no client key**,
which is the only test that distinguishes an injected `strataBearer` from a configured one.
Then `services1` (gatus's API on `:8999` now lists `Strata3 (services3, CUDA sm_61)` and no
Llama row), `services2`, `services3` after the sm_61 engine finally built at the new pin, and
`aibox` **last on purpose**: it is the builder, and switching it mid-build is how you kill
someone else's compile. Five boxes, one commit `0bb5495`, `current == system-good` on all
five, `systemctl --failed` empty on all five.

Engines, through the door, after the run: `strata` Coder IQ1_M loaded, `strata2` IQ2_XS
loaded, `strata3` Coder IQ1_M loaded — the last two having gone 0.1.59.1 → **0.1.63**, so the
one `strata` input finally means one engine version on all three cards. `just pi-agent-status`
discovers `strata-services3 … ctx=131072` from the live endpoint, which is the rename working
end to end — and it also reported `not managed here: llama-services3`, because renaming a
provider id strands the old one in every box's `models.json` by design; that is
`docs/follow-ups.md`'s problem now, not this run's.

Left open, deliberately, by this run: **`gw` is running kernel `6.18.56` against a generation
built for `6.18.63`** (`just pending-reboot` says so), which is a reboot of the thing that
answers DNS for the network and is therefore a decision with a time of day, not a step; the
ten Pi Room clients have the new image exported at them and will take it **on their own next
boot**; and services3's 18.2-tok/s band in its README is 0.1.59.1's measurement, now a prior
rather than a number.

## 2026-11-22, later the same day — the fleet on a second commit, a reverted flag, and the gate that had to change shape

Same day as `fe19e16` (the GitHub hop, written up in `docs/nix-dev-workflow.md`), so this
entry is short and its job is the three things that cost time. The commit landed here is
**`8cd7594`**: it reverts the `--kv-resident 32768` the morning's read of services3's
strata log wrote into `machines/services3/strata.nix`, and rewrites the sentences that
promised it — the box already writes `1690 of the prompt path's 1690 lendable slots
keep their experts in RAM too`, its tier line ends `(no file reads)`, and the evidence
for the flag was services2's numbers on the one box whose own log says the thing is
already paid. `git log -- machines/services3/strata.nix` now reads add-then-delete on one
day with **no deploy of that box between the two**, so the engine's args — the config
file's `args` array, which is what `--config <store json>` actually carries — never moved
and services3's switch of that day did not restart its engine.

### What the gate had to become, and what it cost

`docs/network-upgrade-runbook.md`'s Phase 3 now owns the mechanics (a root unit cannot
gate this flake — `just` is not in a unit's PATH, and uid 0 will not fetch a `git+file:`
input the operator owns; the per-machine shape is the shape near full; the outer
`_disk-headroom "60"` is not per-machine). The numbers, because a runbook that says "is
near full" without them invites the next reader to try:

* **`services1` went `/` 76 G → 18 G inside one `check-build all`**, then its own guard
  refused the next machine. The reclaim that got it back was the documented decision —
  `just check-build-clean` to drop the interrupted gate's roots, `--delete-generations`
  on 30 system generations, `nix-collect-garbage -d` — **85.5 GiB freed**, and `/` back to
  75 G. That GC was only safe because the gate's outputs were unrooted and *no* gate for
  the new commit had run yet; the docs' warning about GC between gate and deploy is what
  made the order matter rather than the size.
* **aibox ran out of RAM, not disk**: 59 GB total, `MemAvailable: 2.1 GB`,
  `SwapFree: 173 MB`, with its `strata-host` at **31.6 GB RSS** and the netboot
  `squashfs.drv`'s `mksquashfs` at 9.4 GB. Stopping `strata` for the squashfs half and
  starting it afterwards is the documented "first thing to lose", and this run paid its
  cost: `strata.int.leighhack.org` was dark for the minutes in between, and read
  `/health` 200 only after the restart — the honest version of "the builder is the
  inference box" is that the pair that has to fit is 41 GB.

### What landed, and what was seen on the boxes rather than asserted

Five boxes on `8cd7594`, `dirty=0`, `main...origin/main` on all five (`services3` pushed
GitHub itself again — the scratch-branch proof of the *write* grant is in
`machines/services3/README.md` and did not need repeating for this commit; `aibox`'s and
`gw`'s stale `origin/main` refs were corrected to GitHub's own answer, read from a box
that has a key, since those two refuse the fetch). `current == system-good` on all five
after a chained `nixos-confirm`. `just pending-reboot` clean on all five, and both GPU
boxes' gates agree with their engine (`services2` module 595.112.07, `services3` 580.196.07)
— no reboot owed there. **`gw` owed one and took it**: kernel `6.18.56` running against a
generation built for `6.18.63`, so `switch && nixos-confirm` then `reboot`, and after the
reboot `uname -r` is 6.18.63, `front-door-cert-check.service` reads
`issuer=C=US, O=Let's Encrypt` (not the minica fallback), and the leases page is a live
table — `total 58, expired 0, stale: null, source_age 154` — not the frozen-zeroes shape
`machines/gw/lease-reader.nix` exists to catch.

Through the door after the run, read with `curl`: `id.int` 200 (302 at `/`, authentik
redirecting), `api.leighhack.org/space.json` 200, `strata` / `strata2` / `strata3`
`/health` 200, `voice` / `filestore` / `gatus` / `frigate` / `ha` / the three
`*-status` dashboards 200, `switch.int` 302 (OIDC, so the gate is in front of it), and
`network-info.int/api/connections` 200. `mqtt.int` answers nothing over HTTP — it is the
`answeredBy` socket name (`via = "services1"` in `common/int-dns.nix`), and its proof is
the broker's unit (`podman-mqtt.service` active on services1), not a `curl`; the 000
there is the expected shape and is why the doc says "ask what dials a name".

`just check-eval` on the router with the new source: printer tables ok, network tables ok,
doc pointers ok, voice platform boundary ok, source sizes ok, alejandra ok.

### The finding that is not about this change

**The UPS on the router went dark on that reboot and has not come back** —
`upsdrv.service` fails `No matching HID UPS found` at boot and on a retry an hour later,
`upsc apc` says `Driver not connected`, and `sudo lsusb` on `gw` lists eight devices,
none of them a UPS, while `/etc/nut/ups.conf` still names the bus port and serial that
used to be there. That is the whole power-cut chapter's foundation, so it is written up
in `docs/ups-and-fleet-shutdown.md` (§7a) and open in `docs/follow-ups.md`, and it is
aggravating rather than caused: `machines/gw/ups.nix` was not touched here. Two receipts
came with it: the notice unit also failed that boot with three recipients unreachable
(the router's own network was flapping), and `sudo systemctl reset-failed` — run to clear
the transient gate units — erased both from `list-units --failed`, which is why an empty
failed-list on `gw` is not proof the UPS is alive.

### Left open by this run

* **The docs commit that follows** (this file, the runbook's Phase 3, the UPS chapter, the
  follow-ups' two items) adds no `.nix` file, so no machine's content moves with it — that
  is the reason the five boxes were *not* re-switched for it, and `services1` was left
  running `8cd7594`'s toplevel rather than the docs commit's, which is the half a later
  reader must not read as drift.
* **The four evaluation-warning classes at this lock** (`slack-agent-digest`'s ordering,
  Grafana's plaintext `secret_key`, `ups-watchdog-0.1.0` missing `meta.mainProgram`, and
  the `stdenv.is*` deprecations) are a re-read of rule 9's baseline in
  `docs/follow-ups.md`; the `ups-watchdog` half is ours to close and is the half the
  router's two UPS units are currently trusting `getExe` for.
* `gw` and `services2` still have no GitHub credential of their own — `just repo-status`
  says `NO-CREDENTIAL` for exactly those two, and this run moved commits to them with a
  one-commit bundle over the LAN rather than by copying a key onto a bench box.

## 2026-11-22, later again — the voice turn, streamed: the parts were measured honestly and the sum was a choice

Asked to make `voice.int.leighhack.org` fast. Every number in
`docs/voice-assistant-2026-11-16.md` was already honest — 2.7 s whisper, 7.7 s model,
2.5 s piper — and the ~13 s end to end was those numbers **added**, because the code ran
them in series: transcribe the window, then ask, then synthesise, then play. Nothing in
the tree was slow; the sequence was.

What shipped, in the order that made it testable: SSE both directions
(`common-rs/web/src/stream.rs`, `common-rs/http/src/stream.rs`), a streamed engine call and
a prefill in `slack-agent` (`/v1/ask/stream`, `/v1/ask/prefill`), and in
`crates/voice-assistant` a rolling ASR (`asr.rs`), the speakable-unit splitter
(`sentence.rs`), the pipeline (`turn.rs`, two threads and two channels), the wire contract
(`events.rs`), its HTTP surface (`turn_routes.rs`) and the satellite's client of the
gateway (`gateway.rs`). The full picture and the traps are in
`crates/voice-assistant/README.md`; the open items are in `docs/follow-ups.md`.

### What the measurements said, including one of them being about my own test

* **A timing test that cannot fail is a timing test that lies.** The first version of
  `the_first_audio_arrives_while_the_model_is_still_answering` asserted that audio preceded
  the `answer` event — and passed, for a pipeline that buffered everything, because
  `Out::Answer` is *emitted only after the voice queue has drained*. The assertion has to be
  against the **last token**. It was then verified to fail: piper slowed from 300 ms to
  900 ms a sentence put first audio at 910 ms against a last token at 800 ms.
* **The fixture was lying twice.** Its `sleep` was written with `awk`, which the sandbox has
  no copy of, so every simulated latency had been silently a no-op; and it answered an SSE
  body with `Content-Length: 0`, which a reader correctly treats as "no body" — so the tests
  reported `slack-agent closed the stream without an answer` and the fake looked broken
  rather than the framing. Both fixed (Rust-formatted `sleep 0.300`, chunked framing like the
  real gateway), and only then did the assertion start meaning something.
* **The round-trip test earned its keep immediately.** `done`'s `prompt_tokens` was being
  read back from a key nothing ever wrote, so the warm-up's cache-hit figure would have
  arrived as `0` forever, in a status file, on a box nobody was watching. Rule 31's shape,
  one level down: a number that cannot be wrong is a number nobody trusts.
* **`cargo test --workspace --offline` does not resolve on aibox** (`hashbrown` →
  `allocator-api2` is not in the local cargo store, so the download is refused). Verified
  against clean HEAD in a throwaway worktree — pre-existing, not this change. Filed in
  `docs/follow-ups.md`. Per-crate tests (`cargo test -p <name>`) are the workaround and are
  what ran here: `common-web`, `common-http`, `slack-agent`, `voice-assistant`, 104 tests
  in the last of those.
* **A test fixture that writes an executable and then execs it is a race.**
  `Text file busy (os error 26)` appeared once, in a run with the new pipeline tests adding
  load; `fs::write` + `exec` is the window. `testkit::write_exec` writes beside and renames,
  which closes it structurally rather than by retrying.
* **Two justfile lessons, one of them mine.** A recipe body line at column 0 ends the recipe
  and gets parsed as *just* syntax (the error is a token error in the middle of an embedded
  python), so embedded scripts carry the recipe's indent and just strips it. And a doubled
  brace in a recipe *comment* is still an interpolation: the recipe stopped parsing in a
  comment. Both are in the new `voice-turn` recipe's comments now, where the next person
  will not have to rediscover them.
* **Rule 26 bit four files at once** (1000-line ceiling): `slack-agent/engine.rs`,
  `voice-assistant/{api,satellite,turn}.rs` all went over as the streaming code landed. They
  are now `engine.rs` + `stream.rs`, `api.rs` + `turn_routes.rs`, `satellite.rs` +
  `gateway.rs`, `turn.rs` + `events.rs` — split by *job*, each new file opening with why the
  job is separate. `common/check-platform-boundary.nix`'s `CORE` list grew to cover
  `turn.rs`, `turn_routes.rs`, `events.rs`, `asr.rs`, `sentence.rs` and `gateway.rs`, so the
  device boundary is asserted over the new core rather than assumed.

## 2026-11-23 — the door entry package's network request, answered where it was being asked

The item that has made a gate run on the wrong box for a year: `just check-build` on aibox
stops on `has '__noChroot' set, but that's not allowed when 'sandbox' is 'true'`, and it says
nothing about the change in front of you. It was left open in `docs/follow-ups.md` with three
options and none taken. Read end to end on 2026-11-23, then taken.

* **The refusal, reproduced where it is legal.** On `services1`, which carries
  `sandbox = relaxed`, forcing the flag for one run:
  `nix build --no-link --rebuild --option sandbox true ".#nixosConfigurations.services1.pkgs.door-entry-management-system"`
  — `derivation '…-door-entry-management-system-1.1.9.drv' has '__noChroot' set, …`.
  With `--option sandbox relaxed` the same command builds, and `--rebuild` then prints
  `may not be deterministic: output … differs`: the *other* half of the item, still open.
* **Three fetches, not one.** The `installPhase` reaches the network in `deno i` (the npm/jsr
  closure), in `deno compile` (which downloads its own runtime,
  `https://dl.deno.land/release/v2.9.8/denort-x86_64-unknown-linux-gnu.zip`, with
  `--cached-only` still in force), and inside the sass/esbuild half of `deno task build`
  (`baseline-browser-mapping` data). Run offline — `sudo unshare -n`, against a tree whose
  `node_modules` had been pre-installed and a cold deno cache — every phase that touches a
  jsr dep fails first with `JSR package version manifest for '@hectorm/otpauth@9.5.0' …
  Specifier not found in cache … --cached-only is specified`, so jsr deps need the **cache**,
  not just `node_modules`; and the flag the 2026-10-25 plan named, `deno install --frozen`,
  does not exist in the deployed deno (2.9.8). That is why the vendoring option does not fit
  today: a vendored closure would pin a deno-version-specific cache, i.e. a hand re-pin at
  every nixpkgs bump, inside the monthly runbook, for a package that cannot be built
  reproducibly in the first place. The package is 490 M of two self-contained binaries
  (405 M backend, 106 M frontend, read out of the live store path), which is also what every
  rebuild of this box pays and what restarts both door units.
* **A probe, so the question is askable.** `just noChroot` (the fourth probe in
  `just/build.just`) walks a machine's closure and names the derivations that set the flag.
  Read on 2026-11-23: one in `services1`'s 8,886 (the door entry one), **one in aibox's own
  18,547** — `llama-cpp-vulkan-0.0.0.drv`, a nixpkgs package that asks the same way, and
  which that strict daemon has only ever answered by *substitution*; none in `services2`'s
  8,027 or `gw`'s 5,540; `services3` is Wi-Fi-only and was unreachable that day. The 2026-10-25
  read quoted in the module comments (one in 7,547, none in 7,840) is still true of `services1`
  and is now false of the builder.
* **The aibox read is the finding that changed the shape.** `sandbox = true` on the network's
  builder was already only true because the cache covered the one derivation in its own closure
  that cannot be built under it; and aibox is asked for *services1's* closure, whose asking
  derivation is the door entry one. So the exemption went where it is being asked twice over,
  rather than staying a fact about one box: `machines/aibox/configuration.nix` now carries
  `nix.settings.sandbox = "relaxed"` with the measurements, the counts and the cost.
* **What that costs, said in the same place as the setting:** a non-hermetic package now
  compiles with network on the box that compiles everything else, and its build is not
  reproducible, so nothing about it may be argued from a drvPath. The alternative — leaving the builder strict — costs every gate that asks
  the builder for `services1`'s closure, which is what the 2026-11-22 run did with a whole
  gate's worth of time.

**Landed, and read back rather than inferred.** `just deploy aibox` — the only
configuration that moved — took `aibox` from `894af0b` to `83b5ba3`, built 1,233
derivations and copied 2,095 paths (the long pole is the Pi Room image's desktop closure,
which aibox's nightly GC collects and this switch put back: the follow-up that says aibox
switches rebuild browsers), restarted `nix-daemon.service` and the netboot squashfs
mount, and finished with `Confirming generation /run/current-system as good` in the same
shell invocation as the switch (rule: the GOLDEN RULE — chained, never piped). After it:
`readlink -f /run/current-system /nix/var/nix/profiles/system-good` equal, `systemctl
--failed` empty, running kernel `7.3.4` against the generation's `7.3.4` so nothing is
pending on the builder, and `/etc/nix/nix.conf` line 13 `sandbox = relaxed` with
`sandbox-fallback = false` still on the line under it.

**The proof, run where it belongs.** On aibox, after the switch, with nothing forced:

    nix build --no-link --print-out-paths ".#nixosConfigurations.services1.pkgs.door-entry-management-system"

`this derivation will be built: /nix/store/yhf7283q27…-door-entry-management-system-1.1.9.drv`
— the *same* drv path services1 has — building it takes 2–3 minutes and answers
`/nix/store/zrmk5wv61mgkcmr1mp5iqrb4sii0zvnx-door-entry-management-system-1.1.9`: the same
output path the doors units on services1 run today. So the builder answers the request it was
being handed, and 490 M of app binaries becomes a copy over the hop rather than a compile on
every box that has to have it. What the receipt deliberately does **not** claim is that the
app did not move: with a build this network cannot reproduce, one store path on two boxes is
not the same bytes — which is the half that stays open, in `docs/follow-ups.md`, upstream's
half, in the app's own flake, where `just noChroot` is what says when it lands.

## 2026-11-23, later — strata died three times in three days, and the box that was the fleet's builder is not any more

The entry above ends with aibox answering a request as the network's builder. This one is
about why that sentence had to go.

### What the endpoint actually did, and what it was not

`strata.service` never failed; the engine child did, three times, in two classes. The full
receipt is `machines/aibox/STRATA.md`, "2026-11-23: the watchdog ended the engine" — what
belongs to this log is the shape of the mistake, which was not an engine bug:

* **2026-11-21, ×2** — the kernel OOM killer ended `strata`/`strata-host` (33-34 GiB anon
  each, dying inside `kfd_ioctl_alloc_memory_of_gpu`) while a Pi Room `mksquashfs` ran.
* **2026-11-23 13:01:31** — the engine's own #29 watchdog `SIGABRT`'d it mid-decode,
  with 844 MiB of RAM available, 2.2 GiB in swap and 9 599 ms of *"the graphics driver
  paused the GPU … while Linux moved memory the GPU uses"* in that request.

The first instinct on the second one, having just read the off-network R9700 box's
2026-11-20 write-up (`cjdell/nixos-config`, `docs/strata-prefill-stall-2026-11-20.md`),
was "same thing — that box reverted off this very engine build (0.1.63)". It is not. Same
watchdog, same build, and every field that discriminates disagrees: their stall is
mid-prefill at layer ~20 with the GPU spinning at 100 %/`mem_busy 0` and 760 MiB of VRAM
free and **31 GiB of RAM free**; ours is in the MTP draft handshake with the GPU
**already finished** (the #267 release path finished it in 1078 ms), 8 344 MiB of VRAM
free and **0.8 GiB of RAM free**. Two of their three recommended next steps (MTP rather
than a hand-chosen DFlash2; expert cache capped so the card has headroom) were already
this box's configuration. Their rate was ~50 % of big prompt reads; ours is 1 abort in
127 reads over 100 K tokens. **A shared symptom is not a shared cause, and the field their
control run cleared — host RAM — is the only one this box fails.**

### The premise that had been stale for 26 days

`common/build-farm.nix` justified aibox-as-builder with "no engine holding ~33 GiB of that
RAM", because strata had been parked to make the builder on 2026-10-17. strata came back on
2026-10-28 and the sentence was never revisited, so for 26 days the module that decided
where the fleet compiles described a box that no longer existed — and `/proc/vmstat`
described the consequence: ~206 GiB of pages scanned in **direct** reclaim, 217 GiB swapped
out against 8.8 GiB of swap, on a card where every GPU page is a page of the same DDR5 as
the arena. Nobody had bounded either side: `strata.service` ran `MemoryMin=0`,
`OOMScoreAdjust=0`, and aibox's `nix.settings.max-jobs` was declared **nowhere**, so it ran
nix's `auto` = `nproc` = 12 jobs.

### What landed

Nothing delegates: aibox's `serveBuilds` and every client's `builderHost` are gone, the
module split into `common/nix-gc.nix` (GC, and the header that owns the withdrawal) and
`common/ssh-hop.nix` (the host-key and identity halves of the LAN hop, which outlive the
nix hop), and `just build-remote` went with them. In their place, a ceiling where a box
shares itself with something that must keep answering: aibox at 4 jobs and a 12/18 GiB
`nix-daemon` cgroup, gw at 2 jobs and 3/4.5 GiB of its 7 GiB (replacing its
`max-jobs = 0`), and on strata `MemoryMin = 40G` + `OOMScoreAdjust = -700` +
`STRATA_WATCHDOG_S = 180` + `STRATA_VERIFY_TRACE = 1`. The model, `--expert-cache 4096` and
the pin are untouched: the free RAM was wanted **by** the engine, not freed from it.

Two things worth keeping from the deploy rather than from the diff:

1. **The order is load-bearing.** `serveBuilds` was only ever the `trusted-users` grant on
   aibox, so switching aibox first would have left services1, gw and services3 delegating
   input-addressed derivations to a daemon that now refuses them — the 2026-10-11 failure,
   manufactured on purpose. Delegating boxes first, aibox last.
2. **The user's other correction was right too, and the docs had not caught up with it.**
   `docs/network-upgrade-runbook.md` opened by saying every public request goes through
   services1's nginx and SSO. Since the 2026-10-24 front-door move that is `gw`; services1
   is an origin with no certificate and no gate. Fixed there, and the builder-era prose
   followed through AGENTS.md (rule 22 is now "don't build the *fleet* on the router, and
   never let a build there be unbounded"), README.md, `docs/services.md`,
   `docs/nix-dev-workflow.md` (both of its builder sections rewritten), `docs/router-ha.md`
   and three machine READMEs.

**Still open, from this one:** whether `just check`'s flake step should now run on gw,
which can build for itself (an item in `docs/follow-ups.md`); whether the router's own
crate compile belongs on 7 GiB at all; and the shared-store problem, which got more
expensive today — five stores, no cache, and no box that amortises anything.

## 2026-11-26 — the Thread border router is planned, guarded, and deliberately not deployed

The ask was the shape every other network's guide answers in one line: put a Thread
border router next to the Zigbee coordinator so Home Assistant's Matter devices have a
mesh to send IPv6 into, and use the spare USB dongle someone already had. Two things
decided to write down instead of doing.

**The spare dongle is not the radio, and that is measured, not folklore.** It is a
Sonoff ZBDongle-P, a Texas Instruments CC2652P — the near-miss that makes the whole
thing look fine is that a Sonoff **Dongle Plus** is CC2674**P10**, one product line
over. The firmware for it exists and this network downloaded it (pinned by digest in
`radios/firmware-pins.json`, zip and the `.hex` inside it), and upstream's own issue
tracker has a report titled "Sonoff Dongle-P firmware not working when joining device"
with `otbr-agent` dead with `RadioSpinelNoResponse` — correct image, correct dongle.
The reason is arithmetic, and it is why the sentence survives: the CC2652P has **80 KB
of RAM and 352 KB of flash**, the EFR32MG24-class dongles that Thread is certified on
have **256 KB and 1536 KB**, and Thread's radio tables are what does not fit. The same
signature appears on Thread-certified TI silicon in the TI e2e forum after about six
sensors and a few minutes, so the TI line is a size cliff rather than a broken radio.

**The plan is in the flake anyway, and it is a table plus a guard rather than a
service plus a flag.** `common/radio-dongles.nix` (DATA) says which dongle plays
Zigbee coordinator, which plays Thread RCP, and which is a spare; `common/radio-tables.nix`
(HELPER) holds the rules over it, and `common/check-radio-tables.nix` (CHECK) runs them
from `just check-eval` — and the same list is asserted inside
`machines/services1/services/thread-router.nix` and `machines/services1/services/matter-server.nix`,
so a deploy of the box that runs the radios cannot pass them with `just check` skipped.
That pair is the reason the guard exists, and it is a fault this repo has seen one file
over: `home-assistant.nix`'s "two Zigbee stacks on one coordinator" landmine is the same
race this plan makes *possible* — `/dev/ttyUSB<N>` is handed out in plug order and
re-handed on every reboot, so a Thread radio named by number becomes the Zigbee
coordinator overnight, zigbee2mqtt starts, its coordinator answers, and every Zigbee
entity in Home Assistant keeps arriving over MQTT from a mesh nobody maintains any more.
Green units, dark mesh. The guard refuses it: exactly one coordinator, at most one
Thread radio, no two rows claiming one node, every plugged-in row named by
`/dev/serial/by-id/...`, and Thread's channel at least 8 from every Zigbee channel —
the table says Zigbee 11 (measured from `/srv/zigbee2mqtt/configuration.yaml`) and
Thread 26, because Zigbee and Thread are both IEEE 802.15.4 on 2.4 GHz and channels
11-26 overlap with the Wi-Fi this network is full of; "they must match" is about
MultiPAN, one chip serving both, which Home Assistant marks deprecated.

`infra.thread.enable` and `infra.matter.enable` are **false**, and they stay false:
one module assertion refuses a border router aimed at a node the table has not named,
the other refuses a Matter fabric with no Thread radio on the box, and the doc's
receipts are the reason. The gate was verified to fail: giving the Thread row the
Zigbee channel 11 makes the check throw with the two channels and the row names in the
message, then the table was restored and the check printed `ok`. What was *not* done
here, deliberately: no sysctl, no firewall change, no switch NVRAM, no dongle flashed,
no box switched. The IPv6 this box would need is measured (all three of
`vlan225.forwarding`, `accept_ra`, `accept_ra_rt_info_max_plen` are 0) and the two
upstream docs **disagree** about the first of them, so the honest answer is a number
and a question, not a change.

Two measurement corrections made against the registry the same afternoon, because both
were headed for a sentence nobody would be able to check: Home Assistant's own OpenThread
app image has no `:latest` — its tags are `stable`, `3.4.0`, `dev`, seven commit SHAs and
seven `sha256-<hex>` build-image tags — so it is *pinnable*, and the reason the flake
carries the third-party `smnws/ha-otbr-docker` instead is that that one is built to run
**without Home Assistant OS's Supervisor**, which is what this box is; and it pins the
same two upstream commits the app pins (`OTBR_VERSION=cb4bdae2…`, beta
`76fb21d6…`) on `ghcr.io/home-assistant/base-debian:trixie-2026.11.0`, which is what makes
that image a fork rather than a re-implementation. The Matter controller's pin is
`ghcr.io/matter-js/matterjs-server:0.7.1` — the newest numeric tag that morning — and
that server is a **drop-in replacement** for the Python Matter Server (same WebSocket
API, reads the Python server's data files), which is what makes the flake's choice a
version of Home Assistant's Matter support rather than a second Matter stack.


### 2026-11-26, later — the radio table is guarded, and the guard was made to refuse twice

The table (`common/radio-dongles.nix`), the predicates over it
(`common/radio-tables.nix`), the guard (`common/check-radio-tables.nix`) and the
pins (`radios/firmware-pins.json`) landed together, and the guard is evaluated
from **five entry points** — `just check-eval` (so it runs on the router, which
cannot run the flake step), `flake.nix`'s `checks`, and a `config.assertions` of
`zigbee2mqtt.nix`, `thread-router.nix` and `matter-server.nix` — because a
service's own assertion is the form that stays charged when someone changes a
table (AGENTS.md rule 24's shape). Two refusals were fired on purpose before
either rule was believed, because a guard that has never refused is a guard
nobody has read:

- **Thread on a Zigbee's channel.** The rule was first written as the upstream
  *pick* (`thread-rcp.channel >= 25`) and the row was set to 11 to watch it
  refuse. Fixing it was a decision, not a patch: 25/26 is matter.js's default,
  and the guides that start Zigbee at 25 put Thread at **15**, so the rule is the
  **distance** — 802.15.4's band and ≥ 8 channels from every channel a Zigbee
  uses. 26 stays the table's value, with the reason next to it, and the refusal
  now says "26 is not a law, the distance is".
- **A Zigbee repeater modelled as a second coordinator.** The `zigbee-router`
  role and a row with `channel = 12` *and* a `mountAt` were planted, and the
  guard refused both halves: a repeater joins the mesh (so it answers on one of
  its channels) and nothing is behind it (so it has no node). The row was then
  deleted — nothing is decided for the spare here.

`zigbee2mqtt.nix` stopped hardcoding the dongle: `--device=/dev/ttyUSB0` is now
generated from the table's `device`/`mountAt`, and the receipt that they agree is
the runtime's — `/srv/zigbee2mqtt/configuration.yaml` answers
`serial.port: /dev/ttyUSB0` and `advanced: channel: 11`, the table answers the
same two, and `just radio-status` prints all three and fails when they disagree.

The firmware was fetched and checked, not typed: all four pinned artifacts
matched their digests, and what the two TI hex files **occupy** is the cliff, in
a form the guides never state. The CC2652P-class launchpad RCP zip is 92 423
bytes holding 228 114 bytes of Intel-HEX — 5 074 records, **81 068 data bytes**
(79 KiB of content), linked up to linear **`0x58000` = 360 448, the CC2652P
class's whole 352 KiB of flash, exactly**; the CC2652R7-class zip is 91 600 bytes
holding 226 457 bytes of hex — 5 037 records, **80 480 data bytes**, the *same*
content size, linked up to **`0xb0000` = 720 896, twice that flash**. So the
R7-class artifact pinned here cannot go on a CC2652P-class dongle at all, the
launchpad artifact fills one completely, and the cliff is measured on this
network's own files rather than inherited from a guide. What the guides' "no"
verdicts track, upstream, is **RAM**: Koenkk's own `docs/adapters.md` gives the
CC2652P class 80 KB RAM against the EFR32MG24 and CC2652R7 classes' 256 KB (and
352 KB / 1536 KB of flash), and the symptom reports it as a *join* — Koenkk's
issue #4, the correct launchpad image on the correct ZBDongle-P, `otbr-agent`
dying `RadioSpinelNoResponse` / "no response from RCP during initialization" the
moment a device joins, a signature the TI e2e forum reproduces on
Thread-certified R7-class TI silicon after ~6 sensors, which is why it reads as
a size cliff and not as a broken radio. Koenkk's
the symptom reports as a *join*: Koenkk's issue #4 — the correct launchpad image
on the correct ZBDongle-P, `otbr-agent` dying `RadioSpinelNoResponse` / "no
response from RCP during initialization" the moment a device joins — a signature
the TI e2e forum reproduces on Thread-certified R7-class TI silicon after ~6
sensors, which is why it reads as a size cliff and not as a broken radio. Koenkk's
`docs/adapters.md` also does **not** list the ZBDongle-P as a *Zigbee Router*
adapter at all (Dongle-E, Dongle Plus MG24 and Connect ZBT-2 are listed for
Router), which is why the spare's repeater role has no pinned artifact and no row.

What the box answers, and was unread before this session: `/sys/class/bluetooth/`
is empty (so `BLE_PROXY` is a flag with nothing behind it), the three RA sysctls
are 0 on `vlan225` while `all.accept_ra` is 1, `8081` — matter.js's own REST
default — is the Space API's port that `hackspace-mcp` dials, and `gw`'s ACME
cert is still CA-issued after this box's `just switch` paid 13.6 s of ACME
renewal. Both features deploy **disabled**, both `dry-build`s were clean,
`/run/current-system` and `system-good` stayed equal, and `just check` on every
box in the fleet runs the guard now.

## 2026-11-27 — the Thread radio verdict was wrong, and the correction changed the flake's shape

**The finding.** On 2026-11-26 this repo refused the spare Sonoff ZBDongle-P (TI
CC2652P) as a Thread radio and made the Thread radio a purchase (EFR32MG24-class).
It was wrong, and the thing that retires it is a deployed recipe: `cjdell/nixos-config`
— the sibling fleet, `grafton-router` — runs a **Sonoff marked "C2652P"** as a
Thread border router's radio (`hosts/grafton-router/services/otbr.nix`, background
`docs/thread-border-router.md`, flasher `scripts/flash-thread-rcp.sh`), on the very
artifact this repo had pinned as `ot-ti-cc2652p-launchpad` and refused to flash, and
`otbr-agent --radio-version` answered `OPENTHREAD/1.4.0-Koenkk-2025.3.1; CC13XX_CC26XX`
against it. An agent's first act against an RCP radio is its Spinel init, so that line
is the radio answering its own identity question. **What the flake did because of it:**
`common/radio-dongles.nix`'s Sonoff row went from `spare` to `thread-rcp` (channel 26,
mountAt `/dev/otbr-rcp`) and the EFR32MG24-class row became the *upgrade* rather than
the requirement; `thread-router.nix`'s image went from a fork (`ghcr.io/smnws/ha-otbr-docker:latest`)
to upstream's `docker.io/openthread/border-router` **pinned by digest** (`ccab33a1…`,
measured still resolving with `skopeo inspect` on this box), because the fork renames
the container's environment and the module had been naming a fork's variables.

**What is still open, and is why `infra.thread.enable` stays false.** What that
receipt settles is "does this dongle speak RCP"; it does not settle a **mesh join**.
Upstream's tracker still reports the correct launchpad image on the correct ZBDongle-P
dying `RadioSpinelNoResponse` the moment a Thread device joins, on 80 KB RAM, and the
sibling fleet's own Thread mesh has **no members** (0 mfg-addressed coordinates, and
their Matter's dataset says `"transport": "wifi"`). So nobody anywhere has measured a
join on this class, and the number that gates the flag is `just thread-status`'s node
and link-quality line on a mesh with a member in it. The size cliff survived the
correction and changed shape: it is a **link address** (this repo measured the R7-class
artifact's Intel-HEX reaching linear `0xb0000` = 720 896 = twice a CC2652P's 352 KiB
flash, against the launchpad artifact's `0x58000` = that flash exactly, both carrying
~80 KiB of content), and the guides' "no" verdicts track **RAM**, not an image's size.

**The measured unit-level traps, all four now in this flake** (`docs/thread-border-router-2026-11-26.md`
§13 owns the receipts, and `common/radio-tables.nix` enforces the device-name rule so
`just check-eval` and the three service assertions see it too):

1. **podman resolves a symlink `--device` source.** Their `--device=/dev/otbr-rcp`
   landed the node inside the container at `/dev/ttyUSBn` and `otbr-agent` ENOENTd
   at `hdlc_interface.cpp:157` — a crash loop whose journal named a *URL*, which
   reads as a device problem. The explicit `source:target` form is why the table's
   Thread row mounts at `/dev/otbr-rcp` and why `thread-router.nix` binds
   `--device=<by-id>:/dev/otbr-rcp`. This repo needs no udev rule (the by-id name
   already carries the serial), but the `:target` half is not decoration.
2. **A radio missing at activation fails the switch, and on an `autoRollback` host
   that is a reboot five minutes later** (measured there: `stat /dev/otbr-rcp: no
   such file`, `podman-otbr` status 1, `auto-rollback.service` exiting 11). This
   flake keeps the question out of activation — `thread-router.nix` asserts that the
   table *names* a device before `infra.thread.enable` can be true, so "is the stick
   in a port" is a runtime question answered by `common/containers.nix`'s
   never-give-up policy, and `systemd.services.podman-otbr.wantedBy = [ ]` (if a
   deploy ever writes one) carries that reason where it is.
3. **Upstream's image does not form a Thread network on an empty dataset** — a fresh
   stick sits at state `disabled` forever, so nothing can be commissioned into it.
   `config.systemd.services.otbr-form` is this flake's formation (`dataset init new`,
   `commit active`, `ifconfig up`, `thread start`), guarded by a `networkkey` grep so
   it is idempotent, and always exits 0, because a non-zero oneshot on this box is a
   reboot risk.
4. **The environment vocabulary is upstream's** (`OT_RCP_DEVICE`/`OT_INFRA_IF`/
   `OT_THREAD_IF`/`OT_REST_LISTEN_ADDR`+`OT_REST_LISTEN_PORT`/`OT_LOG_LEVEL`, from
   `etc/docker/border-router/` in `ot-br-posix`) and a fork's `BACKBONE_IF`/`NAT64`/
   `TX_POWER`/`FLOW_CONTROL` names are **silently ignored** — a container that starts,
   configures nothing and sits at `disabled` is the symptom, i.e. the "channel dies
   while still answering" shape from `docs/nix-dev-workflow.md`, one layer further in.

**Two more measurements that came out of reading their file rather than this repo's
plans.** `--privileged` is theirs **for a reason** — the image's agent inserts its own
ingress filter and its `FORWARD` accepts with `ip6tables`, which has to land in the
host namespace — and this repo keeps `NET_ADMIN`/`NET_RAW` + `/dev/net/tun` instead,
deliberately: this box's `/dev` holds the live Zigbee coordinator (`/dev/ttyUSB0` on
the host *is* the space's whole Zigbee mesh, `home-assistant.nix`'s landmine), and a
privileged container is one `ls /dev` away from owning it. And the ingress filter has a
**firewall consequence**: their router carries an explicit LAN-interface ↔ `wpan0` pair
because a raw check does not see through the filter the image just built, so in this
network's vocabulary the open question is whether the `tunnel.nat` ↔ `*wpan` pair belongs
on `gw`, on `services1`, or on both — and rule 22 keeps the answer's *build* off the
router and its *decision* on the box that owns the network.

**What was corrected as a side effect, and how it was verified.** The false claim that
"the image's tag list carries no version" (true of the fork, false of upstream): measured
2026-11-27 on this box with `skopeo inspect` — `stable`/`v2026.11.0` = `sha256:5ae17855…`,
`v2026.10.0` = `sha256:70d2260e…`, `latest`/`main` = `sha256:058bafa2…`, and the sibling's
2026-11-24 pin `ccab33a1…` still resolves. `just thread-pins` now prints upstream's tag
list and the module's digest pin next to the fork's and Home Assistant's app image
(which still has no `latest`, only `stable` and `:3.4.0`). The fabricated byte counts in
this repo's own docs (`237 032`, `1 577 364`, `352 236`) were replaced the day before with
the measured ones (`92 423` zip / `228 114` hex / **81 068** data bytes to `0x58000`;
`91 600` / `226 457` / **80 480** to `0xb0000`; the two `.gbl`s `110 540` and `125 180`),
and `just thread-fw-verify` matched all four pins again.

**The gates, and what they said.** `nix eval --impure --raw -f common/check-radio-tables.nix`
prints `ok` with the Sonoff row now `thread-rcp`; `sudo just check-eval` passes (the
assertion evals and alejandra over 152 files); `sudo just check` and
`nix flake check --no-build` print **all checks passed** with
`checks.x86_64-linux.radio-tables` evaluated. `just thread-pins` printed the pins and
the live tag lists (every pinned URL answering `200`). The two new verbs behave as
designed without touching hardware: `just thread-probe` with no port prints usage and
exits 1; `just thread-flash` with a by-id name and no `GO=1` prints the refusal —
"a flash is permanent per dongle, and the live Zigbee coordinator row in
`common/radio-dongles.nix` must never be its target" — and exits 1, and a target that
is not a by-id name is refused by the same line for the plug-order reason. Nothing was
flashed, and nothing was switched: `/run/current-system` and
`/nix/var/nix/profiles/system-good` are still one and the same
`…-nixos-system-services1-26.11.20261112.2074cc6`, and `infra.thread.enable`
and `infra.matter.enable` are still both false, which is now a decision sitting behind
a dongle this network owns, in front of a join question nobody has measured.

**What has *not* been verified, and cannot be without a deploy.** The enabled branch of
`thread-router.nix` has never been rendered: `otbr-form`'s `ExecStart` script, the
`--device=<by-id>:/dev/otbr-rcp` line and the `OT_*` environment are evaluated lazily
behind `lib.mkIf cfg.enable` and `lib.optionalAttrs`, so a clean `just check` and a
clean `nix flake check --no-build` say the *syntax* parses and nothing else. AGENTS.md
rule 10 (“changed `ExecStart`/flags: read back the rendered unit”) is therefore an
open item here rather than a satisfied rule, and it stays one until `infra.thread.enable`
is true on a deploy — which is also the only way to learn whether this box's netfilter
refuses the container at `NET_ADMIN`/`NET_RAW` (that is the branch the sibling fleet took
with `--privileged`). It is recorded as open in `docs/follow-ups.md` so nobody reads a
green `just check` as proof the enabled branch starts.

## 2026-11-28 — one commit on five boxes, a router running config no commit had, and gatus as the only parser

The ask was the small one: put every server on the newest commit. The run took two hours and
two failed activations, and the interesting part was not the moving.

**The router was running a configuration no commit contained.** Phase 0's per-box loop said
`gw` was three behind with one staged file, and the file was `common/vlans.nix` minus VLAN
1337. It was not work in progress waiting to be deployed — the router had *already* been
switched from that dirty tree at 16:54 (`system-97-link`, and `ip -br link` has no
`vlan1337`, and `grep -c 1337 /etc/dnsmasq.d/network.conf` is `0`). So "one commit
everywhere" meant committing the router's live state and fast-forwarding onto it, and the
default Phase 1 move — reset every checkout to `origin/main` — would have put a DHCP pool for
`192.168.2.0/24` back onto the box that answers DNS and DHCP for the building, on the day that
pool started handing out addresses on VLAN 226's wire (`docs/follow-ups.md`, "VLAN 1337 is off
the router", has the `cam5`-holds-two-leases measurement). A checkout that is behind and a
checkout that disagrees with the machine it is on are different problems, and only the first
one shows up in `git status --short`.

**aibox's twelve dirty files were already upstream, and the check for that is one command.**
`git diff origin/main` **over the working tree** on a box that is eighteen behind answers the
only question that matters before a reset: the dirty tree added **0 lines**. Eight of the
twelve files were byte-identical to `origin/main` outright. It went to `git stash` with a
message carrying that measurement rather than to `reset --hard` — same outcome tonight, and a
recoverable one. `services2` could not fetch at all (`Permission denied (publickey)`: no
GitHub deploy key of its own, rule 33), so its commit came from services1 over the hop, and
the commit that started on `gw` went out the same way in reverse — `git fetch ssh://…gw…` on
services1, fast-forward, then the guarded push (`merge-base --is-ancestor` before `push
origin HEAD:main`).

**services1 failed activation twice on gatus, for two different reasons, and the second one
was my measurement.** Both are in the commit messages; the shape is worth keeping:

- the first was **Nix quoting**. `''"[BODY] =~ \"cards\""''` renders to the YAML scalar
  `'"[BODY] =~ \"cards\""'`, so the condition string gatus read *began with a quote character*
  and carried literal backslashes. `gatus` exits 2 on a condition it cannot parse,
  `switch-to-configuration` exits 4, and the switch fails **after** `/run/current-system` has
  flipped — the exact shape the GOLDEN RULE exists for. Nothing above it noticed: the module
  assertions passed, the new `llm-hub` endpoint check passed, `gatus.yaml` built.
- the second was me. I "probed" the grammar with `gatus --config /tmp/x.yaml` and reported
  that `=~` was accepted. **gatus 5.38.0 has no `--config` flag** — the unit sets
  `GATUS_CONFIG_PATH` — so the binary never read the scratch file and every candidate came
  back "no complaint", including the string already panicking in the journal. Redone against
  the box's own binary and its own generated config, one condition swapped per run: accepted
  comparators are `== != > < >= <=`, and `=~ !~ ~` are refused. So the row is
  `[BODY] == pat(*"cards"*)`, which is the shape the lease row has been using for weeks, and
  `common/monitoring-endpoints.nix` now asserts its own vocabulary over every condition its
  three helpers emit — verified both ways: `problems == []` across all 41 endpoints, and
  `[BODY] =~ cards`, `[STATUS] !~ 200`, the quoted-string fault and `[STATUS] == ` all
  refused. A probe that cannot reproduce a known failure is not measuring anything, and that
  is now written into the block that the next person reads.

**One deliberate deviation:** after the first failure I stopped `auto-rollback.timer` by hand
to keep working instead of being hard-rebooted mid-fix. That is the documented escape hatch
(`just switch-unconfirmed` names it), but it means services1 ran with no net for the length of
the fix and with **gatus down about 25 minutes** — the network had no monitor while I was
deciding whether it was healthy. The second failure re-armed it, and the successful switch
confirmed normally.

**A gate build refused a derivation the deploy built five minutes later, and the mechanism is
not established.** `sudo nixos-rebuild build --flake .#services1` (root, in a detached unit)
and `nix build .#nixosConfigurations.services1.config.system.build.toplevel` both died on
`door-entry-management-system`'s `__noChroot` — `not allowed when 'sandbox' is 'true'` — while
`/etc/nix/nix.conf` says `sandbox = relaxed`, the daemon was restarted mid-way, and
`sudo nixos-rebuild switch --flake .#services1` in an ssh heredoc then built and activated the
same goal cleanly (its output is valid in the store now). Recorded rather than explained; the
difference between the two invocations is not something I have proved, and "run the deploy,
not the gate, when the gate says this" is a workaround, not an answer. Re-verify with
`just noChroot services1`.

**`just check`'s flake step still does not pass on services1, and now there is a reason.** It
dies on `sops-secret-strata_api_key.drv`, same hash before and after the run. The store count
of paths matching that secret: **services1 0, services2 2, aibox 2, services3 2, gw 12** — the
three strata modules and the door's `strataBearer` `builtins.readFile` that derivation **at
eval**, `nix flake check` evaluates all six configurations from one box, and no box shares a
store with any other since 2026-11-23. So a services1 switch can never clear it; that item in
`docs/follow-ups.md` said the opposite and has been rewritten with the table.

**Landed, in order, each one read back.** `services1` (head `5418a0b`, `current ==
system-good`, `--failed` empty, `gatus` + `llm-hub` + `llm-hub-probe.timer` active, `/state`
cards `asked just now`) → `services3` (16 behind, and **no boot needed**: nothing in this range
renames a NIC, so the 2026-11-25 `.link` lesson did not apply; its engine stayed up at 34.4
GiB RSS with 6.2 GiB available through the whole build) → `aibox` (the netboot squashfs
unmounted lazily first, activation remounted it on the new store path, kernel `7.3.4` running
= generation) → `services2` (fetch via services1, `strata` + its dashboard active) → `gw`
**last** with `just switch-unconfirmed`, because the change is a dnsmasq restart and a new
vhost on the box that answers DNS for the building: `llm.int` resolves, an existing name still
resolves, recursion works, the 226 resolver answers, `/api/leases` 200,
`front-door-cert-check` `Result=success`, `ra-watch` `success`, and the new path end to end —
`GET /` and `GET /state` through the door both **200** — then `just confirm` inside the
window. Five heads, one commit, all confirmed, `--failed` empty everywhere (aibox's
`libvirtd`, red before the run, is not red after).

**The verb that had never run.** `just llm-hub-door` — written the previous day to answer "is
the whole path alive" — died at `syntax error near unexpected token '('`: bash refuses a `(`
inside a `${host:-default}`. No gate parses the shell inside a recipe (`check-doc-pointers`
checks that the *name* exists), so it shipped broken and unrunnable until the first person who
typed it, who was me, at 23:26, needing it to close a rollback window. Fixed to a two-branch
`if`; the `just check-recipes` (`bash -n` over every recipe body) idea is the open item.

**Then the domain.** Sweeping `common/monitoring-endpoints.nix` from `gw` afterwards turned up
`https://filestore.leighhack.org` resolving to nothing: the public row, the gatus check and
the app's own redirect default had landed in `6854f84`, but rule 14's other half had not — a
public name needs a DigitalOcean record, and a second name needs an authentik callback. Both
now exist: `CNAME filestore → nginx.leighhack.org.` (id `1900519509`; the API first refused
the body with **`Data needs to end with a dot (.)`**, while a read of the same zone prints it
without one), and `OAuth2Provider` pk 34 carries both callbacks. Proved with a control pair
rather than by hoping: the registered public callback 302s into
`default-authentication-flow` carrying itself, an unregistered one is a 400 — the half-done
state looked like the 400. The three-places-no-guard shape of that is an open item, along with
`authentik-oidc-notes.md`'s `docker exec … authentik-server-1` snippets, which have been wrong
since the 2026-10-28 podman cutover (`sudo podman exec -i authentik-server ak shell`).

**What this run left where it was.** services3 needed no reboot and none was taken; the ten Pi
Room clients pick aibox's freshly exported squashfs **on their own next boot** and were not
rebooted; aibox's `/` went from 90 % to 93 % (64 GiB free) and the *declared* `nix-gc.timer`
is due 03:15, so no ad-hoc GC was run under a live engine; `stdenv.isLinux`-style deprecation
warnings came back at this lock (they are visible during aibox's build), which rule 9 makes a
finding and not background noise; and the CS segment's layer-2 merge into VLAN 226 — the thing
the VLAN 1337 removal only stops the symptoms of — is still open in `docs/follow-ups.md`.
