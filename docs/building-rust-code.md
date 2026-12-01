# Building Rust code here — crane, the workspace, and the wasm SPAs

Moved out of `AGENTS.md` on 2026-10-14. `AGENTS.md` keeps the rules (Rust for new programs; shared code goes in `crates/common-rs/`; `just test` / `just clippy` / `just build-frontend` are the entry points; never "fix" the wasm-bindgen pin by moving either side). This file is how the build actually works and why it is shaped like this — read it when you change `common/crane.nix`, a `Cargo.toml`, a `build.rs`, or a flake output that builds a crate.

## Why crane, not `buildRustPackage`

The crates are packaged through **crane** (`github:ipetkov/crane`, shared helper in `common/crane.nix`) rather than `pkgs.rustPlatform.buildRustPackage`, so the dependency tree is compiled once into a cached derivation and a source-only edit recompiles just the crate: measured on filestore, **~4 min cold vs ~50 s** for a one-line change. `crane` reaches modules through the flake's `specialArgs` as `CRANE` — modules never re-import it.

Call style is `CRANE.crate { pname; version; member; sharedCrates; }` — one workspace member, built with `cargo build -p <pname>`. `crane` takes `cargoLock` as a **path**, not nixpkgs' `cargoLock.lockFile` attrset, and vendors the crates itself, so there is no `cargoDeps` hash to maintain.

