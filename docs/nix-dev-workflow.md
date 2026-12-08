# Nix dev workflow — commands, how to read the result, and the ways it goes wrong

Moved out of `AGENTS.md` on 2026-10-14. `AGENTS.md` keeps the rules: run `just check` before deploying, never evaluate this repo through a path literal, `nix flake check --no-build` must stay warning-free, always read back the rendered unit after editing `ExecStart`, never put a real account in `nixbld`, and kill the survivor of an aborted nix tool call before issuing another nix command. This file has the commands and the full gotchas.

The flake is pure and its sources come from the **git tree**, so everything below runs from this repo root, and untracked files are invisible to it (`git add` new `.nix` files first). **Which repo root is not settled either** — a session runs on whichever box it was started on, so read `hostname` before anything that sshs. That section is first for that reason.

## Which box am I on? — read `hostname` before anything sshs

A session is started on whichever box the operator was standing at. Every flake machine has **the same repo checkout at the same path** (`~/Projects/infrastructure-nix-flake`) and **the same `~/.ssh/agent-hop-key`**, so nothing about the prompt, the cwd, or the git prompt says which box ran it. `hostname` is the first fact of any job that sshs or deploys, not an assumption carried over from the last session.

```bash
hostname                       # gw | services1 | services2 | aibox | monster1 | …
git rev-parse --short HEAD     # which commit this box's copy of the repo is at
git status --porcelain | wc -l # and how dirty it is (rule 5's untracked-file trap)
readlink /run/current-system   # the running generation — differs per box, and is
                               # the thing the GOLDEN RULE confirms
```

**The trap: a hop to the box you are already on succeeds, silently.** The hop key is authorized for `leigh-admin` on every flake machine *including the one you are standing on*, so the ssh that was meant for another box lands back here, exits 0, and prints output that looks like it came from over there. Measured on `gw` on 2026-10-28, as two halves of one tool call:

```text
local:    host=gw gen=/nix/store/si3hsraw…-nixos-system-gw-26.11.20261014.319e4ce
              head=dcedf96 dirty=0
self-hop: hop-host=gw hop-gen=/nix/store/si3hsraw…-nixos-system-gw-26.11.20261014.319e4ce
              hop-dir=/home/leigh-admin/Projects/infrastructure-nix-flake
```

Same hostname, same store path, same repo directory. What changed is the *shell*: the nested ssh carries none of the cwd, the `git log -1`, the `readlink /run/current-system`, the dirty-tree state or the tty that the outer shell had just read, so every one of those facts stops being what the transcript says it is — and `cd ~/Projects/infrastructure-nix-flake` in the outer half is now a claim about a box the inner half is not on. **The GOLDEN RULE cannot hold across two ssh layers** (rule 4: confirm in the *same* shell invocation as the switch), which is what makes a self-hop turn a "deployed and confirmed" transcript into nothing at all. Read `hostname` before issuing the hop; if it equals the target, run the job locally.

Everything machine-shaped in this repo already keys to the local hostname, which is the other half of why it matters — those commands answer *"did you type this here?"*, not *"did you mean to build here?"*:

| What | Reads the hostname how |
| --- | --- |
| `just switch` (`nixos-rebuild switch --flake .`) | nixos-rebuild-ng's `Flake.parse` builds `nixosConfigurations."{attr or uname -n(target_host) or default}"`. With no `#<machine>` and no `--target-host`, `attr` is empty and `_get_hostname(None)` is `platform.node()`: **`--flake .` means the box you are standing on**, and `just switch` can only ever deploy *this* machine — a mistaken machine name is not what bites, a mistaken idea of where you are is. With `--target-host` it runs `uname -n` on the far side instead, so a push that named no `#<machine>` asked the *remote*'s hostname what to build — the same fact, read on the other side of the hop. |
| `just deploy <machine>` | `me=$(hostname)`; when it equals the machine it prints `=== <m> is this box: switching here` and runs the switch locally. **The recipe is correct typed on any box, self-hop included** — hand-written ssh chains are where the mistake lives. |
| `_build-host-guard`, hence `just check-build` / `just test` / `just clippy` / `just build-frontend` / the `just filestore-*` family / `just switch-gui-test` | `[ "$(hostname)" = "gw" ]` — a refusal is a question about where you typed, so "run it on aibox" is a *move*, not an override (rule 22 says why it is also not a workaround for the flake step of `just check`). |
| `just check` | skips its flake step on `gw` and prints why — the skip is a fact about this box, so quoting a green `just check` names the box it ran on. |

Two name collisions to keep apart while mapping a hostname to an address:

- `hostname` says **`gw`** where `common/hosts.nix` calls the same box **`router`** (the table names an address after its job). `just deploy gw` maps the two (`case "$machine" in gw) hkey=router ;; esac`) and `just known-hosts` reads the same table; a hand-written hop has to do the mapping by hand, which is what AGENTS.md's ssh block spells out as `leigh-admin@10.3.1.1`.
- **Every flake box maps its own name to `127.0.0.2` in `/etc/hosts`** — NixOS writes `127.0.0.2  <machine-name>`, measured on all five on 2026-11-25 — so `ssh <self>` from a box is a self-hop behind a second indirection, and `getent hosts <self>` **there** answers `127.0.0.2` rather than the address the network gives it.  Use the IP in every hop, and ask a name from a box that is not the one that owns it (`gw` answers the DNS tables for the network).

Re-verify the rebuild half instead of inheriting this text: nixos-rebuild-ng has moved once already (it is now `nixos-rebuild-ng-26.11`, a Python entry point rather than `switch-to-configuration`'s bash), and the default-machine rule lives in its own source:

```bash
n=$(readlink -f "$(which nixos-rebuild)")
grep -n 'nixosConfigurations' "${n%/bin/*}"/lib/*/site-packages/nixos_rebuild/models.py
```

That prints the one line that decides the machine — `nixosConfigurations."{attr or cls._get_hostname(target_host) or "default"}"` — plus `_get_hostname`'s two branches: `uname -n` over `--target-host` when one was given, and `platform.node()` (this box's hostname) when none was.

**The box also decides the rest of the session, not only the ssh:** `docs/network-upgrade-runbook.md` begins by printing `hostname` on each box before touching it, rule 20 (`git log -1` on a remote box before blaming a config change) only means anything because each box holds its own checkout at its own commit, and `docs/router-ha.md` names the three things keyed to the literal `gw` — a second router under that name would be indistinguishable from the first by every one of them.

## tmux's keys: what pi's warning checks, and what it cannot

pi warns on every start when it is running inside tmux. The check is two `tmux show -gv` reads and nothing else (`checkTmuxKeyboardSetup`, in pi's `interactive-mode.js`; it returns early when `TMUX` is unset, which is why the router — which has no tmux — never printed it): `extended-keys` must read `on` or `always`, then `extended-keys-format` must not read `xterm`. Both tmux defaults are the warning-triggering ones and **nothing in this repo had ever configured tmux**, on any box, so the warning was fleet-wide and permanent until `common/tools.nix` gained `/etc/tmux.conf` on 2026-11-16.

**The warning is not the behaviour, and the warning can go away with the keys still broken.** Three things have to be true for tmux to report a modified Enter, and pi can see exactly one of them:

| Gate | What it is | How to read it |
| --- | --- | --- |
| The server option | `extended-keys on` — *permits* a pane to ask for extended keys | `tmux show -gv extended-keys` → `on` |
| The client terminal | tmux(1): "tmux will always request extended keys itself **if the terminal supports them**". That support is the `extkeys` entry of `terminal-features`, settled **when a client attaches** | `tmux display -p '#{client_termfeatures}'` → contains `extkeys`? |
| The pane, in the end | the result of the two above, as the program inside sees it | `tmux display -p -t "$TMUX_PANE" -F '#{pane_key_mode}'` → `VT10x` means plain Enter still |

Measured on services1, 2026-11-16, on the server already holding the session: the two lines below satisfied gate 1 in one second, and gate 3 stayed `VT10x` with no `extkeys` in gate 2 — because that client attached before the option existed and its feature set is computed at attach. Forcing gate 2 (`tmux set -ga terminal-features 'xterm*:extkeys'`) did **not** flip it either, and was reverted: it asserts a capability this box has no evidence for, and the outer `TERM=xterm-256color` says nothing useful about the emulator behind it. Cheapest first:

```bash
tmux set -g extended-keys on && tmux set -g extended-keys-format csi-u   # this server, live
# then reconnect: a fresh ssh + `tmux attach` — a *new client* is what lets tmux re-query
tmux display -p '#{client_termfeatures}'                          # does it now say extkeys?
tmux display -p -t "$TMUX_PANE" -F '#{pane_key_mode}'             # and not VT10x?
# the only real test is the keystroke: Shift+Enter must insert a newline, not submit
```

Setting the options live works on the session you are in because a session option unset on the session falls back to the global value — which is also why pi reads the **global** (`show -gv`): `tmux set -t <session> …` silences nothing. And `tmux kill-server`, which pi's own `docs/tmux.md` suggests, is never available from inside the session it would take down — the live `set` plus a reconnect is the path that does not eat the agent.

If `extkeys` never appears across reconnects, the limit is the terminal on the other side of the ssh and there is nothing tmux-side left to fix: pi's `docs/terminal-setup.md` names the emulators that cannot distinguish a modified Enter at all (xfce4-terminal, Terminator, IntelliJ's terminal), and `Ctrl+J` is pi's newline that needs no protocol.

Re-verify the declarative half after a switch with `readlink -f /etc/tmux.conf` — and remember a tmux server older than that switch still needs the two live lines, because tmux reads the file only at server start.

## Test a change without applying

The standard, preferred way:

```bash
nixos-rebuild dry-run --flake .            # services1 (the default)
nixos-rebuild dry-run --flake .#aibox      # another machine
nixos-rebuild build --flake .#aibox        # build the toplevel locally, print the store path
```

`dry-run` alone may not build all dependencies, so for anything touching packages/bins run `build` and inspect the result under `/nix/store/` (the path is printed on success). `--target-host` targets a remote host without deploying, e.g. `nixos-rebuild dry-run --target-host leigh-admin@aibox ...` (log in as `leigh-admin` — root is not keyed — with its passwordless sudo), but local `build` is enough to validate config.

`just check` = `nix flake check --no-build` + the hand-written assertion evals (`ls common/check-*.nix machines/gw/lib/check-*.nix` is the list: printer states, the router's two network tables, the 802.15.4 radio tables, the llm-hub rows, the voice platform boundary, the netd config `gw` *would* render, and `common/check-doc-pointers.nix` — the one that reads the instructions themselves, refusing a `just <name>` that is not a recipe, a repo path that does not exist, a `docs/*.md` nothing points at, and an `AGENTS.md` over its line budget, which it ratchets *down* when the file gets shorter, so this file cannot quietly become a log again: AGENTS.md rule 35) + `common/check-markdown.nix` (`just check-md`: every `.md` in the tree is one line per paragraph, with no forced break and no glued heading, list or fence — AGENTS.md rule 34) + `just check-source-size` + `alejandra --check` over every tracked `.nix`; on `gw` the flake step is skipped out loud and `just check-eval` is the gate (AGENTS.md rule 22). `just check-build` = `nix build` of the five deployable machines' system toplevels (compiles everything, activates nothing, GC-roots each output under `/nix/var/nix/gcroots/check-build` until `just check-build-clean`). Use the latter whenever anything is built rather than just evaluated.

## Never evaluate to find out what a change does

The slow way, which looks like the careful way:

```bash
# minutes, and it is the thing that wedges the session
nix eval --impure --expr 'let f = builtins.getFlake "/home/leigh-admin/Projects/infrastructure-nix-flake"; in f.nixosConfigurations.services1.config.services.nginx.virtualHosts."x".locations."/".proxyPass'

# the same value, seconds (rule 3 below)
nix eval '.#nixosConfigurations.services1.config.services.nginx.virtualHosts."x".locations."/".proxyPass'
```

Why the first one is *minutes* rather than slower: `builtins.getFlake "/abs/path"` is a **`path:` flake reference, and those are copied whole** — everything except `.git`, with `.gitignore` **not** consulted (measured with a toy repo: a 20 MB gitignored directory lands in the store, and *one changed byte inside it* is enough to make the next call copy it again under a new name). Here that is the cargo and dioxus `target/` trees plus `.git`, so the eval starts by copying **7.7 GB** into a fresh store path — 7.2 GB of build trees and 516 MB of `.git` against the **26 MB** of tracked source the flake actually reads, i.e. it ships 0.34% useful bytes.

Measured on services1 on 2026-10-18, same expression, four calls:

| call | wall | what it cost |
| --- | --- | --- |
| first ever (cold copy) | **108 s** | 7.7 GB written to the store |
| identical call, tree untouched | **303 s** | re-read and re-hashed all 7.7 GB into a temp dir, then threw it away: the daemon has no record of the temp copy, so **nothing is ever reused, not even with zero edits** |
| one nginx value out of the same flake | **331 s** | the copy again plus a cold evaluation of every machine |
| after `touch crates/target/junk` | **370 s** | a *second* 7.7 GB store path |

That last row is why the store fills up: cargo writes into `crates/target/` constantly, so each call hashes to a new path and keeps its own copy. Six fat `-source` paths from 2026-10-11/12 (2.9 GB each, the pre-`crates/` layout) and three from 2026-10-18 (7.7 GB each) were still on this box, ~40 GB, kept alive by old `.drv` files that name them — `nix store gc` is what reclaims those; `nix store delete` only works on the unreferenced ones, and note the chicken-and-egg: a client whose own argv/environ names the path keeps it alive (`/proc/<pid>/environ` is a GC root), so build the path string inside the script rather than passing it in.

`nix flake metadata . --json | jq -r .path` shows what the *normal* commands use instead: the same tree git-filtered, **26 MB**, in **1 s**. The git filter is what makes the ignored build trees invisible, so they cost nothing here — and a dirty tree costs the same as a clean one (measured: 1 s and 0 s), because the hash covers tracked files only. Full set of sanctioned timings, same machine, same moment: metadata 1 s, one value 1 s, `services1` toplevel `drvPath` 17 s, `gw` 7 s, `aibox` 56 s (see [Evaluation must not build](#evaluation-must-not-build)), and the `?dirty=1` deploy ref 1 s.

`builtins.getFlake` starts a **cold evaluation of the whole flake** — every machine, every crate's source filter, every image pin — so it reuses none of the eval and build cache the last deploy left behind. For a change confined to one service module it is therefore *slower than deploying it*, and it answers a question the running system can answer for free. It also has a second cost: an aborted `nix eval` keeps running and holds `/nix/var/nix/db/big-lock`, so every nix command after it — including `just switch` — queues behind it and looks identical to "this eval is just slow" ([the big lock](#the-nix-big-lock-and-aborted-tool-calls)).

The rule, in order of preference:

1. **Apply it and read the file.** `just switch`, then `/etc/nginx/nginx.conf`, `/etc/systemd/system/<unit>.service`, `systemctl show -p …`, `curl localhost:<port>`. This is the only method that also proves NixOS's own normalisation, and on a warm machine it is usually faster than a cold eval of one attribute.
2. **Check without applying:** `nixos-rebuild dry-run`/`dry-build`, or `just check` / `just check-build`. Same evaluation the deploy performs, so it is cache-warm and its result is reusable by the deploy.
3. **One value, once:** `nix eval .#…` (the flake-reference form, not `--impure --expr`), under `timeout`, and kill the survivor before any other nix command. Never in a loop, and never to ask "did my setting land". If the expression really has to be `--impure`, `builtins.getFlake` **a store path** (`$(nix flake metadata . --json | jq -r .path)`, already copied, so instant), never the working directory.

The same trick deploys a dirty tree without the copy: `nixos-rebuild switch --flake "git+file://$PWD?dirty=1#services1"` archives the **tracked** files as they stand in the working tree, so it costs 6 s on services1 against the ~5 min the `path:`-ref equivalent takes. `dirty=1` is what includes the uncommitted edits; nix refuses the ref without it when the tree is dirty. Use it for a throwaway check, `just switch` for anything you want to keep — the deploy itself is the same either way.

## Evaluation must not build

**Resolved for the crate `-src` stubs on 2026-10-18 — reopened 2026-10-22 for the lock file,** at the bottom of this section. Read the 2026-10-18 story first; the 2026-10-22 finding is the same mechanism through the other door, and the reason it was missed is the warning that ends the old part.

`nix eval` was slow even in its *sanctioned* form, and not only because of the copy above: evaluating a machine's configuration **compiled things**. `nix flake check --no-build` — i.e. `just check` — died on

```
error: path 'wnjjz700yi95dbw9002ir5hm0hqmrhay-frigate-monitor-src.drv' is not valid
```

on a store that had never built that crate, and a cold eval of aibox's config printed `building '…-frigate-monitor-src.drv' on 'ssh://leigh-admin@10.3.1.32'`. An *evaluation* was paying a remote builder, per crate, and `--no-build` could not stop it — the flag governs the command's goal, not what a forced store read does.

The mechanism is crane reading the build inputs **at eval time**: `vendorCargoDeps` does `builtins.readFile cargoLock` and `findCargoFiles src`, both harmless on a plain path and both a **realisation** when handed a derivation. `common/crane.nix` hands it derivations by design — `lockFile` re-emits each `Cargo.lock` as a content-keyed `writeText` so a comment in a `.rs` file cannot invalidate the dependency cache, and `memberSrc`/`withSharedCrates` are `runCommand`s. So every crate's `-src` stub and every `Cargo.lock` got built the moment anything asked for a value out of a configuration that installs one.

The fix is in `common/crane.nix` (`vendorDirFor`): compute the vendor tree from the *plain* source directory and the lock's contents, and hand `buildPackage` a `cargoVendorDir`, which crane's `args.cargoVendorDir or (vendorCargoDeps args)` short-circuits. `wasmSpa` therefore takes `cargoLockPath` rather than `cargoLock`.

Verified rather than argued, because "it should not change anything" is what a rebuild costs:

- **No rebuilds.** `frigate-monitor`, `switch-gui` and `filestore` keep byte-identical store paths across the change (`54v84yci…`, `08hmnn4j…`, `2mf8baix…`), and so do `services1`, `services2` and `gw`'s toplevel `drvPath`s. Identical drvPath means an identical build recipe, so this is proof, not reassurance.
- **The realisation is gone.** Delete one `-src` output, then evaluate: with the fix `nix flake check --no-build` passes with zero `building` lines; with the fix stashed it rebuilds that crate's source tree on aibox and copies it back. That is the A/B, and it is repeatable — so `just check` is now a genuine guard: if a future change makes evaluation read a derivation again, `--no-build` is what says so.

Two things it is *not*: aibox's and pi-room-sys's toplevel `drvPath`s do move on this change, but they move on **any** tracked edit — one HTML comment in `docs/follow-ups.md` produced a third distinct pi-room-sys drvPath — which is a separate, pre-existing cache-invalidation problem written up in [`follow-ups.md`](follow-ups.md). And `nix flake check --no-build` passing is not evidence the eval is clean: once a `-src` output exists, nothing looks different. Delete one, or evaluate a tree that has never been built, before believing it.

Observed 2026-10-14 on services1: two `nix eval --impure --expr` calls to read one nginx location's `proxyPass` — the first aborted and left a lock-holding survivor, the second slower than the `just switch` that finally answered it, after which `grep proxy_pass /etc/nginx/nginx.conf` was instant. The rendered config is the source of truth; the expression is a guess about it.

### Reopened 2026-10-22: the lock file still gets read, and the router pays for it

`just check` on gw started failing with

```
error: Cannot build '/nix/store/7ac7180r3lg3rgk31ry47r88s4c8djpx-Cargo.lock.drv'.
Reason: local builds are disabled (max-jobs = 0)
```

**It is not a regression.** The same call fails at `f923c6e` — the commit this repo's audit-pass branched from — run from a `git worktree`, so nothing in the restructure caused it. What changed is the store.

The mechanism is the one above, through the door `vendorDirFor` did not close: `lockFile` is still handed to crane as `cargoLock`, **without** the `cargoLockContents` that makes the read free, at three sites — `workspaceArtifacts` (`buildDepsOnly`), the native crate arguments, and `wasmSpa`'s `buildPackage`. The trace lands on `machines/services1/services/filestore.nix:82`, `ExecStart = lib.concatStringsSep " " [ "${filestore}/bin/filestore" …` — a module that interpolates its own package into a unit forces that package's derivation whenever anything evaluates the system, and `nix flake check` evaluates the system.

Why it stayed hidden: `…-Cargo.lock` **was in gw's store**, so the read cost nothing and `--no-build` had nothing to complain about. It is gone now — most plausibly a `nix store gc` of a path no root ever pointed at — and it cannot be restored: `nix copy --from ssh://leigh-admin@10.3.1.32` answers `cannot add path … because it lacks a signature by a trusted key`. It is an unsigned locally-built path with no cache, and gw does not build, by design. So a read that had been silently free for four years turned into a hard failure with no commit in between. This is exactly the warning at the top of this section, demonstrated rather than believed: **a passing `--no-build` is not evidence the eval is clean.**

What was tried, and why it is not in the tree. Adding `cargoLockContents = builtins.readFile <lock>` at those three sites — the pairing `vendorDirFor` already uses, so the value is the one crane computes — makes the `Cargo.lock` error go away and uncover a **second** eval-time read: `error: path 'xc2p67qsy0500f2z38krv1kkq7lwjfin-filestore-web-src.drv' is not valid`, i.e. the SPA's `withSharedCrates` source. `crateName = pname` at both `buildPackage` sites (the value crane's discovery returns — `pname` is the manifest's package name at every call site) did not remove it, so some other crane scan of `src` is the reader and it has not been identified. Both experiments were reverted: the pairing is very likely correct, but it cannot be proved drv-neutral from a box that cannot build, and being wrong about the shared dependency wiring costs every crate on the fleet a rebuild. Whoever finishes it does it on aibox, with the before/after `drvPath` comparison this section has always insisted on, and the *second* read is the real work.

**What still works on the router, and what does not.** The assertion evals (`nix eval --impure --raw -f <file>`) and `just fmt` / `just fmt-check` do not evaluate the machines, so they run on gw exactly as before; together they are `just check-eval`, which is the router's gate. `nix flake check --no-build` — and so the flake half of `just check` — does evaluate them, and is skipped on gw with the reason printed. Treat that skip as a workaround for an open bug, not as a licence to skip the check: rule 22's reason for refusing builds on gw is untouched, and the skip is rule 22 *working*. See the next section for the decision and for why "run it on aibox" is a warm store rather than an answer.

### The hop itself was broken, separately — and it is not the operator's ssh

Same day, a different symptom: every delegated build from gw died seconds in with

```
cannot build on 'ssh://leigh-admin@10.3.1.32': error: failed to start SSH connection
to '10.3.1.32': Host key verification failed.
Failed to find a machine for remote build!
```

while `ssh -i ~/.ssh/agent-hop-key -o BatchMode=yes -o ConnectTimeout=5 leigh-admin@10.3.1.32` from the same box answered `aibox` and returned 0. The two commands are not the same ssh. **nix runs the hop as the daemon — uid 0, `HOME=/root` — and that root has no `known_hosts` on gw**, so ssh has no record of `10.3.1.32`, nix's ssh has no tty to be asked on, and it refuses. Read on gw, 2026-10-22:

- `sudo ls -la /root/.ssh/` → `.` (4096) and **`agent`** (the systemd-ssh-proxy socket dir) and nothing else: no `known_hosts`, no key. The operator's `~leigh-admin/.ssh/known_hosts` is what the manual hop reads.
- `sudo cat /etc/static/ssh/ssh_known_hosts` (the target of the `/etc/ssh/ssh_known_hosts` symlink, i.e. NixOS's system-wide file, the one every ssh — root's included — gets to through the `GlobalKnownHostsFile` line NixOS writes in `/etc/ssh/ssh_config`) → **one blank line**. Nothing in the flake declared a host key, so the file the daemon could have used was empty.
- the failure is reproducible without nix in one line: `sudo env -i HOME=/root … ssh -i /home/leigh-admin/.ssh/agent-hop-key -o BatchMode=yes leigh-admin@10.3.1.32 true` → `Host key verification failed`, and adding a `known_hosts` that names that address makes it return 0.

Why services1 and services2 never showed this: their **root** has a hand-made `/root/.ssh/known_hosts` (services1's has 15 lines — `10.3.1.21`, `10.3.1.32`, `10.3.1.36`, the cams, `[nas2.int.leighhack.org]:3022`), so the hop works *there* because someone ssh'ed from a root shell at some point. That is the same shape of debt as every other mutable file no deploy can reproduce: the box that works is the box somebody visited, and nothing in the tree says so.

The fix is in the tree: `common/ssh-known-hosts.nix` (DATA — the four flake machines, rsa + ed25519 each, addresses from `common/hosts.nix`) handed to `programs.ssh.knownHosts` from `common/ssh-hop.nix`, so it lands in `/etc/ssh/ssh_known_hosts` on every box that imports `commonModules`, and the daemon's ssh is the pin whether or not its root ever visited anything. `just known-hosts` prints the lines to paste in, for the day a box is reinstalled or rotates its keys — pinning rather than `accept-new` is deliberate, and the router's own keys are pinned for the same reason: a box that regenerates its keys should fail the hop rather than silently re-trust whatever answers the address.

Two things worth not rediscovering:

- **`-o KnownHostsFile=…` does not exist on this fleet's ssh.** OpenSSH 10.5p1 (`ssh -V`) removed the keyword from the command line: `ssh -G 10.3.1.1 -o KnownHostsFile=/tmp/kh` is a hard error — `command-line: line 0: Bad configuration option: knownhostsfile` — so there is no way to point one ssh at another file, and the generated config file is the only lever. `strings` on the binary shows why: the surviving keyword is `KnownHostsCommand`.
- gw was left working *before* the deploy: on 2026-10-22 its `/root/.ssh/known_hosts` was written with exactly the eight pinned lines, so the hop is live on a box whose checkout predates the flake change (rule 20: check `git log -1` before blaming a config change for a box's behaviour — this is the reverse of that, and it will be silently superseded by the next switch of any box, which writes the store version).

With the hop fixed, gw builds elsewhere: `nix build --max-jobs 0 --expr 'derivation { name = "gw-hop-test"; … }'` printed `building '…gw-hop-test.drv' on 'ssh://leigh-admin@10.3.1.32'… copying 1 paths…` and `cat` of the output path in **gw's** store returned `hi`. It also changes where `just check` on gw dies: the `Cargo.lock` read above now *resolves* (the daemon can build that drv on aibox and copy it back), so the call fails one read later, at `error: path 'xc2p67qsy0500f2z38krv1kkq7lwjfin-filestore-web-src.drv' is not valid` — the **same** store path the section above predicts once the `cargoLock`/`cargoLockContents` pairing is in. Two independent passes agreeing on one hash is corroboration that the pairing is the right next step and that the SPA source read is the real work.

**Observed on the second pass, 2026-10-22, after the new files were `git add`ed**: the untracked file cost its own error first — `nix flake check` died at `Path 'common/ssh-known-hosts.nix' in the repository "…" is not tracked by Git`, with the trace going *through* `nixos/modules/programs/ssh.nix` evaluating `programs.ssh.knownHosts` — which is the proof the option name and its `attrsOf (submodule …)` shape are accepted in the real system context, and the module is in nixpkgs' module list unconditionally (`grep -n programs/ssh

<nixpkgs>/nixos/modules/module-list.nix` → line 337; the module has no
`programs.ssh.enable` gate, so `/etc/ssh/ssh_known_hosts` is written on every system — that blank line is the module, running). Then, tracked, the call died at the filestore read above. Both halves of this section are now measurements, not predictions.

### Prove your own client before you diagnose the remote box (2026-11-14)

A run of three unrelated self-inflicted faults on this workstation produced one confident and completely wrong conclusion: *aibox is dead*. It wasn't — ping 0.1 ms, `:22` and `:8080` open, `/health` 200 in 16 ms, and Prometheus reporting load 0.08 with 0 failed units. Every symptom was in my own ssh path:

- **A wedged forwarded agent.** `SSH_AUTH_SOCK` pointed at `~/.ssh/agent/s.…​.sshd.…` from a login whose peer was gone hours earlier. OpenSSH asks the agent for identities *during* publickey auth, so **every** ssh — including one to `127.0.0.1` — hung after `debug1: Next authentication method: publickey` while KEX had already completed. That combination (KEX fine, auth silent, HTTP fine, metrics healthy) is the signature; nothing about it points at the client until you try localhost. Fix per command: `env -u SSH_AUTH_SOCK ssh …`. `-o IdentitiesOnly=yes` does **not** help — it still consults the agent. Reap the socket only if it is yours to reap: it may belong to someone's live login session.
- **`pkill -f PATTERN` matching its own command line.** The bracket trick (`pkill -f "[a]ibox-probe"`) stops the *pattern* self-matching, but not a second occurrence of the same literal later in the same line: `pkill -f "[a]ibox-probe\.sh"; … rm -f /tmp/aibox-probe.sh` still killed the session it was running in, and ssh reported the bare `255` that means "the remote end hung up". One purpose per ssh call, or no shared substring.
- **A backgrounded job that inherits the session's stdout** (`sudo -b cmd`, `setsid nohup cmd &` without redirects) keeps the ssh session alive forever, which is both a hung tool call and, in quantity, an sshd session pile-up that makes the next connection look slow or dead. Use `systemd-run --collect --unit=… ` (the recipe above in this file) — it detaches by construction and leaves a journal to read.

The ladder that costs seconds and would have ended it immediately: **`ssh` to 127.0.0.1** (if that hangs, it is you) → `ssh -G host` (instant ⇒ not config) → the remote's own metrics (fresh scrape, 0 failed units ⇒ not the box). Three commands, then diagnose. What made it worse is the same thing this file keeps saying about every other tool: the first reading of a hung `ssh` was recorded as a fact about the remote machine, and the next three commands were spent chasing that.

### Closed 2026-10-25, one read at a time: the pairing shipped, the source read is a decision

The `cargoLock`/`cargoLockContents` pairing landed on 2026-10-25 in `common/crane.nix` as **`lockArgs`**, applied to the three places that hand crane a lock file (`crate`, `wasmSpa`, `workspaceArtifacts`), and `just check` on gw died **one read later** — at `…-filestore-web-src.drv`, the store path this section predicted before anybody ran it. So the lock is no longer read; what remains is the second of the two reads, and it is not a pairing.

It had landed *partly* before that: `vendorDirFor` (2026-10-22, from the work above) pairs internally and `crate`'s member branch already stated a vendor dir, which is why the read survived at all — `workspaceArtifacts` had neither half, and a crate handed `cargoLock` bare is read by crane whichever way round it is stated, because `vendorCargoDeps` does a `pathExists`/`readFile` on it. Hence the rule `lockArgs` encodes: **a crate may state both halves or neither**, and `cargoVendorDir` is what lets the contents be stated without the lock being read back. The value is the one crane would have computed — no crate keeps a `.cargo/config.toml`, so `cargoConfigs` is empty either way — which is why this is drv-neutral: the toplevel drvPaths of the two machines that install **no** SPA, `services2` and `gw`, are **bit-identical** across the change, measured on services1 with a warm store (`yqs5l3n6…`, `hjnirr2d2…`, before and after). `services1` and `aibox` do move, and only because the builder text of the four hand-written SPA source derivations moved into `withSharedCrates` — same files, same copies, different whitespace, so a different hash. Prove it for yourself on a box that has never seen the source:

```bash
# the honest detector: --no-build alone still lets an evaluation *realise* a source path,
# and a warm store hides the bug entirely, so take away its ability to build first
nix flake check --no-build --option builders '' --option max-jobs 0
```

**What the remaining read is.** `craneLib.mkDummySrc` — which every crate's dependency build goes through — walks `src` with `builtins.readDir` *while evaluating*, to find the manifests to stub; its own comment calls this "laundering the data at evaluation time". Any `src` that is a derivation is therefore **realised by an evaluation**, and four SPA sources are derivations because a SPA's manifest reads path dependencies that live outside its directory (`common-rs/preview` for filestore, a sibling `dto` for switch-gui and gocardless-dashboard) and so have to be copied around it. Two ways out were tried:

- **An attrset source.** `builtins.readDir` reads an attrset as a file tree, and an attrset is realised by the store rather than by a builder, so it is the same bytes with nothing to build. It does not work: `src` is stringified into the build environment, so stdenv answers `cannot coerce a set to a string: { "Cargo.lock" = «thunk»; … }`. Measured, so the next person does not spend an hour on it.
- **Copy in a build phase** (`postPatch`) instead of assembling a source tree. Not landed, for a reason worth writing down rather than a result: `buildDepsOnly` runs cargo on the same arguments as the crate build, and cargo cannot resolve a path dependency that is not in the tree it is pointed at — so the path dependencies would move *into* the dependency derivation, which changes what invalidates what. That is a decision about the shared wiring, not a simplification, and `common/crane.nix`'s comment on `withSharedCrates` says so where the code is.

The probe that finds it in a tree you inherited: set the SPA's crate list to `[]` and re-run the detector. Plain directory, nothing to add, detector passes — which is how this was localised on 2026-10-25 without reading crane first.

**And it is not router-specific, which the repo had wrong.** The read is keyed to the *flake source*, not to the box: in a fresh `git worktree` on aibox — the network's builder — the detector failed with the same `jfv7x3pz…-filestore-web-src.drv` gw reports, and `--no-build` refuses the stub whether or not aibox would build it in seconds. One `nix eval .#nixosConfigurations.services1.config.system.build.toplevel.drvPath` in that same worktree, and `nix flake check --no-build` printed `all checks passed!`. So every sentence in this repo that said "broken on gw, run it on aibox" was describing a warm store, and the check has been reading as intermittent for that same reason.

### The decision taken 2026-10-25: name the gate, do not buy the wiring

`just check` now splits. `check-eval` is the assertion evals plus `fmt-check` — nothing in it evaluates a machine, so it is honest about being safe on the router and it is what `gw` runs. `check` depends on it and adds `nix flake check --no-build`, and on `gw` that step is **skipped with the reason printed** instead of dying halfway through the gate. The router therefore has an explicit gate rather than a broken one, and no dependency wiring changed to get it.

What was declined, and why it is a decision rather than an oversight:

- **Accept the read** (a `check-eval`/`check` split alone): landed, above. Costs the router a flake-level gate, which the 2026-10-22 audit had already concluded it does not have.
- **Copy the path dependencies in a build phase**: kills the read, but moves `common-rs/preview` and the two `dto` crates into the SPAs' *dependency* derivations, so editing a shared crate can invalidate the cached dep tree of every SPA that reads it. Probably the honest graph; a change to what invalidates what on the four apps the build farm exists for, so it has to be measured (drvPaths and a timed one-line edit in `common-rs/preview`), not reasoned in.
- **Track per-app copies in git**: deletes the symlink machinery and writes rule 2's "never a second copy" into four manifests — and is not even available for `filestore`, whose `common-rs/preview` is shared with non-SPA crates, which is the whole reason `common-rs/` exists.

**The ordering argument is what settles it.** Behind this door is another of the same class: `common/nginx/front-door.nix:80` and `common/nginx-sso-config.nix:27` do `builtins.readFile (config.sopsSecretText name)`, which builds a *decrypted secret* during evaluation. Fix only the SPA source read and `just check` still cannot run on `gw`, so the class fix has to be one deliberate change covering both doors — verified with the detector above — rather than half of it as a side effect of a cleanup. Until then, `check-eval` is the gate, and `check`'s skip message says so on the box that has to hear it.

**And when a read of that class fails, never answer it by evaluating the option.** The failure looks like `error: path '<hash>-sops-secret-pg_pass.drv' is not valid` and invites `nix eval .#nixosConfigurations.<box>.config.services.<app>.databaseUrl` as the probe — which does two damaging things at once. It realises the derivation (a plaintext secret into the store, and on a box with `--no-build` it *builds*, which is the very thing this section is about), and it prints the resolved secret to the terminal, hence to whatever log the session keeps. Hit on 2026-10-28 isolating exactly that `--no-build` error: the eval printed an application's plaintext Postgres password into a transcript, which is rotation work and noted in `docs/follow-ups.md`. The safe probe is the same one this file recommends for every other question — the *rendered* file from a built system, whose secret you then read by path (`$SYS/etc/…`) rather than into a terminal — and the safe probe for "is this failure mine" is `git diff HEAD --stat` plus a stash of the one file you suspect, not an eval of the option that holds the credential.

## Inspect the generated output (the reliable way to know what a service runs)

Once you have a system path `$SYS`:

```bash
cat $SYS/etc/systemd/system/<unit>.service   # exact rendered unit
grep -rn something $SYS/etc/                 # search the built config
```

**Editing a service's `ExecStart`/flags: always re-run `nixos-rebuild build` and read back the rendered unit.** NixOS normalises quoting and expands `${...}` and line-continuations differently from what you typed, so the file you wrote is not evidence of what runs. This is how you confirm what a service actually runs, what port it binds and what paths/flags end up in `ExecStart`.

## Extract a single value or package

```bash
nix build --no-link --out-link /tmp/aibox-sys .#aibox
ls /tmp/aibox-sys/bin            # symlinks into the system
```

Gotcha: `flake.outputs` is a **function** (args `{ nixpkgs, nixos-utils, llama-cpp, ... }`) and `flake.nix` itself is a plain set — import it with no args, then call `outputs flake.inputs`. But evaluating `nixosConfigurations.aibox.config` that way fails with `attribute 'lib' missing`, because `specialArgs`/`nixpkgs.lib` need the flake-resolved inputs that `nixos-rebuild` provides. So use the flake reference form (`nix build .#aibox`) for building.

## Never replace a file a daemon has open

`install`, `mv`, `rsync` without `--inplace`, `cp --remove-destination` and an editor's save-replace all **unlink before they write**: the path becomes a new inode while the daemon goes on writing the old one. The file you read is then frozen at the moment of the swap and nothing about it looks wrong — right owner, right mode, plausible contents, an mtime that never moves. dnsmasq's lease file is the case that bit here on 2026-10-28 (`machines/gw/lease-reader.nix` and `docs/router-and-dns.md`, "The lease table is a channel"), but the shape is general and the daemon is usually the only thing holding the truth.

- Test the suspicion against the daemon, not the file: `sudo ls -l /proc/$(pgrep -x

  <daemon>)/fd/*` and look for a target reading `… (deleted)`. That orphan **is** the
  live state, and root can read it — `sudo cat /proc/<pid>/fd/<n>`.

- Write it back **in place**: `cat saved | sudo tee <path>` truncates the existing inode and keeps its owner, group and mode; `install`/`mv` are the accident all over again. Then restart the daemon so it reopens the path.
- Restore **before** restarting. A daemon that loads a file older than its own memory re-allocates whatever that file is missing — for dnsmasq under `dhcp-authoritative` that is every client whose lease lives only in RAM.
- `SIGHUP` is not usually a repair, and which signals reload what is worth measuring rather than assuming: `systemctl kill -s HUP dnsmasq` left the lease fd `(deleted)` and the mtime unmoved.
- **A comment that says "measured on the box" may be quoting your own earlier command.** The path unit in `lease-reader.nix` was justified by an observation of the lease file being replaced with fresh ownership — made the same day, by the same session, with the `install` that froze it minutes later. The observation was real; the inference ("dnsmasq replaces its own lease file often") was the opposite of what it does, and the *actual* mechanism — dnsmasq chowns the file every time it starts — is what the unit is really for. Re-measure a load-bearing premise instead of inheriting it, and write down the command, not just the conclusion.
- **A guard that waits for an event can lose the event, and then it is a guard that has never run.** `lease-reader.path` watches `/var/lib/dnsmasq` so a chown of the lease file re-grants the dashboard's group; on 2026-11-21 a `systemctl restart dnsmasq` fired it twice, both runs finished while the group was still right, the chown landed after them, and the event it produced was merged into a start job already in flight — so nothing ran again, and the page answered `Permission denied (os error 13)` for three and a half hours. The repair was not a better trigger but a **second mechanism that needs no event**: the same idempotent grant now also runs as dnsmasq's `ExecStartPost`, and the path unit stays for the `install`-replacement case. When a check depends on a notification, ask what happens to the state if the notification is dropped, and give it a path that does not — and make the 5-minute check of that state **repair it and still fail**, so a lost event costs one interval of a broken page instead of an unbounded outage.

- **`curl -f` in a watch turns the diagnosis into silence.** `lease-reader-watch` fetches `/api/leases` to ask the dashboard whether the lease channel is alive, and it used `-f`: that discards the **body** along with the failing status, and the body was the one sentence naming the fault (`{"error":"…: Permission denied (os error 13)"}`). So a 503 arrived as an empty string, was reported as a "note", and the timer stayed green through the whole outage above. Fetch with `-w '%{http_code}'` and keep the body; treat any non-200 from a unit you can see is active as the failure it is.

## One sample per side cannot attribute anything

The shape of the mistake: measure A once, change one thing, measure B once, read the gap as the effect. It is the same error whether the measurement is a throughput number, a lease count, an HTTP status, or a model's output — and it has cost this fleet real days, usually by producing a confident sentence in a doc.

Receipts, all from one day (2026-11-14, `machines/services2/STRATA-TUNE-2026-11-14.md`):

- **Timings.** Four control repeats of one benchmark on one box read 31.2 / 31.9 / 32.0 / 32.6 decode tok/s, and one control pass produced 807 tok/s of prompt against the others' ~1,050. A "+4 %" engine-bump claim written that morning (from one warm pass per side, in the same file) was inside that spread and is corrected there.
- **Output.** A greedy answer fingerprint, taken once per config, "showed" that `STRATA_PF_FUSED=1` changed 2 of 3 completions — and, worse, that a *second* flag shared one of the new hashes, which invited a mechanism story. Three runs of **one** config with nothing changed gave three distinct hashes for two of the three probes. Both the difference and the agreement were draws from one variable distribution; the flags had never been measured.

What is required instead, and it is cheap: **run each side N times and report the spread, or score against a key that does not care about exact bytes.** That is why `strata-answer-check.py` runs N repetitions and prints `stable N/M` per item (only a STABLE item can carry a before/after claim — here that was 1 of 3), and why `strata-answer-score.py` exists at all: it checks answers against a key, so output noise cannot masquerade as regression or improvement. The same rule in the harness's own voice is the noise-floor paragraph at the top of the tune doc, and the same rule about *state* rather than numbers is rule 29 (a frozen lease table looked like a quiet network) and rule 20 (a box's behaviour blamed on a config change it had never received).

One asymmetry worth naming, because it is why this trap feels safe: **a large-looking gap is not the tell.** The 807-tok/s control pass was a 25 % gap and was noise; the effect that survived (prompt speed on one flag) was ~5 % and replicated, on both prompt sizes, on the live endpoint, after the fact. Size is not evidence; repetition is.

## Common checks

```bash
nix flake show               # what the flake exposes (aibox, services1, services2)
git status --short           # untracked files are EXCLUDED from the flake!
nix flake metadata           # locked inputs / rev
```

**One derivation in the fleet asks the build for the network, and a box that will not grant it stops the compile gate there — that is the item, not your change.** `door-entry-management-system` sets **`__noChroot`** — it resolves its deno dependencies from the registry inside its `installPhase`, and its `deno compile` downloads its own runtime — and nix refuses such a derivation outright on a daemon whose `sandbox` is `true`:

```text
```

error: derivation '…-door-entry-management-system-1.1.9.drv' has '__noChroot' set, but that's not allowed when 'sandbox' is 'true'

Reproduce it without building any system: `nix build --no-link --rebuild --option sandbox true ".#nixosConfigurations.services1.pkgs.door-entry-management-system"`. It bites only when the store has to answer that drv rather than *substitute* it: seen 2026-10-28 on aibox after its store had been garbage-collected down 118 GB, and it looked new both times because with a warm store the package substitutes and the flag is never exercised. **Since 2026-11-23 aibox carries `nix.settings.sandbox = "relaxed"`** (`machines/aibox/configuration.nix`, whose header owns the measurements and the cost), so the gate answers where it is typed — aibox — and services1 keeps its own copy for its own switch. `relaxed` is `true` plus network for a derivation that *asks*, so nothing that does not ask is any less hermetic than it was; `just noChroot` names what asks, on the box you are on, and is the probe that makes "which box can build what" a question instead of an hour lost to a refused derivation (the 2026-11-22 upgrade run lost the gate to exactly this: docs/work-log-2026-11.md, "the gate refused to run where the runbook says to run it"). What that relaxation does **not** fix is the package's other half — it is not reproducible: `--rebuild` on the already-valid drv prints `may not be deterministic: output … differs`, so "identical drvPath / identical output" is not a proof that includes this package, and a rebuild that is not a substitution re-compiles 490 M of `deno` self-contained binaries and restarts both door units (`docs/follow-ups.md` owns why).

It still bounds what a run on the *builder* is worth for everything else: every machine is evaluated before anything builds, so services1's and gw's module assertions (`machines/services1/int-dns.nix`, `machines/gw/int-dns.nix`, the network-tables guard) really are checked wherever the gate runs.

And do not chase the refused leg by running the recipe on some *other* box: it builds the tree it is run from, and every box's checkout is its own (measured 2026-10-31: services1 sat at `ea37d22` with 70 dirty files while `gw` ran `a9cef07`, and a patch that applied on one did not apply on the other), so a green run there says nothing about the change in front of you. `git log -1` and `git status --porcelain | wc -l` on the box before trusting what it builds — the same two commands rule 20 asks for before blaming a config change for a machine's behaviour.

## Gotchas

- **`builtins.split`'s separators are `[]` elements in the result, so any filter over it has to test the type.** `builtins.split "-" "aibox-rsa"` is `[ "aibox" [ ] "rsa" ]`, not `[ "aibox" "rsa" ]`. That makes the two filters that look obvious both wrong: `builtins.filter (s: s != "")` keeps every separator (`[] != ""` is true), and `builtins.filter (s: s == "")` keeps only separators. The correct filter is `builtins.filter builtins.isString`. Hit three times in one file set while writing `common/census-rows.nix` and its guard: an emptiness filter in the renderer kept the separators and rendered every SSH key `blob` as a JSON list (the probe then refused its own rendered rows file at startup); a guard over the router's `addn-hosts` lines reported that **every correct line in the file** was malformed, for two unrelated reasons at once — `network-tables.nix` separates fields with a **tab**, which a `split " "` leaves fused into one field, and the assertion tested `isAddress` on field 2, which is the FQDN and never an address. Two related sharp edges: `builtins.init` throws on the empty result of a no-match label, so a last-segment reader written with `init`/`head` needs a fallback; and `builtins.split` takes one literal separator, so folding tabs and space runs needs `replaceStrings` first, since no regex is available in plain `builtins`.

  The durable lesson is not the builtin, it is where the check was: the guard asserted on `common/ssh-known-hosts.nix`, the input table, and passed, while the renderer mangled its output. A generated artefact needs an assertion **on the artefact** (`badRenderedKey`/`badRenderedSocket` in `common/check-census-rows.nix`), and the predicate they share (`isAddress`) is imported from the renderer rather than restated, so the two cannot disagree about one string.

- **A root process can write into a store path, and Python will.** A NixOS store path is read-only only in the DAC sense — files 0444, directories 0555 — and **root ignores those bits on ext4**. So a unit with no `User=`/`DynamicUser=` that runs a Python program from a store path has CPython writing `__pycache__/*.pyc` **into that path** the first time it imports. Measured on aibox 2026-11-16: `strata.service` dirtied its own package, and then *every* strata path on the box (5 of 5, 14-56 files each) was like that.

  Why that is a hash failure rather than a mess: **a NAR records the file list, the contents and the executable bit, but not mtimes.** An added file therefore changes the NAR hash, while a touched timestamp does not — so the box that has the fault keeps calling the path valid (`nix path-info` answers, `--sigs` even says `ultimate`, and the service runs perfectly), and every *other* box refuses to import it:

  ```
  aibox      nix store verify …-strata-unstable
             path '…' was modified!  expected 'sha256:0dw78b70…' got 'sha256:01s7is0h…'
  services1  error: hash mismatch importing path '…-strata-unstable';
                     specified: sha256-x1+VVH0…   got: sha256-sdnwqRnu…
  ```

  Two boxes, one path, and the symptom is on the far side: a `just check-build` that dies after 898 derivations, with nothing on the box that built them to explain it. It is not disk rot (the journal was clean; `ext4` does not checksum) and it is not tampering.

  **Fix:** for the file-set class, delete exactly the newer-than-epoch entries under `__pycache__` and re-run `nix store verify --no-trust <path>` — bytecode caches are regenerable, so this is the whole repair, and it needs **no service restart** (all five went clean with the engine at `active`, `NRestarts=0`). Anything that survives that is a different fault, answered by `nix-store --realise <drv> --repair`, which replaces files under a running process and so wants a window. **Prevention:** `PYTHONDONTWRITEBYTECODE=1` in the unit's `Environment=`, or a non-root `User=`, at which point the 0555 directories do their job. Note that either one *restarts the service to apply*, so it belongs with a restart you already owe. **Detection:** `common/store-hygiene.nix` (from `common/base.nix`) walks the store weekly at idle priority and fails its unit naming the paths, because the fault is silent on the machine that has it.  Re-verify with `sudo nix store verify --no-trust <path>` and `find /nix/store -xdev -type d -name __pycache__ -newermt 2000-01-01`.

- **A mtime inside `/nix/store` is a tell, not the finding.** Nix does not normalise mtimes and the NAR does not contain them, so a path can be full of files with 2026 timestamps and still verify clean (two did on the scan above: a crane source copy and the netboot squashfs). Use the timestamp to *find candidates*, then let `nix store verify` decide — treating "newer than 1970" as corruption produces confident false positives.

- **`pkill -f` on a remote box kills the shell doing the killing.** The pattern is matched against full command lines, and the `ssh 'pkill -f "some-unit"'` wrapper's own command line contains that string — so the session dies, its exit status is 255, everything after the `pkill` in the same command silently never runs, and the tool call looks like a network hiccup. Hit twice in one session on 2026-10-31 (once leaving a pointless build running, once leaving a working tree patched). Either `pgrep -af` first and `kill` the PIDs, or write the pattern with a bracket (`nixosConfigurations[.]services1`) so it does not match itself — and when a remote command vanishes with 255, **re-read the box's state** rather than assuming the first half ran.

- **`nix hash path` is not the hash of a file.** It prints the hash of the *path* (the NAR), and for a single regular file that is a different number from the file's own digest: `sha256sum f` and `nix hash file f` agree, `nix hash path f` agrees with neither. `fetchurl`/`fetchTarball` verify the **file** digest, so a hash written down with `nix hash path` fails as `hash mismatch in fixed-output derivation: specified: … got: …` — and "got" is the correct one, which reads exactly like a corrupted download, a stale CDN edge or a broken TLS middlebox. Measured 2026-10-25 on a `raw.githubusercontent.com` fetch: three bytes-identical downloads, two digests, and an hour spent on the network before the digests were compared with `sha256sum`. Write the pin with `nix hash file`, or break it on purpose and copy the `specified:` value out of the error; `nix-prefetch-url` reports the same thing `fetchurl` wants.
- **Never evaluate this repo through a path literal.** `import /home/leigh-admin/Projects/infrastructure-nix-flake/common/crane.nix` resolves the `../crates` inside it against the **real working tree**, and `lib.cleanSourceFilter` drops only VCS directories and `~`/`.o`/`.so`/`result*` names — it does **not** read `.gitignore` — so `cleanSourceWith { src = ../crates; }` copies `crates/target/` (**3.1 GB** of cargo artifacts) into the store while holding the big lock (next section). The flake path is unaffected: through `self` the same directory arrives already filtered to git-tracked files (the store copy is 132K), which is why nothing in a deploy hints at this and it only bites a throwaway `nix eval --file` that measures something. Read values out of the flake instead — `nix flake check --no-build`, `nixos-rebuild dry-build`, then `$SYS/etc/systemd/system/<unit>.service` — or, for a value with no flake output, `nix eval --impure --expr` against `builtins.getFlake` (flake sources are git-filtered; path literals are not).
- **`nix eval`/`nix build` on a bare path** (e.g. `nix build nixpkgs#foo`) from the repo root resolves against the **repo** flake, not nixpkgs; use `--file <(...)` with an explicit `import` for standalone nixpkgs lookups.
- **Untracked files are invisible to the flake** — `git add` new/changed `.nix` files first.
- **`nix flake check --no-build` is expected to be warning-free**, so a warning is a finding rather than noise. The four classes that were live until 2026-10-14: crane guessing `pname`/`version` from the workspace root (it is a *virtual* manifest — pass both to `buildDepsOnly`, see `common/crane.nix`), the renamed `nix.trustedUsers` (now `nix.settings.trusted-users`), and a unit `after` `network-online.target` without `wants`/`requires` it. It still ends with `error: path '...sops-secret-grafana_secret_key.drv' is not valid`, which predates all of that and is not yours to chase — **verify against clean HEAD (`git stash`) before hunting any error you think your change caused.**

## The nix big lock, and aborted tool calls

A nix client holds the global store lock (`/nix/var/nix/db/big-lock`, nix's exclusive NixDB lock) for its **whole evaluation**, and **an aborted tool call does not stop what it started**. Seen 2026-10-14: a `nix eval` whose tool call reported `Command aborted` went on running for minutes holding that lock. Every nix command after it queued behind the lock and did *nothing* — no CPU, no output, no timeout — which is indistinguishable from "this eval is just slow", and it read as several dead evals on top of the one that was actually stuck.

So: **after aborting a nix tool call, find the survivor and kill it before issuing another nix command**; and when a nix command hangs, look for the lock holder before believing it is evaluating. None of these run nix, so they work while it is wedged:

```bash
pgrep -a -f "nix eval|nix build"     # survivors of aborted calls — kill these
ps -o pid,stat,etimes -p <pid>       # D = blocked in I/O, not computing
sudo ls -l /proc/<pid>/fd | grep big-lock   # the holder is a nix-daemon child
```

**The holder is not always a survivor of *your* aborted call: an editor's language server can sit on the lock for hours** (measured 2026-11-15, on two boxes in one deploy run). Zed's remote server starts `nixd`, `nixd` forks `nixd-attrset-eval` workers, and each of those talks to the daemon — so the lock holder is a `nix-daemon <pid>` whose *parent is nixd*, not a nix CLI anyone ran. On services1 it had held the lock **1 h 56 min** and `nixos-rebuild switch` had been sitting on `nix-instantiate --find-file nixos-system` for five minutes; the identical shape was found on services2 mid-deploy, where the switch had printed the same `copying path` line for 90 s. Neither showed up in `pgrep -f "nix eval|nix build"`, because neither is one, and SIGTERM did nothing — the eval workers were blocked in `flock`, so the **daemon children had to be killed with `-9`** (`kill -9` on the `nix-daemon <pid>` processes plus their `nixd-attrset-eval` parents). Both switches resumed the second the lock was free: services1 went from 77 copied paths stuck to 283 plus a running build within one poll.

Ask *who* holds it, not just *whether* it is held — `pgrep` for nix commands is blind to this:

```bash
for p in $(sudo ls /proc | grep -E '^[0-9]+$'); do
  sudo ls -l /proc/$p/fd 2>/dev/null | grep -q big-lock && \
    echo "HOLDER pid=$p ppid=$(awk '/^PPid/{print $2}' /proc/$p/status) cmd=$(tr '\0' ' ' < /proc/$p/cmdline | cut -c1-60)"
done   # a ppid belonging to nixd/any editor server means the lock is not yours to wait out
```

Killing the client takes the daemon's child, and the lock, with it. Killing `nixd`'s workers costs an editor its Nix IntelliSense until the editor restarts it, which is a cheap price against a deploy that is silently waiting; it does not touch any service. `nix eval --raw --expr '"ok"'` returning instantly is the proof the store is free again.

**A deploy can also be starved by a *healthy* nix command on the same box**: a GC holds this same lock for its whole run, so `nix-collect-garbage` and `nixos-rebuild switch` serialise by design. That is the one case worth waiting out (read the GC's log to decide), and the reason the two are never started together here.

## Building in a detached unit (for builds that outlive the tool call)

`systemd-run` without `--no-block` waits for a oneshot to *finish*, so a harness timeout interrupts the build. Start it detached and poll:

```bash
sudo systemd-run --no-block --unit=deploy-build --collect --service-type=oneshot \
  --property=DynamicUser=no --property=TimeoutStartSec=3600 \
  --setenv=PATH=/run/current-system/sw/bin --setenv=HOME=/root \
  /run/current-system/sw/bin/bash -c \
    'cd /home/leigh-admin/Projects/infrastructure-nix-flake && nixos-rebuild switch --flake .#services1 \
       > /tmp/deploy.log 2>&1; rc=$?; echo SWITCH_EXIT=$rc >> /tmp/deploy.log; \
       if [ "$rc" -eq 0 ]; then nixos-confirm >> /tmp/deploy.log 2>&1; echo CONFIRM_EXIT=$? >> /tmp/deploy.log; \
       else echo CONFIRM_SKIPPED=switch_failed >> /tmp/deploy.log; fi; \
       readlink -f /run/current-system /nix/var/nix/profiles/system >> /tmp/deploy.log'
```

Seven traps in that block: three hit for real on 2026-10-15 (first run of `docs/network-upgrade-runbook.md`), two more on 2026-10-21 while running a `nix build` loop detached the same way (the shebang, and `BUILD_$m_EXIT`), and the two about *who runs the unit* and *where the log goes* on 2026-11-03 while deploying `gw` with it. All of them are cheap to fix in a script file rather than inline — write `/tmp/nu-switch.sh` and `install -m 755 /dev/stdin` it onto the box:

- **`--setenv=HOME=/root` means `cd ~/Projects/…` is `/root/Projects/…`.** Use the absolute repo path.
- **A deploy of *another* box belongs in a unit running as the operator, not as root:** `--uid=leigh-admin --gid=users`, and no `--setenv=HOME`. Hit 2026-11-03 running `just deploy gw` detached as root: it died in its first `git rev-parse --show-toplevel` with `detected dubious ownership` (root + `HOME=/home/leigh-admin` is a combination git refuses; see the next bullet), and with `HOME=/root` it would have died one step later on `$HOME/.ssh/agent-hop-key`, which only exists in the operator's home. The recipe needs no local root at all — its `sudo` runs over ssh, on the target — and the GOLDEN RULE is unaffected, because `deploy` chains switch `&&` confirm **on the target** in one remote shell either way.
- **A unit that goes `inactive` in under a second has not started your job, and its log file may not exist.** Read `journalctl -u <unit>` before reading the log: the two failures that look like "the detached pattern is broken" both happen *before* the redirect succeeds — a shebang that does not exist (below), and a `>` onto a file the unit's user cannot open, which includes a stale log of that name left by an earlier human deploy (`/tmp/deploy-gw.log` on services1 was one, and the unit exited 1 having written nothing). Pick a fresh log path per run — `/var/tmp/deploy-<machine>-<date>.log` — and note that `sudo journalctl -u <unit>` needs `-u` for the *unit name you passed*, since `--collect` forgets it as soon as it exits.
- **A unit whose `PATH` starts at `/run/current-system/sw/bin` has no working `sudo`,** and the error is a lie about the filesystem: `sudo: /run/current-system/sw/bin/sudo must be owned by uid 0 and have the setuid bit set`. NixOS's setuid sudo is the **wrapper** at `/run/wrappers/bin/sudo` (`-r-s--x--x root root`); `sw/bin/sudo` is the same package's bare, un-setuid binary, and it is what `PATH=/run/current-system/sw/bin:…` resolves. Measured 2026-11-22 deploying `gw` **from `gw`**: rule 27 makes `just deploy gw` degenerate into a local `nixos-rebuild switch && sudo nixos-confirm`, so the deploy that needs no local root in general does need it here — and the unit died at that `sudo`, with nothing activated, nothing confirmed and `auto-rollback` never armed (`readlink /run/current-system /nix/var/nix/profiles/system-good` still equal, `is-active auto-rollback.timer` = `inactive`: a clean refusal, which is the failure mode you want). Same for `just check-build`, whose GC-root step is `sudo -n ln`. Fix: put the wrappers first — `--setenv=PATH=/run/wrappers/bin:/run/current-system/sw/bin:/usr/bin:/bin` — or skip `just` and call `/run/current-system/sw/bin/nixos-rebuild` + `nixos-confirm` from a root unit, which is what the recipe at the head of this section does. `NoNewPrivileges` is **not** the mechanism: the unit reports `NoNewPrivileges=no` and still fails, so do not go looking there. Re-verify with: `ls -l /run/wrappers/bin/sudo /run/current-system/sw/bin/sudo`, and `sudo systemd-run --wait --pipe --collect --uid=leigh-admin --setenv=PATH=/run/wrappers/bin:/run/current-system/sw/bin /run/current-system/sw/bin/bash -c 'command -v sudo; sudo -n true'`.
- **Confirm only if the switch exited 0.** Running `nixos-confirm` unconditionally marks the generation *currently in `/run/current-system`* good even when activation aborted halfway — and activation flips `/run/current-system` before it finishes, so a switch that dies at the end (aibox: a bind mount of a store path that moved, exit 4) leaves a half-activated system marked good and the auto-rollback timer disarmed. `SWITCH_EXIT!=0` means "read the log", never "confirm".
- **Root must trust the checkout**: `sudo git config --global --get-all safe.directory` must list the repo, or nix refuses it with libgit2's "not owned by current user". services1/services2 have it, aibox did not (`docs/follow-ups.md` has the item to declare it).
- **The script's shebang has to be a path that exists**: `#!/bin/bash` is not a thing on NixOS, and the unit dies in a heartbeat with `bad interpreter: No such file or directory` (status 126) before writing a line of log — which looks like the detached pattern not working. Use `#!/run/current-system/sw/bin/bash`, or no shebang at all and invoke it as `bash /tmp/the-script`.
- **Bash reads `$m_EXIT` as one variable name.** A loop that logs `BUILD_$m_EXIT=$rc` prints `BUILD_=0` for every machine, so the log says "a machine passed" rather than which one. Write `${m}_EXIT` in any marker built from a loop variable.

Poll `/tmp/deploy.log` and the unit state (`systemctl is-active deploy-build`, `journalctl -u deploy-build`); do not sleep to the expected finish time. Chaining `nixos-confirm` inside the unit keeps the GOLDEN RULE intact — the unit *is* the shell invocation. `nixos-rebuild switch` does link `/nix/var/nix/profiles/system`, so the boot target follows the switch; that only needs the manual `nix-env --profile ... --set` fix when activating a closure by hand with `switch-to-configuration switch` — the shape `common/nixbld.nix`'s header describes.

### The rollback net is a five-minute window, and `just switch-unconfirmed` is how to use one

`just switch` and `just boot` end in `sudo nixos-confirm`, and that command is `systemctl stop auto-rollback.timer` followed by pointing `system-good` at `/run/current-system`. So on the standard path the net exists for the duration of the activation and is gone within a second of it returning 0. Read off the box rather than remembered: the timer is `OnActiveSec=5 min` with `RemainAfterElapse=false`, and `nixos-confirm` is 8 lines of shell that stops both the service and the timer.

What that covers is a **failed activation**. `nixos-rebuild switch` exits nonzero, the confirm never runs, and `auto-rollback-start` walls, sleeps 30 s, runs `switch-to-configuration boot` and writes `b` to `/proc/sysrq-trigger` — a hard reboot into the last confirmed generation. What it does **not** cover is a switch that activates cleanly and leaves the service it started wrong, which is the whole shape of a resolver/DHCP cutover: by the time you can `dig` anything, the generation has already been marked good and the timer stopped.

`just switch-unconfirmed` is for that case. It is three verbs, not one, because a window you cannot close is just a reboot on a delay:

| verb | what it does |
| --- | --- |
| `just switch-unconfirmed` | `nixos-rebuild switch --flake .` with no confirm, then `systemctl restart auto-rollback.timer` so the five minutes start when the switch *finishes*; prints `list-timers` and the checks to run, and **fails** if the timer is not actually active |
| `just confirm` | `nixos-confirm`, then compares the two `readlink -f` paths and refuses if they differ or the timer is still running |
| `just rollback` | Activate the previous generation's **own** `switch-to-configuration switch`, confirm, then move the profile with `nix-env --profile … --set` so the boot target follows: the previous generation back in seconds, no reboot, and no flake, no `NIX_PATH` and no network needed |

Three things about it worth knowing before the first use:

- **Restarting the timer is the point, not a detail.** Activation starts it (boot does too), but *where* in an activation is not something to rely on, and a switch that takes over five minutes outruns its own safety net either way (AGENTS.md rule 4). A restart makes "five minutes" mean five minutes from the end of the switch.
- **The window ends in a hard reboot, not a graceful one.** `sysrq-trigger b` fires whether or not you were still typing, so it is a window to validate *in* — `just rollback` is how you get the old generation back without being rebooted into it.
- **`--rollback` takes no flake argument, and on this fleet that means it does not work at all** (measured 2026-12-01, on `gw`, five minutes into a broken `llm-hub`). It is mutually exclusive with `--flake`/`--file`/`--attr` (`nixos-rebuild --help`), and root on these boxes has no `NIX_PATH` config source, so `sudo nixos-rebuild switch --rollback` fails while still *building* `config.system.build.nixos-rebuild`: `error: file 'nixos-config' was not found in the Nix search path (add it using $NIX_PATH or -I)`. The emergency verb therefore needed the very thing a bad generation may have broken, and the recipe no longer calls it: the generation being rolled back is already a complete config, so `just rollback` activates `system-<n>-link/bin/switch-to-configuration switch` itself. Two consequences of doing it by hand, both handled in the recipe and both worth knowing when typing it out under pressure: the profile pointer does **not** follow a hand-activated closure, so the boot target stays on the generation that just broke something until `nix-env --profile /nix/var/nix/profiles/system --set <prev>` says otherwise (`just deploy`'s own note on `--set` is the same fact one layer up), and `nixos-confirm` still has to come after the switch with `&&` and nothing else, because a rolled-back-but-unconfirmed generation is a generation the rollback timer is now pointed at. What "previous" means is unchanged, and it is the reason the verb is safe: the newest profile link that is not the running closure is the last **confirmed** generation, precisely because you did not confirm the one you are leaving.

The cutover it was written for is `docs/netd-2026-11-26.md` §5, and the thing that makes it worth doing there is not SSH: the netd commit changes no interface, no firewall rule and no `sshd`, so the risk it defuses is "DNS stopped answering", not "the box became unreachable".

### The identity half of that hop is not the host half, and it was missing everywhere

Rule 25's section above fixes what an ssh **checks** (the host keys). It never touched what an ssh **offers** (the identity), and that half was hand-written everywhere: the hop key lives at `~/.ssh/agent-hop-key`, which is none of the names ssh tries on its own (`id_rsa`, `id_ed25519`, `id_ecdsa`, …), and **no ssh-agent runs on these boxes**. So any ssh that does not carry `-i ~/.ssh/agent-hop-key` has nothing to offer, and sshd's last offer is a **prompt** — which is what `git pull` printed on services3 on 2026-11-15, out of a job that had no terminal to answer it:

```
(leigh-admin@10.3.1.20) Password:
```

Read on the box that day (`ssh` from services3, all four lines of state):

- `ls -l ~/.ssh` on services3 → **only `agent-hop-key`** (mode `0600`). No `config`, no `known_hosts`, no `id_*`. The host half is fine anyway, because `/etc/ssh/ssh_known_hosts` is rule 25's store-pinned file and every ssh reads it through NixOS's `GlobalKnownHostsFile` line; the identity half is the file that does not exist.
- `ssh -o BatchMode=yes -o ConnectTimeout=5 leigh-admin@10.3.1.20 true` → `Permission denied (publickey,password,keyboard-interactive)` — every mechanism refused, and `BatchMode` is what turns the prompt into that line. Without it the attempt simply hangs, which is why the same fault reads as "the network is down" rather than as "no key was offered".
- `git ls-remote origin` (origin = the peer checkout over the LAN, git's ssh is not `BatchMode`) → two `Permission denied, please try again.` then `Received disconnect … Too many authentication failures`. The runbook's trap fires on a box that has **one** identity, not several: sshd's per-connection attempt limit is reached by *password and keyboard retries*, since the prompt is looped three times by ssh itself.
- `ssh -V` → `OpenSSH_10.6p1`.
- The `agent` entry in several boxes' `~/.ssh` is **not** an ssh-agent holding keys: it is the socket dir of systemd's ssh-proxy, whose `Include` in `/etc/ssh/ssh_config` matches only `.host`, `machine/*`, `unix/*`, `vsock/*` pseudo-hosts — nothing on this network's addresses. Typing `~/.ssh/agent` and concluding "there is an agent" is the wrong reading of the only ssh-adjacent thing a `git pull` on these boxes ever had.

So the fleet had three different shapes of the same missing fact, and one of them is a lie: services1 and aibox keep hand-written `/root/.ssh/config` stanzas (aibox's since Sep 2025, services3's added 2026-11-11) that name an identity for *root* only, the `deploy` recipe in `just/deploy.just` passes `GIT_SSH_COMMAND` inline per call, and the operator account had nothing at all.

The fix, in the tree: `common/ssh-hop.nix` — the module that owns the *host* half of this hop (`programs.ssh.knownHosts`) — now also owns the identity half, as `programs.ssh.hosts`: one block whose attribute name is the space-joined host list **generated from `common/hosts.nix`** (the same table `just deploy` and `just known-hosts` read), carrying `IdentityFile ~/.ssh/agent-hop-key`, `IdentitiesOnly yes` and `ConnectTimeout 5`, which the module renders as a `Host …` block in `/etc/ssh/ssh_config`. The module's option is a map whose **names are `Host` patterns** and whose documented example is exactly this stanza (`IdentityFile` + `IdentitiesOnly`), so nothing here is hand-written ssh syntax.

It cannot be a per-user `~/.ssh/config`, and that is not a style choice: this pinned nixpkgs' `users.users.<name>` submodule has **no file-writing option at all** — `just check` refuses `users.users.leigh-admin.extraFiles`, and this release moved authorized keys to `AuthorizedKeysFile` + `/etc/ssh/authorized_keys.d` (`nixos/modules/services/networking/ssh/sshd.nix`), leaving home files to Home Manager, which this flake does not use. The system file is the only declarative place left. `~` in `IdentityFile` is expanded by ssh to the **calling** user's home, which is what makes one line correct on six boxes without naming one of them.

What each of the three options is for, and why nothing else is in the stanza:

- **`IdentitiesOnly yes`** is the documented fix for `Too many authentication failures` (`just/deploy.just`, in the `deploy` recipe): a box that offers every identity it has is refused *before* the right one is tried. Offering exactly one is what makes a LAN hop answer at all.
- **`ConnectTimeout 5`** so a hop to a box that is not answering fails inside a tool call rather than hanging it (rule 11: bound every wait).
- **deliberately *not* `PasswordAuthentication no`.** services3's owner account keeps a password login as the spare path onto a box whose only uplink is a Wi-Fi dongle (`machines/services3/users.nix`, which warns to check `sudo sshd -T | grep -i passwordauthentication` after any ssh change). A stanza keyed by **host**, not by user, would retire that fallback for whoever types it; pubkey is tried first, so the identity above answers a LAN hop while the password path stays available underneath it.
- the NAS's address **is** in the list (it is ssh'ed with the hop key, `docs/nas-and-borg.md`), the core switches **are not** (Telnet only), and off-flake hosts (`monster1` at `10.3.1.11`, the `10.3.14.x` printers) are not in `common/hosts.nix` at all, so they keep needing their explicit `-i` until they join the flake.

What this changes, in one line per habit: a LAN `git pull`/`git fetch`/`nix copy` typed as `leigh-admin` now works **by itself**, with no `GIT_SSH_COMMAND` and no `-i`; a bare `git pull` on a box with no GitHub credential still dies **before** GitHub — measured on services3 after the switch: `Host key verification failed`, because `common/ssh-known-hosts.nix` pins the network's own addresses and GitHub was not in that table. A box that has pinned GitHub by hand (the router's root `known_hosts` has) reaches the next line and dies at `Permission denied (publickey)`. Both are the same fact — the box has no GitHub credential of its own — and neither is a prompt to fix. `gw`'s bare `git pull` has always been one of the two. **That reading expired 2026-11-22**, when the table grew github.com's published keys and services3 grew a credential of its own; the addendum below says what is and is not true now, and the two strings quoted above are still exactly what `services2` prints (`gw` stopped printing them on 2026-12-01, when it grew a credential and dropped its peer remote — `machines/gw/README.md`). Root's half is **not** fixed by the tilde form — `~` expands to `/root`, and `/root/.ssh/agent-hop-key` does not exist — so the hand-written `/root/.ssh/config` stanzas (aibox's since Sep 2025, services3's added 2026-11-11, both naming the **absolute** `/home/leigh-admin/.ssh/agent-hop-key`) stay the only thing that puts an identity on the daemon's ssh, and `docs/follow-ups.md` keeps that open. What *would* close it is the same block with an absolute path — root reading the operator's key is already this fleet's documented practice (`mkRemoteBuilder`'s `sshKey`, and follow-ups' `sudo env NIX_SSHOPTS='-i …'` escape hatch), which is why the choice is written down rather than made quietly: an absolute path in the *system* file also puts `IdentitiesOnly yes` on the NAS and on every user of these addresses at once, and the NAS's other accounts have never been checked.

Re-verify after any switch of a flake machine, in this order (the first two are the proof, the third is what the file actually holds — rule 21's "deploy it and read the rendered file"):

```bash
grep -A 4 '^Host 10' /etc/ssh/ssh_config            # the rendered file (rule 21)
ssh -G 10.3.1.20 | grep -E 'identitiesonly|agent-hop'   # stanza deployed
# on another box, so the identity is exercised across a hop:
timeout 20 ssh -i ~/.ssh/agent-hop-key -o BatchMode=yes leigh-admin@10.3.2.213 \
  'cd ~/Projects/infrastructure-nix-flake && git ls-remote infra main'
```

There is nothing to `cat` in `~/.ssh`: the identity lives in the system file, and a `~/.ssh/config` on a flake machine is now by definition a hand-made leftover — the mutable-file shape this repo's own audit named, and the thing a deploy can no longer reproduce.

### 2026-11-22: GitHub joined that table, and the *credential* half became per box

The sentence above — "a bare `git pull` on a box with no GitHub credential still dies before GitHub" — is a fact about a box that has **one identity and no way to hold another**. Both halves of it moved on 2026-11-22, and this section is what makes the old reading and the new state hard to confuse, because the two failure strings are the same and mean different things depending which half is missing.

**The host half became network-wide.** `common/ssh-known-hosts.nix` is a *store-pinned* table (rule 25) and had exactly one answer for every ssh on every box: the network's own addresses. github.com was accepted by nothing declarative, so whichever `~/.ssh/known_hosts` someone had ssh'ed from by hand was the only thing that ever said yes — and `Host key verification failed` came *before* GitHub was asked, which is why it reads as "the repo is gone" rather than as "this box has never trusted the host". GitHub **publishes** its host keys (`api.github.com/meta`'s `ssh_keys`), so the entry is not a scan's output: on 2026-11-22 the three published keys and an `ssh-keyscan github.com` run from services1 across the network agreed byte for byte — the same cross-check the file applies to a scanned *machine* key, from the other side — and all three types are pinned, because GitHub presents whichever of them it negotiates and a table holding one of them refuses the moment it presents another. `just github-host-keys` is the verb that prints both lists and the verdict on their agreement.

**The credential half became per box, and it cannot be declarative.** A push needs an identity ssh *offers* to github.com, and the only declarative place for an identity is the system `ssh_config`, which is keyed to `common/hosts.nix`'s addresses on purpose (a `Host` block naming the hop key is the documented leak trap that puts the LAN key on the GitHub remote). So the answer is the same shape as the hop key's: **a per-box `~/.ssh/id_ed25519`, installed on the box, whose public half GitHub was given** — `id_ed25519` because it is one of the names ssh tries with no config at all, which is the whole reason no box needs an `ssh_config` stanza for GitHub. `machines/services3/README.md` owns that box's procedure and receipts, and the one decision in it that is not a habit: **the public half was registered as a repo-scoped deploy key with write access, not as a key on the account.** `ssh -T git@github.com` on services1 and aibox answers `Hi cjdell!`, i.e. theirs are *account* keys, which can read every private repository that account can — including the thingino firmware repo whose history carries the cameras' Wi-Fi PMKs (rule 30). A key bolted to a bench box whose only uplink is a Wi-Fi dongle should not be able to do that, and a deploy key can push and pull this repository and nothing else. `read_only=false` is load-bearing: a read-only deploy key *authenticates* a push and then refuses the write, which reads as a broken remote rather than as the wrong grant.

So the map today, read off all five boxes with `just repo-status` (which is exactly that question, per box, and unsets `SSH_AUTH_SOCK` for the reason of the section below):

| box | reaches GitHub | how |
| --- | --- | --- |
| services1 | yes | its own `id_ed25519`, an **account** key (`cjdell`) |
| aibox | yes | its own `id_ed25519`, an **account** key (`cjdell`) |
| services3 | yes (2026-11-22) | its own `id_ed25519`, a **deploy key**, write access |
| services2 | no | no credential; the relay dance in `machines/services2/README.md` still applies, and it is the **last** box that needs it |
| gw | yes (2026-12-01) | its own `id_ed25519`, a **deploy key**, write access — it still must not build, and it no longer carries the peer remote (`machines/gw/README.md`) |

Two things that look the same and are not: a box with the *host* half missing dies with `Host key verification failed` and GitHub is never contacted; a box with only the *credential* missing dies at `Please make sure you have the correct access rights` / `Permission denied (publickey)`, which is GitHub's own refusal. Since 2026-11-22 no box is in the first class, because the host half is now the same answer everywhere; since 2026-12-01 only `services2` is in the second. And a box that reaches GitHub answers `git ls-remote origin HEAD` with a rev, which is what makes its `ahead N` in `git status -sb` a live fact rather than the stale-ref trap the runbook names.

**Re-verify** after any deploy of any flake box, in this order:

```bash
just repo-status                                 # every box: head, remotes, reaches/NO-CREDENTIAL
grep -c github /etc/ssh/ssh_known_hosts           # 3 once this box is switched onto the entry
just github-host-keys                             # scanned vs published, and their agreement
# on the box that holds its own deploy key (services3 since 2026-11-22, gw since 2026-12-01):
ssh-keygen -l -E md5 -f ~/.ssh/id_ed25519          # the box's own key fingerprint
# on services1, the only box with gh configured (the grant is off-box state this flake cannot see)
gh api repos/leigh-hackspace/infrastructure-nix-flake/keys --jq '.[]|{title,read_only}'
```

### …and the third shape of it: a **stale** `SSH_AUTH_SOCK` makes a LAN hop *hang*

Measured 2026-11-18 on services2, while trying to read aibox's engine version. aibox was up (0 % packet loss, `strata2.int` answering through the door), and every ssh to it produced **no output and no error** until the tool call's timeout killed it — the exact behaviour of "that box is down", on a box that was not down:

```bash
env | grep SSH_AUTH_SOCK        # …=/home/leigh-admin/.ssh/agent/s.eO13AVj5mY.sshd.212310.YWUjOvlEFh
timeout 10 ssh -o BatchMode=yes 10.3.1.32 true           ; echo rc=$?   # rc=124, silent
env -u SSH_AUTH_SOCK timeout 10 ssh -o BatchMode=yes 10.3.1.32 'hostname'  # aibox, rc=0
ss -x -p | grep "$(basename $SSH_AUTH_SOCK)"            # nothing: no process at the other end
```

So this is a **third** failure mode of the same hop, and it is not the host half (rule 25) nor the identity half (rule 32) — `/etc/ssh/ssh_config` was correctly rendered and `ssh -G` showed the stanza, and `ssh -vv` gets as far as `Next authentication method: publickey` and *then stops*, because the agent named by the environment never answers. `BatchMode` does not save you here: it refuses to *prompt*, it does not refuse to *wait*.

Where the variable comes from is the thing the section above already warned half about: the `~/.ssh/agent/` directory is systemd's ssh-proxy socket dir, and a session that was started through one (or a harness that forwards an agent) leaves `SSH_AUTH_SOCK` pointing into it. The peer dies with the session; the variable survives in whatever shells were inherited from it — and a long-lived one (tmux, an agent session, this harness's own shell) can carry a dead socket for hours. The sockets in that directory age back to 2026-10-14 on this box, so the litter is normal; the hazard is only the exported name.

**It has the converse too, and that is the one that wastes an hour** (measured 2026-12-01 on `gw`, setting that box's GitHub credential): the exported `SSH_AUTH_SOCK` named a socket file that **does not exist**, so `ssh-add -l` said `No such file or directory` and `ssh -T git@github.com` said `Permission denied (publickey)` — reading as "no agent was forwarded to me", while a *live* forwarded agent sat in the same `~/.ssh/agent/` under a different name, two characters away. `ls -t ~/.ssh/agent/` is not the answer either (mtime is when sshd made the file, not when the peer died): probe each one and believe the one that answers — `for s in ~/.ssh/agent/s.*; do SSH_AUTH_SOCK="$s" ssh-add -l; done`, then export that path for the calls that need the agent and unset it for the LAN hops. Both shapes are the same fact, and the fact is that the variable and the socket are two different things.

The two lines that fix it, in order of preference:

```bash
unset SSH_AUTH_SOCK                          # this shell only; the honest default here,
                                             # since no ssh-agent is meant to run at all
ssh -o IdentityAgent=none 10.3.1.32          # or per-call, when you must not touch the env
```

Worth knowing before reaching for a fix in the tree: `programs.ssh` has no "ignore the agent" setting, and the identity the fleet needs is already a **file** (`IdentityFile ~/.ssh/agent-hop-key` + `IdentitiesOnly yes`), so the agent is never what a LAN hop needs — an unset `SSH_AUTH_SOCK` costs nothing on these boxes. Do **not** "fix" it by dropping `IdentitiesOnly yes` to let the agent be skipped: that is the option that makes `Too many authentication failures` come back (the bullet above), for a symptom the environment caused. Re-verify with the pair above: silent-then-124 with the variable set, answer-then-0 with it unset.

The first line answers **two** lines once the stanza is deployed — `identitiesonly yes` and `identityfile ~/.ssh/agent-hop-key` — and six on a box that has not been switched since: `identitiesonly no` plus ssh's five built-in defaults (`id_rsa`, `id_ecdsa`, `id_ecdsa_sk`, `id_ed25519`, `id_ed25519_sk`), none of which any LAN box accepts. `ssh -G` prints the resolved config **without connecting**, so it is the cheap half of the proof; `git ls-remote infra main` is the half that proves the stanza is the thing a `git` ssh actually uses.

**Amended 2026-12-08 on services2, with the `reaches` half of it corrected.** The 2026-12-01 converse reproduced exactly: a harness shell inherited `SSH_AUTH_SOCK=…/s.eO13AVj5mY.sshd.998.KxM1rlIdam`, `pid 998` was `GONE`, the socket file was absent, and `git fetch origin` answered `git@github.com: Permission denied (publickey)` — reading as *agent forwarding is off* while the operator's forwarding was working the whole time. The `s.<session>.sshd.<pid>.<rand>` name **encodes the connection's sshd pid**, so the diagnosis is mechanical: `ps -o comm= -p <pid>` answers `GONE` for the inherited one and `sshd-session` for the live one, and `for s in ~/.ssh/agent/s.*; do SSH_AUTH_SOCK="$s" ssh-add -l; done` returns `Connection refused` for every corpse and `3 key(s)` for the one live socket. `env SSH_AUTH_SOCK=<that path> git fetch origin` then worked, which is this section's own advice — export the live path for the calls that need the agent — and rule 32 still forbids `GIT_SSH_COMMAND`, so the socket is the only lever. **What nearly cost the push was the other half: `ahead 1` is a lie until something fetches.** `origin/main` sat at `55189a7` while GitHub sat at `5b48f91`, so the real state was `ahead 1, behind 9` and `git push` would have been **rejected as a non-fast-forward** even from a box that holds a deploy key — the stale-ref trap the paragraph above names, arriving as a `push` rejection rather than as a wrong `ahead`. The order that works: `git fetch origin`, read `git status -sb`, `git rebase origin/main` if `behind` is non-zero, re-run `just check` **after** the rebase (upstream's nine commits touched the same `docs/follow-ups.md`, so a clean rebase still has to be re-linted rather than assumed), and only then push. **And the export is a person's credential, not the box's**: `just repo-status` still answers `services2 … origin=NO-CREDENTIAL`, because `~/.ssh/id_ed25519.pub` does not exist there — exactly the rule-33 gap the table calls *the **last** box that needs it*. A push made this way proves the socket diagnosis and nothing else; it does not retire the relay dance. Re-verify with: `ps -o comm= -p "$(basename "$SSH_AUTH_SOCK" | cut -d. -f3)"` (`GONE` means the inherited one), the `ssh-add -l` loop above (exactly one `ALIVE`), and `git status -sb` after a fetch (a non-zero `behind` means the push is a rejection waiting to happen, whatever `reaches` says).

## Nothing delegates now: every box builds for itself (2026-11-23)

From 2026-10-17 to 2026-11-23 aibox was the network's builder: `common/build-farm.nix` set `nix.distributedBuilds = true` on its clients, and nix 2.34 then *preferred* the external builder for every derivation, falling back to local only when no builder was available. Two lessons from that period are load-bearing and outlived it:

* **`--max-jobs 0` never enabled delegation; it removed the local fallback.** Delegation was `nix.buildMachines` **and** `nix.distributedBuilds` together (the module set the second because `nix-remote-build.nix` nulls `nix.settings.builders` without it, which is how `/etc/nix/machines` can be right and `--max-jobs 0` still fail with "local builds are disabled"). The only thing `0` did was turn "silently compiles here" into "fails loudly". That idiom is still the right way to ask the question — it is now a **bound** on two boxes rather than a prohibition on one, below.
* **The builder had to trust the client's ssh user, and the client had to let the builder substitute.** `require-sigs` made a daemon refuse to build input-addressed derivations for an untrusted user — 2026-10-11's `you are not privileged to build input-addressed derivations`, from the sops-secret derivations that are built *during evaluation* — and `builders-use-substitutes` (nix's default is `false`) decided whether a nixpkgs bump meant the client downloading every input and shipping it over the hop with the builder's job slots idle, which is what "the build farm is slow" measured as on 2026-10-25. Neither setting is in this tree now. `common/ssh-hop.nix`'s footer is the five-item list of what re-enabling delegation takes, and `git show 83b5ba3^:common/build-farm.nix` is that module's last day in the tree.

What ended it was arithmetic, not preference. The builder's 59 GiB was the engine's — strata had been un-parked there on 2026-10-28 while the module justifying the arrangement went on saying its RAM was free — so a build and a 33-39 GiB expert arena shared a 59 GiB box with 8.8 GiB of swap, on an iGPU whose every "VRAM" page is a page Linux may be moving. The engine died twice on 2026-11-21 (kernel OOM-killer, during a netboot squashfs build) and once on 2026-11-23 (its own watchdog, 844 MiB free, 2.2 GiB in swap). The receipts, the `/proc/vmstat` totals and the per-request driver-pause numbers are in `machines/aibox/STRATA.md`; the fix is `machines/aibox/configuration.nix` (the ceiling) and `machines/aibox/strata.nix` (the protection).

So the fleet's build capacity is now wherever you happen to be standing, and the two boxes that share themselves with something that must keep answering carry a declared ceiling:

| box | what a build may spend there | bounded because of |
|---|---|---|
| aibox | `max-jobs = 4`; `nix-daemon` 12 GiB `MemoryHigh` / 18 GiB `MemoryMax`; `MemoryMin = 40G` on `strata.service` | the Strata endpoint |
| gw | `max-jobs = 2`; `nix-daemon` 3 GiB `MemoryHigh` / 4.5 GiB `MemoryMax` | DNS, DHCP, RA and the front door, in 7 GiB |
| services1, services2, services3, services4 | nothing declared | their RAM is already theirs |

Type the fleet gate where the arithmetic works: **`just check-build` on aibox** — 59 GiB and 12 threads, against services1's 15 GiB, services2's ~1.5 GiB of headroom and a router that refuses it. It is slower there than it was with 12 unbounded jobs and no engine, and that is the trade that was chosen: the endpoint answers, the build queues. The escape hatch for a pass that genuinely needs the RAM is per-boot and visible, `sudo systemctl set-property nix-daemon.service MemoryMax=32G MemoryHigh=24G`, or `systemctl stop strata` for a browser link.

`just build-remote` went with the rest of it — `git show 83b5ba3:just/build.just` has the recipe, and item 4 above is the flag it existed to pass. What replaced it is *sharing*, not delegation, and it is the next section.

The build-user lesson is nothing to do with who compiles and still applies: `common/nixbld.nix`. And polling still beats waiting: **a build that quietly ran on the box you are standing on instead of the one you meant is one of the failure modes only polling catches**, which is what the next section's table is for.

## Sharing the store is not delegating: the cache hub, and aibox's parked-AI window (2026-11-29)

The section above is about who *compiles*. This one is about who already has the bytes, and it exists because of a measurement in `docs/building-rust-code.md`: a two-file change cost a 22-minute `just deploy services1` that built 1,364 derivations on a 4-core box, and roughly 19 minutes of that was work the network had already done — deleted here by the collector, or compiled over there by a different box. `keep-outputs` fixes the first half (`common/nix-gc.nix`); `common/build-cache.nix` is the second.

**The hub is aibox's store, spoken to over the LAN hop.** There is no cache daemon: `nix-serve`, `ncps`, `atticd` and `harmonia` all have NixOS modules in the pinned nixpkgs and **no package**, so a hub would have meant vendoring a service, a port, a database and a keypair, and `ssh://leigh-admin@<aibox>` needs none of that — `sshd` is already listening, the hop key is already on every box (rules 25 and 32), and the channel runs both ways. What sits on top of it:

| piece | what it does | where it lives |
|---|---|---|
| `post-build-hook` spool | every output the daemon builds is appended to `/var/lib/infra-build-cache/spool` — append-only, root's, never fails a build | `common/build-cache.nix` |
| `infra-cache-push.timer` | drains the spool into the hub's store, then GC-roots what landed, **as `leigh-admin`** (root's ssh has no identity on these boxes) | same module |
| `infra-cache-sweep.timer` (hub) | drops roots older than `infra.buildCache.retentionDays` (14) so published paths can be collected again | same module |
| `infra-cache-pull` + `common/pull-toplevel.sh` | the fetch: `just deploy` asks the hub for the target's own new toplevel *before* it switches, so the switch substitutes | the module, and `just/deploy.just` |
| `nix.settings.substituters` | the transparent half: the hub is a substituter, so any missing path anywhere is looked up there before it is compiled | same module (`asSubstituter`) |
| `just cache-warm [machine\|all]` | builds a machine's toplevel **on the hub** with the AI parked, so the next deploy to that machine is a download | `just/cache.just` |
| `just why-rebuild [machine] [since]` | answers "why did that switch take 20 minutes" from the store DB, including the **rebuilt-not-new** count the GC fix is measured by | `just/cache.just`, `common/why-rebuild.sh` |

Two settings make any of this legal, and they are the part to understand rather than copy. **An unsigned path cannot be added to a store in either direction, not even by root**: every first probe — push *and* pull, the pull run under `sudo` — died with `cannot add path '…' because it lacks a signature by a trusted key`, because `require-sigs` checks the *path*, not the caller. So `trusted-users` is not the lever and the fleet signs instead: the secret half of a keypair is the sops secret `fleet-cache-key` (`secrets/fleet-cache.yaml`, a file of its own so adding it dirties nobody else's unit), handed to the daemon as `secret-key-files` on every box that publishes, with the public half a literal in the module (`trustedPublicKeys`) and therefore in `trusted-public-keys` everywhere. The module **asserts that `require-sigs` is not false**, because "turn off the check" is the tempting wrong fix on the day a copy fails, and the difference between a cache and an open write-port on every store on the network is exactly that flag.

The second: a substituter is contacted by the **daemon**, as root, and `common/ssh-hop.nix` writes `IdentityFile ~/.ssh/agent-hop-key` — where `~` for the daemon is `/root`, and `/root/.ssh/agent-hop-key` does not exist. Measured the hard way on the first warm: the operator's fetch from the hub worked, and twenty root-initiated copies inside one `nixos-rebuild` each died with `Too many authentication failures`, so the box silently built everything itself — a cache that is *almost* reachable is invisible, because a failed substitution is not an error. And the obvious lever is gone: **nix 2.35 ignores `NIX_SSHOPTS`** — the string appears in none of the package's binaries or libraries, and a fake `ssh` on `PATH` proved what the daemon execs is `ssh leigh-admin@<hub> -x -oPermitLocalCommand=yes -oLocalCommand=echo started -- nix-store --serve --write`, no identity options whatsoever. So the identity has exactly one possible home, the system client config: `ssh-hop.nix` gained a `Match user root host <the fleet's addresses>` block naming `/home/leigh-admin/.ssh/agent-hop-key` absolutely. `Match`, and not an absolute path in the `hosts` stanza above it, because `hosts` is keyed by host pattern and cannot name a user — the standing objection in `docs/follow-ups.md` is that an absolute identity in front of *every* account on those addresses puts `IdentitiesOnly` on accounts that have never been checked (the NAS's included), and `Match user root` is the same fix without that blast radius: root is the account `nix-daemon` runs as, and nothing else. `IdentityFile` accumulates across matching blocks, so the nonexistent `/root/…` entry is simply skipped. Nothing in the tree can assert any of this, so it has a read-back: `sudo ssh -G <hub> | grep -iE 'identities|identitiesonly'`, and then `just why-rebuild`, whose `copied in` line is the only end-to-end proof a cache is actually being used. (The right shape, and where this goes next: a store-transport keypair per purpose — secret in sops, public authorised — instead of root borrowing the operator's key, which is rule 33's argument applied to a machine.)

**`just cache-warm` is the only thing in the tree that makes aibox build for another machine, and it is typed by a human, by name.** It is not delegation in rule 22's sense — nothing routes a switch's build elsewhere, no `buildMachines`, no `distributedBuilds`, and a box that cannot reach the hub builds exactly what it always built. It is "someone asked the biggest box to warm the cache".

And because the biggest box's RAM belongs to the Strata engine (`machines/aibox/STRATA.md`; the arithmetic that ended the old build farm is above), warming has a park button: `machines/aibox/offload.nix`, `infra-offload-run <script>`, stops `infra.offload.aiUnits`, raises `nix-daemon`'s `MemoryHigh`/`MemoryMax` for the duration, runs the build as the operator, and **reverses all of it on `EXIT`** — with `infra-ai-resume-watch.timer` restarting the units if the pause flag is missing or older than `infra.offload.staleAfterHours`, which is what makes `kill -9`-ing a warm an annoyance rather than an outage. `just ai-pause` / `just ai-resume` are the manual halves, and a manual pause is a pause with an expiry. Note what is *not* in there: no systemd slice, because this nixpkgs has no `slice` option on a service unit — `systemd.services.<name>.slice` does not exist, `unitConfig.Slice` would write a key `[Unit]` ignores, and the module's header has the evaluation and the `systemd-types.nix` composition that proves it.

The router is a reader, not a writer: `machines/gw/default.nix` sets `infra.buildCache.push = false`, so gw fetches from the hub and runs no upload timer, which keeps rule 22's other half true — the box that answers DNS for the network is not the box saturating its own uplink.

## The router builds for itself, bounded

gw is a router, not a build host: 4 cores, 7 GiB, and it answers DNS and DHCP for every VLAN. Until 2026-10-21 it compiled here **unbounded**; from then until 2026-11-23 it compiled **nowhere** (it delegated to aibox and held `nix.settings.max-jobs = 0`, so there was no fallback to fall back to); since 2026-11-23 it compiles **here, capped** — `nix.settings.max-jobs = 2` (not the deprecated `nix.maxJobs` alias; the setting is load-bearing, so it must not become a hard error the day nixpkgs deletes the alias) and `nix-daemon.service` at `MemoryHigh = 3G` / `MemoryMax = 4500M`, because builds are children of the daemon and that cgroup is where a runaway `rustc` lands. Check both after a switch with `nix config show | grep max-jobs` and `systemctl show nix-daemon -p MemoryHigh -p MemoryMax --value`; `/etc/nix/machines` is declaratively empty, so its being absent is now the correct reading. GC stays off on this box (`infra.nixGc.enable = false`) — a router that walks and rewrites its own store on a timer is an unasked-for second opinion about the rollback profile.

One thing to know when a renamed option complains: the warning names the file NixOS thinks defined it — `The option \`nix.maxJobs\` … defined in \`/nix/store/…-source/flake.nix\`` — and **`flake.nix` is where the module list lives, not where the option is set.** The real definition is whichever machine module the evaluation was for (`machines/gw/default.nix`, in this case). `/nix/store/…-source/` **is** this repo, at the commit you ran, so the tail of the path is the file to edit and the head of it means nothing; chasing `flake.nix` costs a read of 400 lines that do not mention the option.

So the accident is gone and the rule is not: **evaluation is still paid on the router**, and so is now, deliberately and in a capped cgroup, a bounded compile. Keeping "evaluates" and "builds" apart still matters, because `just check` here is eval-only on purpose.

**`nix develop` used to be a build.** The one devShell `flake.nix` had depended on `CRANE.wasmBindgenCli`, the pinned wasm-bindgen CLI, which is compiled from source with cargo, so entering the shell on a box that had never built an SPA compiled Rust there. On **2026-10-21** a `just check` on gw did exactly that: `check` ended with `just fmt-check`, `fmt-check` ran `nix develop`, and four `rustc` processes appeared on the gateway. Nothing was wrong with the checks — the formatter was reaching for a Rust toolchain to run a Haskell binary.

Two fixes, in the justfile and in `flake.nix`. The formatter moved to `nix fmt`, and the toolchain was split: `devShells.default` is cargo/rustc/clippy/lld/just/git/jq/alejandra/ node and **builds nothing** (all of it is substituted, including the Rust toolchain), and `devShells.wasm` adds the compiled `wasm-bindgen-cli` on top — which is why the SPA recipes ask for `nix develop .#wasm` by name rather than inheriting it by accident.

The split is now explicit:

| Safe on gw (eval/format only) | Refused on gw by `_build-host-guard` |
| --- | --- |
| `just check` (`nix flake check --no-build`, `nix eval`, `nix fmt -- --check`) | `just test`, `just clippy` (cargo, over the workspace) |
| `just fmt` (`nix fmt`, formatter from the flake's pinned nixpkgs) | `just check-build` (builds all five toplevels) |
| reading rendered files, `nixos-rebuild dry-run`, `just switch` / `just deploy <box>` (the box evaluates, activates, confirms — and compiles its own crate, 2 jobs, capped) | `just build-frontend`, `just filestore-dev`, `just filestore-test`, `just switch-gui-test` |

**Deploying a box is not on the refusal list, and that is the shape of the fleet now:** `just switch` deploys the machine it runs on, `just deploy <machine>` sshs there and does the same thing, and in both cases the evaluation and — since 2026-11-23, bounded — the compilation are the target's. That is what replaced the old `just switch-gw`-from-services1 push path, which made one box the deploy host for another (see `machines/gw/README.md`, "How this box is deployed"). That path is not merely unfashionable: pushing a closure *to* gw needs a `trusted-users` grant this box no longer has anywhere (`machines/gw/configuration.nix`, and item 2 above).

`just fmt`/`fmt-check` used to run `nix develop` for alejandra. They now use `nix fmt`, which takes the formatter from the flake's `formatter` output — a substitutable nixpkgs package, so a *format* check can never be the reason a box compiles anything. `just check` also now passes `--no-build` to `nix flake check` (plain `flake check` builds the `checks` output, if there is one).

Build on **aibox** (the biggest box, and where the gate is typed) or services1. The guard is a belt and braces, not a substitute for knowing which recipe you are running: it only checks `hostname = gw`, and `INFRA_ALLOW_BUILD_ON_ROUTER=1` deliberately overrides it. If rustc ever appears on the router again, `pgrep -a rustc` then `ps -eo pid,args | grep -E 'cargo|wasm-bindgen'` names the derivation; kill the build, and check whether the client was `nix develop` (this rule) or a plain `nix build` — the second means either a client passed `--option max-jobs N` (deliberate) or the cap has been moved under: `nix config show | grep max-jobs` should say **2** on gw and **4** on aibox, `systemctl show nix-daemon -p MemoryMax --value` should say the box's ceiling, and `/etc/nix/machines` should be empty on every box.

`build-users-group` is not a permissions group, it is the **pool of UIDs nix runs builds as**: nix takes a member for each build and, before and after that build, runs `setuid(uid); kill(-1, SIGKILL)` (`killUser()`) to sweep the build's leftovers. A real account in that group loses every process it owns to every build on the machine. **Never put a real account in `nixbld`** — `common/nixbld.nix` fails the eval if the config asks for it, and `nixbld-guard.timer` undoes an imperative `usermod -aG nixbld` / `gpasswd -a` within fifteen minutes and writes the reason to the journal (`journalctl -u nixbld-guard` is the first thing to read if a session ever dies during a build). The mechanism, with nix 2.34 source references, is the header of `common/nixbld.nix`; the 2026-10-11 post-mortem itself is in git history.

## After a GC, `nix flake check --no-build` fails one build-time secret at a time

Measured 2026-11-17 on services1, mid-session, with nothing changed in the tree:

```
error: path '/nix/store/64br6cr…-sops-secret-pg_pass.drv' is not valid
```

The trigger is the mechanism this doc already warns about from the other direction: a build-time secret (`config.sopsSecretText`, the names in `infra.buildTimeSecrets`) is **read at evaluation**, so realising it is not something `--no-build` will do. Normally the path is already in the local store because the last deploy or check built it, and nothing looks like a build. A GC that prunes those outputs turns `just check` red on an otherwise unmodified tree — and it comes out **one name at a time**, because evaluation stops at the first one: `pg_pass`, then `grafana_secret_key`, then whoever is next.

**A GC run for *disk* is a direct trigger, not just a pruning timer.** Measured 2026-12-03 while repairing this box's root (786 MB free → 59 GB): the documented repair in `docs/follow-ups.md` is `sudo nix store gc` with no generation deletion, and that deleted an unrooted `-sops-secret-pg_pass.drv` in the same sweep, so `just check` died on the very next command. The two items are one sequence, so run the loop below as part of the GC rather than discovering it afterwards.

Two things make this cheap rather than an afternoon:

- **It is a copy, not a rebuild.** The delegate builder still has every one of these paths, so realising them is a `nix copy` back: `copying path '…-sops-secret-pg_pass' from 'ssh://leigh-admin@10.3.1.32'`. The store on services1 had lost them; aibox had not.
- **One command does them all, instead of chasing the names.** Evaluating each machine's toplevel derivation path forces every eval-time read in that config, with no build restriction on those forced paths:

  ```bash
  for m in services1 services2 services3 services4 aibox gw; do
      nix eval ".#nixosConfigurations.$m.config.system.build.toplevel.drvPath" --raw
  done
  ```

  That finishes in tens of seconds (evaluation is warm, the secrets substitute) and `just check` is green again.

**Do not respond by "fixing" the sops evaluation.** `nix flake check --no-build` failing on this is the mechanism working as designed and as documented (`common/sops.nix` decrypts each name into its own fixed-output derivation, keyed on the whole `secrets.yaml`, and every unit that embeds one reads the result at eval time). The check is refusing to build a secret, which is exactly the behaviour rule 9 wants; what was missing was the store entry, not a guard. And as always with this command, verify against clean HEAD (`git stash -u`) before believing your own change caused it — the failure looks like a config error and is a store state.