One crate is not built this way: `crates/whisper-ws/`, which is not a workspace member and is packaged by its own `package.nix`. See [the fifth non-member](#the-fifth-non-member-crateswhisper-ws) at the end.

## One workspace, one dependency derivation

Because `crates/` is one cargo workspace (`crates/Cargo.toml`) there is **one dependency derivation for the whole fleet** (`CRANE.workspaceArtifacts`). That is the main win: before the workspace, filestore, gocardless-dashboard, frigate-monitor and switch-gui each compiled their own copy of reqwest, because each had its own lock file and so its own vendor dir.

Two things keep the *per-crate* build times anyway:

- **The source tree is the workspace with stub sources everywhere except the member being built** (`memberSrc`, built from `craneLib.mkDummySrc`). Cargo cannot build one member without loading every member's manifest — and it refuses a manifest whose declared targets are missing — so the tree has to carry the whole workspace. Stubs are what stop that meaning every `.rs` edit rebuilds all the programs: cargo sees the other members' manifests and no code.
- **The lock file reaches crane through `CRANE.lockFile`** (a `writeText` keyed on its **contents**), so the vendor derivation is keyed on dependencies rather than on the source tree. Changing a dependency anywhere invalidates the shared dep build for everyone — the price of a workspace, and the same price cargo charges locally.
- **Adding a workspace member pays that same price, and no dependency moved** (measured 2026-11-28, landing `crates/llm-hub` + `crates/common-rs/llm`). A new member adds a `[[package]]` block to `crates/Cargo.lock` and nothing else — the diff was **18 added lines, zero dependency versions changed** — and that is enough to move the shared derivation's path: `nix build` of the two affected packages then ran **410 derivations in ≈11 min** on services1 (two of which were the small crates themselves; the rest were `crates-workspace-deps` recompiling the whole release-mode dependency tree, `ravif`/`rav1e` included, at `max-jobs = 4` and a load average of 17). It is paid **once per box**, because it is one derivation for the fleet — so the cost lands on every box's first switch after the lock change, and there is no box to push it to (rule 22: nothing delegates, and a `--target-host` push needs daemon trust nobody grants any more). The cheap ordering is therefore: **land the lock change, then let the next routine change ride along with it** rather than booking a switch for the lock alone. Re-verify with `nix build --no-link --print-out-paths .#nixosConfigurations.services1.config.infra.llmHub.package 2>&1 | grep -c "^building "` on a box that has not seen the lock — `0` means your store already paid it.

`sharedCrates = ["<name>"]` names the `crates/common-rs/<name>` crates the member reads: they are already in the tree as stubs (enough for cargo to *resolve* them) and this swaps in the real code. **A crate that reads none must pass none** — listing one it does not depend on makes its source an input of the build, so editing it triggers a rebuild that changes nothing. `dto`-style crates that live inside the app's own tree need no entry.

A `preBuild` that points `build.rs` at a wasm bundle is *not* an input to the shared dependency derivation (the hooks are never passed to `buildDepsOnly`), so a SPA-only change still does not rebuild a binary's deps. Pass `cargoArtifacts` only to override the shared derivation deliberately.

**Known open hardening item:** `common/crane.nix` filters the four SPA directories out of `workspaceSrc` and nothing else, and `lib.cleanSourceFilter` does not read `.gitignore` — so an evaluation that reaches `crates/` as a *path literal* copies `crates/target/` (3.1 GB) into the store. See the path-literal rule in `docs/nix-dev-workflow.md` and the item in `docs/follow-ups.md`.

### Adding a workspace member changes `Cargo.lock`, and that invalidates the shared dep build

Measured 2026-11-28, landing `crates/llm-hub` and the shared reader `crates/common-rs/llm`. A new member adds a `[[package]]` block to `crates/Cargo.lock` and nothing else — the whole diff was **18 added lines, zero dependency versions touched** — and because `CRANE.lockFile` is keyed on the lock's **contents**, that is enough to move the shared derivation's path. Building the two affected packages on services1 then ran **410 derivations in ≈12 min** at `max-jobs = 4` (load average 17): two small crates, and the rest `crates-workspace-deps` recompiling the whole release-mode dependency tree, `ravif`/`rav1e` included.

And it is not only the native crates: `nixos-rebuild build --flake .#services1` after the same change ran **414 derivations in ≈18 min** on the same box, including the five `*-web-deps` derivations — an SPA's dependency tree is the workspace-wide one too (`common/crane.nix`, "`spaApp`… the dependency derivation is the workspace-wide one"), so a lock change cascades into the wasm bundles as well.

Two consequences worth ordering deploys around:

* It is **once per box**. The derivation is shared, so a box that has built the new lock is cheap forever after — but nothing here shares a store (rule 22: no delegated builds, no `--target-host` push, and the only substituter is `cache.nixos.org`), so "once" happens on five machines. Land a lock change with something that needs switching anyway rather than booking a switch for the lock alone.
* It is **not** the same cost as a `.rs` edit, and the difference is the whole point of the stub sources above. If a one-file change starts recompiling dependencies, something has made the lock or a manifest an input of a build that should not have read it.

**Corrected 2026-11-29: "once per box" is once per garbage-collection.** The box that had already paid this bill rebuilt the whole 196 MB dependency layer anyway, eight hours later and for an unrelated two-file change, because the nightly GC had deleted it (`keep-outputs = false` deletes build-only outputs). The whole story, with the numbers, is [What a deploy actually spends its time on](#what-a-deploy-actually-spends-its-time-on-measured-2026-11-29).

Re-verify with: `nix build --no-link --print-out-paths .#nixosConfigurations.services1.config.infra.llmHub.package 2>&1 | grep -c "^building "` — a store that has already seen this lock answers `0`.

### Never splice a subpath of a source root: `${workspaceRoot}/x` drags the whole tree in

`cp -a \${workspaceRoot}/common-rs/json` reads like a copy of one directory, and it is one — but the *splice* makes the **whole `crates/` tree an input** of the derivation, because that is how Nix resolves `<source path>/subdir`. So every crate's `-src` derivation depended on every other crate's code, and the per-member stub tree that `memberSrc` exists to build was inert. Measured on services1, 2026-11-16, one **comment line** added to `crates/slack-agent/src/agent.rs`:

| | before | after |
| --- | --- | --- |
| derivations built by `nix build` of services1's toplevel | **40** | **8** |
| native crates recompiled | all 9 | 1 (`slack-agent`) |
| wasm bundles rebuilt | 2 | 0 |
| wall clock | 102 s | 41 s |

The fix is `subSource` in `common/crane.nix`: filter to the subtree first, then splice *that*, so the input moves only when that crate moves. `lib.cleanSourceWith` keeps the tree rooted at `crates/`, so callers reach through it (`\${subSource "common-rs/json"}/common-rs/json`), and `withSharedCrates`/`wasmSpa` grew a `srcRoot` for the same reason.

**Half of this is now Nix's problem, solved. 2026-11-29:** the `extraSources`/`localCrates` splice (`workspaceRoot + "/<app>/dto"`) — the one form this section is literally about — was measured today and is **fine-grained**: the inputs are `/nix/store/…-dto` paths of 36 K and 24 K holding `Cargo.toml` and `src` and nothing else. So whatever Nix (2.35) does with `<path>/subdir` today, it no longer drags the parent in, and `subSource` is no longer needed *for that case*. Do not re-chase it. What it **is** still needed for is the filter's own predicate, which over-keeps — see [the same section's second finding](#what-a-deploy-actually-spends-its-time-on-measured-2026-11-29).

The same day, `mkDummySrc` was found to be fed `workspaceSrc` (everything) rather than a manifest-only tree — so the stub tree moved on any `.rs` edit too, which is precisely what this file's own comment claimed was impossible. `workspaceManifests` is the fix, and it is the second instance of a pattern worth naming: **a comment describing an invalidation boundary is not an invalidation boundary.** `nix flake check` cannot see any of this; the only test is `grep -c "^building " <build log>` on a change that touches one file. Do that once after touching `common/crane.nix` — the numbers above are reproducible in two minutes, and a fix that silently regrows the rebuild cost is invisible until someone adds the tenth crate.

(Re-verify with: add a comment line to any one crate, `nix build --no-link .#nixosConfigurations.services1.config.system.build.toplevel`, and count `^building ` lines and `Compiling` lines per crate. Expect ~8 derivations and exactly one crate compiling.)

### `sharedCrates` is transitive, and only the Nix build checks it

`CRANE.crate` builds one member from a tree where every `common-rs/` crate the member does not name in `sharedCrates` is present as crane's **manifest-only stub** — that is what keeps a `.rs` edit from rebuilding every program (§above). So the list is not documentation, it is a correctness input, and it has to include the crates your crate reaches *through* another shared crate:

- 2026-11-16, `slack-agent`: it depends on `common-mcp`, and `common-mcp`'s client calls `common_http::post_json`. `sharedCrates = [ json mcp service ]` — no `http`.
- `cargo build` and `just test`: **green**, because in the real workspace every path dependency resolves to real code.
- `nix build .#nixosConfigurations.services1.config.system.build.toplevel`: `error[E0425]: cannot find function post_json in crate common_http`, with the error attributed to `common-rs/mcp/src/lib.rs` — a file in a crate that was *correctly* listed.

So **`just check-build` is the gate for adding a shared crate**, not `just test`, and the comment in `machines/services1/services/slack-agent.nix` now says so where the list is. Deriving the list from the members' `[dependencies]` `path = "../common-rs/X"` tables (transitively, with `builtins.fromTOML`) is open in `docs/follow-ups.md`; until it is done, read the list as "what my crate's transitive Rust closure touches".

## What a deploy actually spends its time on (measured 2026-11-29)

A `just deploy services1` that changed **two `.rs` files and one Nix module** took **22 minutes** on services1 (4 cores, 15 GiB, `max-jobs = 4`) and built **1,364 derivations locally**. `docs/building-rust-code.md`'s own re-verify recipe above predicts that a one-file change should build **~8 derivations and recompile one crate**. It built 1,364, so the invalidation boundaries in this file had regressed — and one of the two causes is not in `common/crane.nix` at all. This section is the measurement, because every number in it was extracted with five commands that work on any box, listed at the end.

The build log has no timestamps, so the store DB is the instrument: every store path carries `registrationTime` and `deriver`, and a path whose **deriver is older than its output** was not new work — it was work the box had already done and lost. Phases, read straight off the DB:

| wall | what was built | why it was built |
| --- | --- | --- |
| 12:02–12:04 | 1,028 `cargo-package-*`/`cargo-src-*` + 3 `vendor-cargo-deps` + 3 `vendor-registry` | **the GC deleted them at 03:15.** Every deriver was already in the store from 2026-11-15 |
| 12:02–12:03 | **14 `-src` trees: 11 of the 11 native crates, plus 3 `*-web-src`** | `subSource` over-keeps siblings — see finding 2. The edit was to `common-rs/oidc` and `filestore` |
| 12:04–12:17 | the dependency layer: `crates-workspace-deps` **196 MB** + `gocardless-dashboard-web-deps`/`switch-gui-web-deps`/`filestore-web-deps` **107 MB each** | **the GC deleted all four.** Their drvs were registered 2026-11-15 and 2026-11-28 — unchanged by this deploy. ~13 min of the 22 |
| 12:11–12:17 | 3 wasm bundles | the `*-web-src` trees above re-keyed (finding 2 again) |
| 12:18–12:23 | 10 native binaries | **3 were wanted** (`filestore`, `gocardless-dashboard`, `switch-gui` — they read `common-oidc`); 7 were not |

### Finding 1 — the nightly GC throws away the entire dependency layer, so "once per box" is "once per night"

`common/nix-gc.nix` sets `nix.gc.automatic = true` and `nix.gc.options = "--delete-older-than 30d"`, and nothing sets `nix.settings.keep-outputs`, which is **`false`** (confirmed with `nix config show`). That is the documented default whose whole meaning is *keep the outputs of runtime dependencies, not the outputs of build-time ones* — and a crane `cargoArtifacts` derivation is by definition build-time only. So it is unreachable, and the GC takes it. The 03:15 run this morning logged `1309 store paths deleted, 3.6 GiB freed`, and the deleted list contains `crates-workspace-deps-0.1.0`, all three `*-web-deps-0.1.0`, three `vendor-cargo-deps` and 1,028 vendored-crate paths.

The same question, asked **without deleting anything**, is the useful one — a read-only dry run of what the collector considers garbage today:

| `keep-outputs` | paths marked dead | of which dependency-layer |
| --- | --- | --- |
| `false` (today) | 1,396 | **1,046** |
| `true` | 28 | **0** |

So the fix is one line — `nix.settings.keep-outputs = true` in `common/nix-gc.nix`, or the equivalent `--keep-outputs` in `nix.gc.options` — and it removes roughly **16 of the 22 minutes** from any deploy that follows a collection, on every box, with no rebuild triggered by the change itself (it changes what survives, not what is built). The cost is disk: those artifacts stop being collected, so the store stops shrinking on its own — services1 had 61 G free, and the dependency layer is about 1 GB per box (narSize), with the vendored sources on top. That trade is the one to decide consciously; `nix.optimise` already hard-links the duplicates (21 GiB saved on services1 today, from 1,028 near-identical crate copies).

**Shipped 2026-11-29** as `nix.settings.keep-outputs = lib.mkDefault true` inside `common/nix-gc.nix`, so it is on wherever the fleet's GC module is on and `mkDefault` leaves a box free to say otherwise. Nothing about it changes a derivation, so no box rebuilt to get it.

### Finding 2 — `subSource` keeps its target's *siblings*, so one shared crate is every shared crate

The predicate in `common/crane.nix` has to keep every ancestor of the requested subpath (pruning a directory prunes its contents), and it does that with `hasPrefix (prefix + "/") r` — which keeps **everything under the parent directory**, not just the ancestor entries. Four independent confirmations, cheapest first:

* **Pure evaluation, no builds** — replicate the predicate and ask what survives under `common-rs/` for `subSource "common-rs/oidc"`: **12 of 12 entries** (`.gitignore`, `build-spa`, `http`, `json`, `llm`, `mcp`, `oidc`, `pg`, `preview`, `service`, `ui`, `web`).
* **The live store** — `/nix/store/…-slack-agent-src/common-rs/` holds all 11 crates, and `machines/services1/services/slack-agent.nix` declares `sharedCrates = [ json web … ]`. Every crate that names *any* shared crate therefore has the *whole* `common-rs/` directory as a build input, under one shared store path that moves whenever any of the 11 changes.
* **The drv, directly** — `switch-gui-web-src`'s `inputSrcs` contain `…-common-rs-ui` (`subSource`'s name is `rel` with `/`→`-`, so the name says which crate was asked for; the path is the whole directory).
* **The build log** — 11 of 11 `-src` trees rebuilt for this two-file change, which is the table above.

The SPA case is the same clause, and it needs stating carefully, because the naive version of the claim is false. `spaApp` passes `src = subSource "${name}/frontend"`, so `rel = "filestore/frontend"` and `prefix = "filestore"` — and everything under `crates/filestore/` survives the filter. Measured, three layers deep:

* the **filtered path** `…-switch-gui-frontend` contains `build.rs Cargo.toml dto frontend README.md src tests` — the native crate's `src/main.rs` is in there (`YES`);
* the **assembled** tree `…-filestore-web-src` contains `build.sh Cargo.lock Cargo.toml common-rs index.html src`, and its `src/` is exactly the frontend's eleven files (`api.rs … ui.rs`) — **no native code**. So the copy does the right thing; the *input it copies from* is too wide;
* and that is enough, because `…-filestore-web-src` is a `runCommand` whose input is the wide path — so a backend edit re-keys the SPA's source, which re-keys the wasm bundle, which re-keys the binary that embeds it via `preBuild`.

That is why a backend-only edit rebuilds a wasm bundle on this fleet, and it is the same shape as the shared-crate case: the invalidation boundary is the **input set**, not the file list in the output. `workspaceManifests`/`memberSrc` were built to narrow exactly this, and the filter reintroduces it one clause deep. The one-line correction is to keep `rel`'s ancestors without keeping its siblings:

```nix
# common/crane.nix, `subSource`'s filter — ancestors only, no siblings
|| (prefix != "." && r == prefix)          # was: r == prefix || lib.hasPrefix (prefix + "/") r
```

Expect the same before/after as 2026-11-16 got: 11 `-src` trees → 1, and the wasm bundle untouched by a backend edit. **This re-keys every `-src`, every crate and every bundle exactly once**, so it costs one full rebuild per box: land it next to something else, and prove it with `grep -c "^building "` on a one-comment change afterwards (the number to beat is the 1,364 above; the number to expect is single digits).

**Shipped 2026-11-29**, with the corrected predicate and a note in `common/crane.nix` naming this section as its evidence. The re-key is real and is the reason `just cache-warm` exists: warm the hub once and the five boxes stop each paying for the same re-key.

**One tool trap for anyone re-measuring this:** store path *mtimes* are normalised, so `ls -t /nix/store/*-name` does **not** order copies by when they were built — it silently returns an arbitrary (often stale) one. Two claims in an earlier draft of this section came from exactly that and are corrected above; order by `registrationTime` from `nix path-info --json`, and resolve the copy a build actually used by reading `env.src` out of its drv.

### What this was NOT (measured, so nobody re-audits it)

* **Not the vendor keying.** `vendorDirFor`'s `src = workspaceSrc` looks like the bug the 2026-11-16 section describes, and it is not: four different `crates-workspace-deps` drvs registered across 2026-11-16 → 2026-11-28 all name the **same** `…-vendor-cargo-deps` path, and their `src` differs only because they are different *dummy* trees. With `cargoLockContents` stated, crane vendors from the lock; the 1,028 vendor rebuilds this morning were GC loss, not keying.
* **Not `workspaceArtifacts` reading `.rs` files.** The 196 MB dependency layer was rebuilt by the drv registered **2026-11-28 19:52** — before this change — so this deploy's evaluation produced a *cache hit on the derivation* and rebuilt only the missing output. The header's claim that "no `.rs` edit reaches it" is true, verified the only way it can be.
* **Not the `dto`/`extraSources` splice** — see the correction in "Never splice a subpath" above.

### The verbs

`just why-rebuild [machine] [since]` is the front door for the first three blocks below; they are kept here because they are the receipts, and because the wrapper is one `jq` over the same two commands. The fourth is only ever typed by hand.

```bash
# What was built when, from the store DB (the build log has no timestamps). B=built here, S=copied in.
sudo nix path-info --all --json | jq -r 'to_entries[]
  | select(.value.registrationTime >= <epoch-from> and .value.registrationTime < <epoch-to>)
  | [(.value.registrationTime|strftime("%H:%M")), (if .value.deriver != null then "B" else "S" end),
     (.value.narSize // 0), .key] | @tsv' | sort

# New work, or work already done and thrown away? An output older-than-or-equal to its deriver is
# new work; a deriver from last week under an output from today is a GC victim.
sudo -n nix path-info --json "$out" | jq -r '.[].deriver' \
  | xargs sudo -n nix path-info --json | jq -r '.[].registrationTime | strftime("drv %m-%d %H:%M")'

# What the collector is about to delete (read-only!), and what keep-outputs would save
sudo nix-store --gc --print-dead | grep -cE 'cargo-|-deps|vendor-'
sudo nix-store --option keep-outputs true --gc --print-dead | grep -cE 'cargo-|-deps|vendor-'

# Which input actually moved between two revisions of the same derivation
sudo nix derivation show "$drvA" | jq -r '.derivations[].inputs.srcs[]' | sort > a
sudo nix derivation show "$drvB" | jq -r '.derivations[].inputs.srcs[]' | sort > b; diff a b
```

Three tool traps, each of which cost a command today: `nix path-info` has **no `--deriver`** flag (read `.deriver` out of `--json`); `.drv` files on disk are **ATerm, not JSON** (`Derive([("out"…`), so `jq` on the file fails — go through `nix derivation show`; and that command's output is `{"derivations":{"<name>":…}}`, so the filter is `.derivations[]`, not `.[]` — `.[]` on it yields a parse error or `null` and looks like an empty derivation. `nix derivation show --json` is not a flag on 2.35.

### What shipped (2026-11-29), and what is still open

1. `keep-outputs` — **shipped**, `common/nix-gc.nix`. **Measured, one line, ~16 min.**
2. The `subSource` clause — **shipped**, `common/crane.nix`. **Measured, one line, ~3–4 min plus every wasm bundle that a backend edit currently rebuilds.** Re-keys everything once.
3. **Sharing the network's builds** — **shipped** as `common/build-cache.nix`: an SSH store on aibox as the hub, a `post-build-hook` spool plus a 15-minute push timer on every client, and a fetch of the machine's own new toplevel from the hub before `just deploy` switches it. Rule 22 is unchanged by this: nothing *delegates*, every byte that moves is a store copy, and the box that asked for a path is the box that builds it if the hub does not have it. `docs/nix-dev-workflow.md`, "Sharing the store is not delegating", owns how it works and what its two failure modes are.

   The reason it is SSH and not a cache daemon is a measurement, not a preference: `nix-serve`, `ncps`, `services.atticd` and `harmonia` are **not in the pinned nixpkgs** (the NixOS modules exist, the packages do not), so a hub would have been a hand-built daemon. `ssh://` needs no service — `sshd` is already running — and one thing it needs instead is worth knowing before anyone reads a copy failure as a network failure: **`require-sigs` refuses unsigned paths from an untrusted user**, so a *push* to the hub requires the hub to list the pushing user in `nix.settings.trusted-users`, which `common/build-cache.nix` does on the hub only. A *pull* needs nothing, since the paths the hub publishes are locally-built (daemon-signed) or nixpkgs-signed.

4. **Un-measured, needs an A/B before believing it:** every SPA manifest carries `[profile.release] lto = true, codegen-units = 1`, and cargo profiles apply to the *dependency* units too — `codegen-units` is overridable per package (`lto`, `panic` and `rpath` are not), so `[profile.release.package."*"] codegen-units = 16` should hand parallelism back to the 107 MB wasm dependency builds without touching the shipped bundle's LTO or size. And `max-jobs = 4` on a 4-core box lets four cargos each spawn four `rustc` plus a fat-LTO link — today's load average peaked at 25 on 4 cores, which is a memory-pressure story on 15 GiB as much as a speed one.
5. `just why-rebuild` — **shipped**, and the analysis lives in `common/why-rebuild.sh` so it can be read and run by hand. It answers the question from the store DB (registration times and derivers), prints the **rebuilt-not-new** count — outputs registered in the window whose `.drv` was already in the store for over an hour, which is finding 1's signature — and finishes with the read-only `--gc --print-dead` comparison, so a box that has not received `keep-outputs` yet says so in its own numbers.
6. **aibox, on purpose, when someone asks** — `machines/aibox/offload.nix` gives the box a way to be the biggest machine in the network without being the one that runs an engine and a `rustc` at the same time: `infra-offload-run` parks `infra.offload.aiUnits`, raises `nix-daemon`'s memory ceiling for the duration, builds, and reverses all of it on `EXIT`, with a timer that restarts the AI workload if the pause was ever left behind by a `kill -9`. It is reached only by `just cache-warm` and `just offload-build`, both named by a human. There is **no systemd slice in it**, because this nixpkgs has no `slice` option on a service unit — the fact and its evidence are in the module's header, and the trap (`unitConfig.Slice` = dead config in `[Unit]`) is rule 12's.

### After, measured the same way (2026-11-29)

The change was two lines of comment in `crates/filestore/src/main.rs`, and the same question — what did a deploy build locally? — now answers **7**, where the deploy quoted at the top of this section answered 1,364: `filestore-0.1.0`, `unit-filestore.service`, `system-units`, `etc`, `activate`, the toplevel, and one more, in under two minutes on the same 4-core box, with the deploy log carrying `cache hub 10.3.1.32: fetched 1 — the paths are local`. **Zero wasm builds** appear in the closure of a backend-only edit, which is finding 2 verified the only way it can be: by absence, on a build whose old equivalent contained three.

Two things this does **not** buy, worth saying before anyone quotes the 7. The first deploy of a **box** still builds locally, because the key that makes a hub path acceptable (`trusted-public-keys`) arrives with that switch — every box pays one, and no warm can pre-empt it; the pre-switch refusal, including under `sudo` and with `--option trusted-public-keys`, is in `docs/nix-dev-workflow.md`. And the first build after a `Cargo.lock` change is still full-price everywhere, because the vendored dependency layer is keyed on the lock and not on this fleet's sources: warming the hub once before a lock bump is the cheapest form of that bill, which is what `just cache-warm all` is for.

## Local Rust workflow

```bash
nix develop                    # cargo/rustc/rustfmt/clippy + lld + just + git + jq + alejandra + node (all substituted)
nix develop .#wasm             # ... plus the pinned wasm-bindgen-cli, which is COMPILED (a few minutes, cold)
just test                      # cargo test --workspace, from crates/
just clippy                    # cargo clippy --workspace
just shared-rs                 # recreate the SPAs' git-ignored path-dependency symlinks
```

Both shells create the SPA symlinks for you on entry and need no network.  `default` ships no `wasm-bindgen` at all, deliberately: the CLI is pinned to the SPAs' lock version, its derivation is built with cargo, and putting it in `default` is what made `nix develop` — and once, `just check` — a compile on whatever box you typed it on, the router included (`docs/nix-dev-workflow.md`, "Never build on the router").  Anything that builds a bundle asks for `.#wasm` by name: `just build-frontend`, `just filestore-test`, `just switch-gui-test`.

The pinned `wasm-bindgen-cli 0.2.128` is a derivation (`CRANE.wasmBindgenCli`, the same one the flake uses — no `cargo install`, no network on entry), and the stable toolchain already bundles the `wasm32-unknown-unknown` std, so there is **no rustup and no network needed for the target**. `lld` is included because the wasm target links with `wasm-ld` from it (the flake sets `CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER=wasm-ld` and passes `pkgs.lld`).

### The binary you test is not the binary you just changed

Measured twice on 2026-11-16 while bringing up `crates/voice-assistant`, both times costing the same 15-minute detour:

* **`cargo clippy` and `cargo test` do not leave you an updated `target/debug/<bin>`.** Clippy builds its own check artefacts and `cargo test` links a test harness; neither necessarily re-links the plain binary. So `cargo clippy && cargo test && ./target/debug/ voice-assistant probe …` runs **yesterday's binary**, whose output then contradicts the code you are reading. `cargo build -p <crate>` is the step that produces the thing; check `ls -l --time-style=+%H:%M:%S target/debug/<bin>` before believing a measurement, because "I just ran it and it still prints the old string" is a false statement about the code.
* **A pipeline that swallows the build's exit status turns a compile error into a stale measurement.** `cargo build -q … | tail -2` exits 0 with `tail`'s status, so the build can have died and the next command runs the old binary and reports what the old binary does. Same failure shape as the `… | tail -6 && sudo nixos-confirm` trap the GOLDEN RULE documents: *it is not the tool lying, it is the pipe* (AGENTS.md rule 4; `docs/nix-dev-workflow.md` carries the receipt, "Confirm only if the switch exited 0"). Read the exit status (`; rc=$?`) or don't pipe the build at all.

And the one thing neither command covers: **`cargo test --workspace` does not build `crates/whisper-ws/`** — it is one of the five opted-out non-members (its `src/assets.rs` is generated by an npm build), so a Rust edit there is compiled for the first time by `nix build` of the machine that ships it. That is how a `--assistant-url` line inserted *outside* a `//!` doc comment — an unclosed `[` in the usage text, i.e. a syntax error — survived `just test` and was caught only by `nix build`, 898 derivations later.

### The tree that passes `just check` on the router is not a tree anything can compile (measured 2026-11-30)

The router-mode change to `crates/llm-hub` passed `just check-eval` on `gw` and `just check-machines gw` on the hub, and the **first compile of it** still failed — three parse errors, found by a build on the hub, 24 minutes before anything could be switched. Nothing on `gw` can see them: the config gate evaluates rather than builds, and there is no `cargo` in its PATH (rule 22, and this doc's neighbour in `docs/nix-dev-workflow.md`, "Never build on the router"). The three sites, all three worth the sentence each:

* `Vec<(String, common_json.Json)>` — one dot where a type path's separator belongs. The parser reads the dot as an operator and blames **whatever follows it**, which is why the error named a `.` in the middle of a type and offered "missing `,`".
* a test helper whose parameter is named `box` — context-sensitive from 2021, and *reserved* in a parameter list. The compiler calls it a note rather than an error for exactly this reason: the same word is a legal identifier in the expression position a few lines away, so a reviewer skimming the file never sees the pair.
* three hand-built nested objects whose closing paren landed inside the `vec![`, one per line: `object(vec![("k", v(x)])])` instead of `object(vec![("k", v(x))])`. Nested-by-hand is where this happens, and it is why the emission's tests build the state file through `common_json` rather than a string literal — the literal is a second shape of the same file, and a second shape that drifts is the thing this doc's own rule about the SPA `dist/` exists to prevent.

The verb that finds them, and the only place it can run (the engine gets parked for the duration and restored by the same unit, so this is also the answer to "can I run it while the inference engine is up?"):

```bash
just offload-build 'nix develop --command bash -c "cd crates && cargo check -p llm-hub --quiet"'
```

`cargo check` proves the file parses and type-checks; it says nothing about behaviour, so it is a cheaper *first* failure, never a substitute for `just test`. And the flake compiles the crate again as part of the machine's closure — the same fact compiled twice, with the second one the thing that ships, which is why the warm is the thing that has to be run before the deploy rather than instead of it.

### A child's stdout is a 64 KiB pipe, so reap it *after* you drain it (measured 2026-12-01)

Anything that spawns a program with `Stdio::piped()` and then wants both its output and its exit status has one ordering available to it and one way to get it wrong: `wait()` issued while the child may still be writing is a deadlock the moment the output exceeds a pipe, which is 64 KiB on this kernel, which a real answer is. The signature is unmistakable once you have seen it and completely invisible before — `ps` shows the parent's threads in `do_wait` and the children in `anon_pipe_write`, and the client at the far end has received **nothing**, not an error: the parent is blocked where it cannot time out and the child is blocked where it cannot be heard. `crates/llm-hub/src/route.rs`'s `relay` owns that ordering for the fleet's one streaming forward, and `abandon` exists so a call site cannot write a bare `child.wait()` again; `docs/llm-hub.md` §8 has the twenty-minute outage it caused.

The reason it is a rule rather than a bug report is that the safe-looking call is the wrong one: after reading to EOF, `wait()` is obviously fine, so a code reviewer sees `wait()` at an error path — where nobody has read anything yet — and sees nothing. Hence the test shape worth copying: `relay_drains_a_pipe_bigger_than_the_pipe_before_it_reaps_the_child` runs a 200 KB child through `relay` inside a thread and asserts on a channel `recv_timeout`, because a regression in this ordering must **fail** rather than hang the suite.

Re-verify with: `cd crates && cargo test -p llm-hub relay` (three tests: the drain, the kill-on-dead-client, and the head), and — for the shape in the wild, not the unit — `curl -sN -m 120 -o /dev/null -w 'ttfb=%{time_starttransfer} total=%{time_total}\n' -d '{"model":"services2/inkling-2-mini","messages":[{"role":"user","content":"count to 100"}],"stream":true,"max_tokens":600}' https://llm.int.leighhack.org/v1/chat/completions`, where `ttfb` must be far below `total`.

## The five Dioxus SPAs

`crates/frigate-monitor/frontend/`, `crates/filestore/frontend/`, `crates/gocardless-dashboard/frontend/`, `crates/network-status/frontend/`, `crates/switch-gui/frontend/`. Each is **its own cargo workspace**, not a member of the native one (the reason is written out at the top of `crates/Cargo.toml`: a workspace resolves one version graph for host and wasm, so a host-only feature unification would move `wasm-bindgen` out from under the pinned CLI). Each has its own `Cargo.lock`, is built to wasm and is embedded into its service through `CRANE.spaApp` (see `machines/aibox/frigate-monitor.nix`, `machines/services1/services/filestore.nix`, `machines/services1/services/gocardless-dashboard.nix`, `machines/services1/services/switch-gui.nix`, `machines/gw/network-status.nix`).

**Their `dist/` directories are git-ignored and never committed** — the flake rebuilds them at deploy time. All five are Dioxus since 2026-10-30; `crates/network-status` was the exception for a year (its SolidJS bundle was committed because npm could not be resolved offline) and now follows the same rule as the rest. See `docs/services.md`.

A SPA shares code with its server (the `dto` crates, `common-rs/preview`, the vendored component library `common-rs/ui`) through a path dependency, and cargo insists a package belongs to exactly one workspace, so those are *copied* into the SPA's directory: locally by a git-ignored symlink (`frontend/dto -> ../dto`, filestore's `frontend/common-rs`) that `just shared-rs` or entering `nix develop` creates, and in Nix by a real materialisation via `sharedCrates = ["oidc"]` etc. — **a symlink cannot travel in a flake source.** Same file, two materialisations, so the SPA and the API cannot disagree.

Iterate locally:

```bash
nix develop
just build-frontend                    # all four SPAs
just build-frontend filestore          # just one
# equivalently, per frontend:
cd crates/frigate-monitor/frontend && nix develop .#wasm --command bash build.sh
```

All four call the same recipe, `common/frontend-build-spa.sh`.

### The wasm-bindgen pin (do not "fix" this)

The wasm-bindgen **CLI must match the crate version exactly**. The SPAs compile against `wasm-bindgen 0.2.128` (in each `frontend/Cargo.lock`); the JS glue it generates is schema-versioned, so `wasm-bindgen-cli 0.2.121` (what nixpkgs ships) **hard-fails with a "schema version" error, not a warning**. That is why the devshell pins 0.2.128 and the flake pins its own copy (`buildWasmBindgenCli` + `fetchurl` from `static.crates.io` — the `crates.io` **API** endpoint is blocked, use `static`). `common/frontend-build-spa.sh` reads the wanted version out of the frontend's own `Cargo.lock` and **fails** on a mismatch, because the build would die anyway.

**Do not "fix" a mismatch by bumping the crate or downgrading the CLI to nixpkgs' version.** Keep the crate pinned at 0.2.128 and match the CLI to it, in all three places at once (frontend `Cargo.lock`, `CRANE.wasmBindgenCli`, the devshell).

## The fifth non-member: `crates/whisper-ws/`

It is Rust, so it lives in `crates/`. It is **not** a workspace member, and not for the wasm reason above:

* its status page is a Solid.js + Vite app in `web/app/`, and `src/assets.rs` (git-ignored) is **generated** from the built bundle by `web/app/gen_assets.sh`; `main.rs` will not compile without it, and cargo loads *every* member's manifest before it builds any of them and refuses a manifest whose target files are missing — so as a member it would put an npm build on the critical path of every other crate's dependency derivation;
* it depends on **zero external crates** (house style: stdlib-only), so the shared `Cargo.lock` and the one vendored dependency tree buy it nothing. It has its own `Cargo.lock`, which is empty but for itself.

So: it opts out of the workspace with an empty `[workspace]` table (the same mechanism the SPAs use, and mirrored in `crates/Cargo.toml`'s `exclude`), it is filtered out of `workspaceSrc` next to them (`common/crane.nix`'s `nonMemberPrograms`, which also keeps its own `target/` out of everyone else's source tree), and it is built by `crates/whisper-ws/package.nix` — `buildNpmPackage` for the app, then plain `rustPlatform.buildRustPackage`, with `preBuild` copying the generated `assets.rs` in. `flake.nix` binds that derivation once (`whisperWsPkg`) and uses it twice: `packages.<system>.whisper-ws` and the aibox overlay that provides `pkgs.whisper-ws` for `whisper-ws.service`'s `ExecStart`.

```bash
nix build .#whisper-ws                       # from the repo root
web/app/build.sh && cargo build              # from crates/whisper-ws, no nix for the web step
```

It came from `~/Projects/whisper-ws` (a `git+file://` flake input with its own `flake.nix`, whose `nixpkgs` pin was already overridden by a `follows` in `flake.lock`); the flake went away in the 2026-10-15 move and `package.nix` is that recipe, unchanged.
