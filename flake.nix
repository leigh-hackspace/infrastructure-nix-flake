{
  inputs = {
    # Every input here is a network-wide source and every one follows `nixpkgs`; the
    # one that did not is written up at `door-entry-management-system` below.  There are
    # deliberately no commented-out alternative URLs in this block — they read as pins
    # and do nothing.  To try one of these trees from a local clone for a single
    # command, say so on the command line instead:
    #
    #   nix flake check --no-build --override-input nixos-utils path:/home/leigh-admin/Projects/nixos-utils
    #
    nixpkgs.url = "github:nixos/nixpkgs/nixpkgs-unstable";
    # Rust build helpers (cached dependency derivations); see common/crane.nix.
    crane.url = "github:ipetkov/crane";

    nixos-utils = {
      url = "github:cjdell/nixos-utils";
      inputs.nixpkgs.follows = "nixpkgs";
    };

    # The door entry system's management server (deployed on services1: its
    # backend + frontend units).  It is an input like every other source here, which
    # means it follows this flake's nixpkgs: without the follows line it drags in its
    # *own* nixpkgs node — one measured 435 MB fetched at *evaluation* time, fourteen
    # months behind the network's, unmovable by `just update-pkgs`.  With it the whole
    # flake evaluates on one stdenv and one lock.
    door-entry-management-system = {
      url = "github:leigh-hackspace/door-entry-system?dir=management-system";
      inputs.nixpkgs.follows = "nixpkgs";
    };

    llama-cpp = {
      url = "github:ifm-ai/llama.cpp/model/K2Horizon";
      inputs.nixpkgs.follows = "nixpkgs";
    };

    # llama.cpp **upstream**, and the second llama.cpp in this flake on purpose.
    #
    # The reason was a tensor-architecture name rather than taste: services3 serves
    # Liquid's LFM3, and that GGUF's own header says `general.architecture = lfm3`
    # (read out of the file, not inferred from its filename). `lfm3` exists in
    # upstream's arch registry (`src/llama-arch.cpp`, `src/models/lfm3.cpp`) and in
    # neither of the trees this flake could otherwise build a Vulkan llama-server from
    # *at the time*: the fork above is llama.cpp 0.3.0 and nixpkgs' `llama-cpp` was
    # 0.6.0 — both know `lfm2`/`lfm2moe` and nothing else in the family, so either
    # refused the file with an unknown-architecture error rather than serving something
    # wrong. **Half of that has since expired, and the input did not move with it:** at
    # the 2026-11-12 nixpkgs lock `pkgs.llama-cpp` is 0.9.0 and that tag *does* ship
    # `src/models/lfm3.cpp` (measured by listing the tag, `nix eval
    # .#nixosConfigurations.services3.pkgs.llama-cpp.version` → `0.9.0`). What keeps the
    # input is no longer capability but *pinning*: services3's flags, KV ladder and
    # flash-attention refusals are measured against the tree this input names, and
    # nixpkgs' version moves whenever `nixpkgs` moves — which is the same argument
    # `llama-cpp` above gets for a different reason. Collapsing services3 onto nixpkgs'
    # tree is therefore a real option now, but it is an engine *decision* (it would move
    # the box to whatever 0.x nixpkgs ships), so it is open in `docs/follow-ups.md`
    # rather than taken here. Re-pinning the fork was never an option: aibox's `ai.*`
    # endpoint is built from it, and moving aibox's inference engine to make room for a
    # second model is the kind of coupling this flake has been deleting for a month.
    #
    # So: one input, one job — the upstream tree, tracked on its default branch like
    # `strata`, and only services3 builds from it — **which since 2026-11-21 means no
    # machine at all**: Strata replaced that box's llama.cpp and `machines/services3/llama.nix`
    # is parked (rule 23), so this input feeds a module nothing imports and costs a
    # `nix flake update` slot to stay pinned. It is kept because the parked module is the
    # only record of how this card behaved as a Vulkan device and because un-parking it is
    # a live option while Strata owns the card. Dropping it is the honest alternative and
    # is open in `docs/follow-ups.md`. `nix flake update
    # llama-cpp-upstream` moves services3's engine and nothing else; `llama-cpp` stays
    # the fork aibox depends on. **Moving it owes two edits in `machines/services3/llama.nix`**
    # — that module's `npmDepsHash` (its UI lock changed, and the refusal only appears inside
    # a toplevel build) and its hardcoded `version` — see the header there.
    # Re-verify the arch is still there, and which version the tree declares, with:
    #   curl -s https://raw.githubusercontent.com/ggml-org/llama.cpp/master/src/llama-arch.cpp | grep -i lfm
    #   curl -s https://raw.githubusercontent.com/ggml-org/llama.cpp/master/CMakeLists.txt | grep LLAMA_VERSION_MAJOR
    llama-cpp-upstream = {
      url = "github:ggml-org/llama.cpp";
      inputs.nixpkgs.follows = "nixpkgs";
    };

    # The **third** llama.cpp in this flake, and the same "one input, one job" argument its two
    # siblings carry.  It exists because `Qwen4-35B-A3B` shipped on **2026-12-04** and every
    # llama.cpp tree this flake can already build predates it: `llama-cpp` (the K2Horizon fork)
    # is locked 2026-09-17, `llama-cpp-upstream` 2026-11-15 and nixpkgs' `llama-cpp` 2026-11-29
    # — so all three refuse the file with an unknown-architecture error rather than serving
    # something wrong (the identical `lfm3` story `llama-cpp-upstream`'s header tells, arrived
    # at from the other side: an architecture that did not exist yet at the pin).
    #
    # Why not just move `llama-cpp-upstream`, which its own header says "moves services3's
    # engine and nothing else"?  Because that same header states moving it "owes two edits in
    # `machines/services3/llama.nix`" — its `npmDepsHash` and its hardcoded `version`, neither
    # of which any gate checks while that module stays parked (AGENTS.md rule 23) — so updating
    # it to serve a *different* box on a *different* machine quietly takes on debt against a
    # parked one.  A dedicated input costs a lock slot and moves nothing else:
    # `nix flake update llama-cpp-qwen4` changes `services4:8093` alone.
    #
    # Tracked on `master` on purpose, like `strata`: this endpoint exists to run a model that is
    # a week old on a box with nothing on it, and the tree that gained the architecture is the
    # point.  It is *not* the fleet's tuned engine — `machines/services2/STRATA.md` owns what an
    # unmeasured engine move costs on a box that matters.
    #
    # Re-verify the arch is still in the tree, and which version it declares, with:
    #   curl -s https://raw.githubusercontent.com/ggml-org/llama.cpp/master/src/llama-arch.cpp | grep -i qwen4
    #   curl -s https://raw.githubusercontent.com/ggml-org/llama.cpp/master/CMakeLists.txt | grep LLAMA_VERSION_MAJOR
    llama-cpp-qwen4 = {
      url = "github:ggml-org/llama.cpp";
      inputs.nixpkgs.follows = "nixpkgs";
    };

    # The **fourth** llama.cpp input, and the same "one input, one job" argument its
    # siblings carry. `ik_llama.cpp` is the fork that reproduces the 6 GB-card Qwen4
    # recipe: expert offload to RAM, a hot-expert VRAM cache, and `--moe-cache-mib`.
    # The upstream llama.cpp trees cannot express that path, so this input is the engine
    # and not a version bump of one. It moves only services2.
    #
    # Pinned to a revision, not `main`: Qwen4 support in this fork is new, and a moving
    # branch would change a model that has been measured. The revision is
    # 294604fa5941a2512d2cde14d8374103b9104eea (2026-12-15). `flake = false` because
    # this flake reads only the source tree, not an output; the package is built by
    # `machines/services2/ik-llama-package.nix`. Re-verify the tree still names the
    # architecture with:
    #   curl -s "https://api.github.com/repos/ikawrakow/ik_llama.cpp/git/trees/<rev>?recursive=1" \
    #     | tr ',' '\n' | grep -c qwen4exp
    ik-llama = {
      url = "github:ikawrakow/ik_llama.cpp/294604fa5941a2512d2cde14d8374103b9104eea";
      flake = false;
    };

    # The software centre the Pi Room netboot image ships in its
    # `environment.systemPackages`.  It used to be an input of that tree's own
    # flake (machines/pi-room-sys, `nixosConfigurations.pi-room-sys` below), which
    # is why the network has an input for a machine nobody can SSH into.
    nix-software-center = {
      url = "github:snowfallorg/nix-software-center";
      inputs.nixpkgs.follows = "nixpkgs";
    };

    sops-nix = {
      url = "github:Mic92/sops-nix";
      inputs.nixpkgs.follows = "nixpkgs";
    };

    # Strata (https://github.com/Niko1221/Strata), the ggml-based engine that serves
    # Qwen3.8-Flash-Next across GPU VRAM, RAM and the CPU.  This input is the source
    # of **all three** engines: services2's CUDA 13/sm_86 one
    # (machines/services2/strata-package.nix), aibox's HIP/gfx1030 one
    # (machines/aibox/strata-package.nix) since 2026-10-28, and services3's CUDA
    # 12.8/sm_61 one (machines/services3/strata-package.nix) since 2026-11-21 — so
    # `nix flake update strata` moves three engines in one switch, which is the point.
    # Only the toolkit and the CUDA architecture differ per box, and those are
    # arguments, not pins.  All are packaged by hand here — upstream ships no packaging
    # for the engine, only a devShell (its `tools/nix/flake.nix`) — and the input is tracked
    # on `main` on purpose: the engine is the bleeding edge and this network wants the
    # RDNA2/CUDA fixes as they land.  (`aibox's package used to pin its own
    # fetchFromGitHub, which is why `nix flake update strata` once moved one engine and
    # not the other; the nine-release gap that produced is what the 2026-10-28
    # un-parking closed.)  The engine itself, the pin and what a bump involves:
    # machines/services2/STRATA.md and machines/aibox/STRATA.md.
    #
    # `flake = false` is what upstream's 0.2.16 layout move (4058aa782, 2026-11-17,
    # "the top level becomes app/, engine/, terminal/, docs/, tools/") forced: that
    # commit deleted the root `flake.nix`, so as an ordinary flake input this tree is
    # unfetchable — `nix flake update strata` answers
    # `path '«github:Niko1221/Strata/<rev>»/flake.nix' does not exist` and writes no
    # lock.  A source-only input is also what this one always was in practice: nothing
    # here reads an output of it, only its store path, and with `flake = false` the
    # input **is** that path (there is no `.outPath` to take).  The `follows` line this
    # replaced is the rule in the door-entry note above and it is the rule for every
    # input *here*; a source has no inputs of its own to pin, so dropping it changes
    # nothing — the engine's nixpkgs is still this flake's, because this flake is the
    # only thing that builds it.
    strata = {
      url = "github:Niko1221/Strata";
      flake = false;
    };

    # The **Inkling-2-Mini engine**, as its own pinned input, on purpose — and for the same
    # reason `llama-cpp` and `llama-cpp-upstream` are two inputs and not one, whose headers
    # own that argument. The Inkling shape engine (`engine/src/inkling2`, `strata-inkling`)
    # landed upstream *after* this flake's `strata` pin, and that pin feeds all three engines
    # that answer completions today: services2's tuned Coder unit, aibox's 125B, services3's
    # Pascal arm. Moving it to get Inkling would bump three inference endpoints because of an
    # unrelated feature, and `machines/aibox/STRATA.md` is the record of what an
    # unmeasured engine move costs on the box with the biggest model. So: a second input,
    # pinned to a **rev**, costing one `nix flake update` slot and leaving those three exactly
    # where their own measurements say they are.
    #
    # Rev-pinned rather than `main` because this is a *capability* pin — the `.strata` pack
    # format and the built-in drafter are the thing, and a moving branch would make the pack
    # loaded on a box depend on when the build ran. Re-verify the support is still in the
    # tree with:
    #   curl -s "https://api.github.com/repos/Niko1221/Strata/git/trees/<rev>?recursive=1" \
    #     | tr ',' '\n' | grep -c inkling2
    strata-inkling = {
      url = "github:Niko1221/Strata/8db8753d55850a1e36cf61db19faf8f08fa90f30";
      flake = false;
    };
  };

  outputs = {
    nixpkgs,
    nixos-utils,
    llama-cpp,
    llama-cpp-qwen4,
    nix-software-center,
    ...
  } @ flakeInputs: let
    system = "x86_64-linux";

    # Make `nix registry query nixpkgs` answer with this flake's nixpkgs rather than
    # with whatever channel the box happens to have.  (It is named after the module it
    # feeds, not after `nix-shell`, which nobody here runs.) A plain module, and not
    # part of extraArgs: specialArgs is what modules read as arguments, so mkSystem
    # refers to it by name here rather than repeating it per machine.
    useFlakeNixpkgsAsRegistry = {nix.registry.nixpkgs.flake = nixpkgs;};

    # Helper sets handed to every module through specialArgs (modules read them as
    # `INFRA`), so shared helpers are not re-imported in each file — plus
    # `flakeInputs` itself, which is what lets `machines/<name>/default.nix` be an
    # ordinary module.
    #
    # It used to be curried: each machine directory was `flakeInputs: {…}`, applied at
    # its call site below with `((import ./machines/services1) flakeInputs)`.  The only
    # thing the four call sites needed it for was
    # `flakeInputs.sops-nix.nixosModules.sops` in their `imports` — the dashed
    # attribute name is not a legal function-argument pattern, so it could not come in
    # as an ordinary module argument — and the signature was not even consistent:
    # `machines/aibox/default.nix` was `flakeInputs: {config, pkgs, ...}: {…}`, a module
    # that was a function returning a module, which is what a newcomer copying that
    # file would have reproduced.  As a value in specialArgs it arrives by name.
    extraArgs = {
      INFRA = import ./common/systemd.nix {lib = nixpkgs.lib;};
      flakeInputs = flakeInputs;
    };

    # The package set things that are not a machine's own `pkgs` are built with:
    # `packages.*` below, and the one package an overlay puts into aibox's set.
    pkgs = import nixpkgs {
      inherit system;
      config = {
        allowUnfree = true;
      };
    };

    # crates/whisper-ws, from its own recipe: it is Rust, so it lives in crates/,
    # but it is not a workspace member and not built by common/crane.nix — the
    # header of crates/whisper-ws/package.nix says why.  aibox's overlay below is
    # what puts it in `pkgs.whisper-ws` for whisper-ws.service's ExecStart.
    whisperWsPkg = pkgs.callPackage ./crates/whisper-ws/package.nix {};

    # Same shape as `whisperWsPkg` above and for the reason written at the top of
    # `crates/Cargo.toml`: `voice-wake` is a workspace of one so that its ONNX-runtime
    # dependency tree never enters the shared `Cargo.lock` that crane reads at evaluation
    # time.  services1's overlay below is what puts it in `pkgs.voice-wake` for
    # voice-wake.service's ExecStart; it is the only machine that gets it.
    voiceWakePkg = pkgs.callPackage ./crates/voice-wake/package.nix {};

    /*
    The machines, as one function and one short call each.

    Before this there were five copies of `nixpkgs.lib.nixosSystem`, nine
    `import nixpkgs`, six `config.allowUnfree = true` and three verbatim copies of
    the shared module list.  The cost was not length, it was that the one fact worth
    reading in that whole section — **what the router deliberately does not get** —
    was a 30-line comment next to a list you had to diff by eye against another list
    to confirm.  It is now the `modules` of that machine's call, and the shared half
    has a name.

    `commonModules` is what every box that hosts services gets; `routerModules` is
    the router's, spelled out rather than filtered out of the other, because its
    differences are the interesting part and a filter would hide them:

      * no `./common/nas.nix` and no `./common/tools.nix`: the router is the thing
        the network's DNS depends on, so it must not grow a dependency on a NAS that
        is still importing after a power cut.  tools.nix's wait-for-network unit
        reads `config.infra.nas.host`, which only exists with nas.nix, so the two are
        added and removed together — which is the check that keeps them out.
      * `./common/network-tools.nix` **is** imported on both lists, and that is why it is
        a file of its own rather than a block inside tools.nix: the network diagnostics
        (ethtool, dig, mtr, socat, iproute2, tcpdump, nmap, arp-scan, iftop) have to be the
        same list on the router and on the service boxes, and a list written in tools.nix
        could only ever reach five of the six.  It carries no option, no unit and no NAS
        reference, so the pair rule above still holds.
      * no `./common/containers.nix` and no `nixos-utils`' containers module: a
        router runs dnsmasq, pppd, openvpn, tailscale, nft and its own small
        dashboard (machines/gw/network-status.nix), and nothing else.
      * `./common/nix-gc.nix` **is** imported, with `enable = false`: a router that
        starts walking and rewriting its own store on a timer is a second opinion about
        the rollback profile nobody asked for. `./common/ssh-hop.nix` is imported too,
        because the LAN hop (rules 25 and 32) is about `git` and ssh from jobs, not about
        builders — gw builds for itself now, bounded (machines/gw/default.nix).
      * `./common/crane-args.nix` is here because that dashboard is a Rust crate, and
        since 2026-11-23 that crate is compiled **on the router**, bounded to 2 jobs and
        a capped build cgroup, rather than somewhere else.
      * `./common/build-cache.nix` **is** imported on both, but the router is a reader and
        not a writer: it pulls from the hub before a switch (so its own crate substitutes
        instead of compiling inside a 2-job cgroup) and it publishes nothing,
        because `infra.buildCache.push = false` (`machines/gw/default.nix`) — the box that
        answers DNS for the network has no business running an upload timer.

    Module *order* is merge order, so these lists are behaviour and not formatting:
    each machine's list is in the order the five copies used to spell it out, and the
    check that they still are is that every machine's `system.build.toplevel` drvPath
    is byte-identical across the change (docs/nix-dev-workflow.md, "proving a change
    is drv-neutral").
    */
    commonModules = [
      ./common/sops.nix
      ./common/containers.nix
      ./common/crane-args.nix
      ./common/nix-gc.nix
      ./common/build-cache.nix
      ./common/ssh-hop.nix
      ./common/nas.nix
      ./common/network-tools.nix
      ./common/tools.nix
      ./common/users.nix
    ];

    routerModules = [
      ./common/sops.nix
      ./common/users.nix
      ./common/crane-args.nix
      ./common/nix-gc.nix
      ./common/build-cache.nix
      ./common/ssh-hop.nix
      ./common/network-tools.nix
    ];

    mkSystem = {
      modules,
      # e.g. `{cudaSupport = true;}` for the box with the RTX 3060 — which used to be
      # the whole reason services2 was a duplicate block.
      pkgsConfig ? {},
      # A system's own argument to its modules, for the one case a module cannot read
      # any other way: aibox needs the netboot image's config, and an attrset cannot
      # refer to its own sibling in `nixosConfigurations`.
      extraArgs' ? {},
      # The netboot image wants neither.  Its root is a tmpfs over a squashfs mounted
      # off aibox and there is no profile to mark good, so `nixos-utils`' rollback
      # module would be a timer that reboots a client into a generation that does not
      # exist — and nothing runs `nix registry` on a PXE boot either.
      registry ? true,
      rollback ? true,
    }:
      nixpkgs.lib.nixosSystem {
        inherit system;
        pkgs = import nixpkgs {
          inherit system;
          config =
            {
              allowUnfree = true;
            }
            // pkgsConfig;
        };
        specialArgs = flakeInputs // extraArgs // extraArgs';
        modules =
          nixpkgs.lib.optionals registry [useFlakeNixpkgsAsRegistry]
          ++ nixpkgs.lib.optionals rollback [nixos-utils.nixosModules.rollback]
          ++ modules;
      };

    # The Pi Room computers' image: a machine, but one nobody switches.  It is a
    # nixosConfiguration like any other in here, and it is *built by* aibox rather
    # than deployed — machines/aibox/netboot.nix serves its kernel, initrd,
    # kernel params and squashfs store over iPXE + NFS, and reads this value out
    # of specialArgs to do it.  So it is a `let` binding and not an entry of
    # `nixosConfigurations` directly: aibox's config needs it, and an attrset
    # cannot refer to its own sibling.
    #
    # `nfsServer` is the address the *image* mounts its store from and it is an IP
    # for the reason written next to it in the file that came with this tree ("DNS
    # is too slow"); the iPXE menu that boots the image uses aibox's hostname, and
    # that string lives in machines/aibox/netboot.nix.
    piRoomSys = mkSystem {
      registry = false;
      rollback = false;
      modules = [
        ./machines/pi-room-sys/configuration.nix
        ((import ./machines/pi-room-sys/netboot.nix) {nfsServer = "10.3.1.32";})
        {
          environment.systemPackages = [nix-software-center.packages.${system}.nix-software-center];
        }
      ];
    };
  in {
    # `nix fmt` / `nix fmt -- --check` — the formatter is a flake output, and it comes
    # from this flake's pinned nixpkgs and from the binary cache.  Keeping it a flake
    # output rather than a devShell package is what lets `just fmt` run anywhere: the
    # wasm toolchain in `devShells.wasm` is *built* with cargo, and a formatter must
    # never be the reason a box — especially the router — compiles something.
    formatter.${system} = pkgs.alejandra;

    nixosConfigurations = {
      services1 = mkSystem {
        modules =
          [nixos-utils.nixosModules.containers]
          ++ commonModules
          ++ [
            # The wake engine enters this box's package set here — the same one-line
            # pattern aibox uses for whisper-ws, and for the same reason: the service's
            # ExecStart wants `pkgs.voice-wake`, and a non-member crate is not in the
            # workspace's build graph to be found any other way.
            {
              nixpkgs.overlays = [
                (final: prev: {
                  voice-wake = voiceWakePkg;
                })
              ];
            }
            ./machines/services1
          ];
      };

      # The second services box: a clone of services1 on AMD/Radeon hardware.  It
      # runs its own status dashboard and (since the RTX 3060 arrived) the Strata
      # CUDA engine — and nothing else, because its 30 GB of RAM is strata's: the
      # observability stack that used to live here (gatus, Prometheus, Grafana)
      # moved to services1 on 2026-10-17.  It was this network's build machine
      # until 2026-10-17, aibox was it from 2026-10-17 to 2026-11-23, and since then
      # every box builds for itself (common/nix-gc.nix's header is the why), so this
      # box keeps its RAM for the engine.  It is still measured — by services1's
      # Prometheus and by gatus from here.  See machines/services2/README.md for
      # what runs and what is left to measure it, and machines/services2/STRATA.md
      # for the engine.
      #
      # `pkgsConfig` is the only reason this machine used to be a duplicate block:
      # the RTX 3060 runs Strata's CUDA engine, and `cudaSupport` makes the splayed
      # cudaPackages_13_0 the toolkit the box builds against (and pulls the CUDA
      # stdenv in without a per-package override everywhere).  It gets no
      # `nixos-utils.nixosModules.containers` — nothing here runs a container the
      # other boxes do not.
      services2 = mkSystem {
        pkgsConfig = {cudaSupport = true;};
        modules = commonModules ++ [./machines/services2];
      };

      # The third services box — and read `machines/services3/README.md` before
      # assuming what that name means yet.  It came off *another* fleet
      # (`github:cjdell/nixos-config`, where it was a Folding@Home heater called
      # `asus-i7-6700-nixos`), was started afresh on 2026-11-11, and came off the bench on
      # 2026-11-25: it now has a cable into a VLAN-225 **trunk** port and answers
      # 10.3.1.22 in `common/hosts.nix`, reserved by the board's wired I219-V MAC, so it
      # lives with the other services boxes in 10.3.1.x like every one of them.  (Its
      # Wi-Fi dongle and that dongle's 10.3.2.213 reservation on VLAN 226 went with the
      # move — `./networking.nix` deleted, `./vlan225.nix` in, one commit; the receipts
      # for the old arrangement are in git history.)  It gets the full
      # `commonModules` treatment — NAS client, podman, the tool set — and builds for
      # itself like every box since 2026-11-23, which is why it has no
      # `nixpkgs.overlays`, no `extraArgs'` and no `pkgsConfig`.
      #
      # What it does *not* get, and where that is written down rather than discovered:
      # a row in `machines/gw/ups.nix`'s `shutdownTargets` (open since it became rackable
      # on 2026-11-25 — see the README's open items and `docs/follow-ups.md`).  What it
      # *does* get beyond the shared set is the GTX 1080 Ti driver (`./nvidia.nix`, the
      # `legacy_580` branch: 580 is the last NVIDIA branch with Pascal) and **Strata** on
      # that card (`./strata.nix` + `./strata-package.nix`, CUDA 12.8/sm_61, because CUDA
      # 13 cannot compile for GP102 at all).  The llama.cpp engine that used to be here
      # (`./llama.nix`) is **parked**, not deleted: Strata took the one GPU on 2026-11-21,
      # and llama.cpp's measurements are the only record of what that card did before.
      services3 = mkSystem {
        modules = commonModules ++ [./machines/services3];
      };

      # The fourth services box, adopted 2026-12-03, and read `machines/services4/README.md`
      # before assuming what that name means yet — the sentence is borrowed from services3's
      # block above because it is the true thing to say about a box whose name is a place in a
      # sequence rather than a job.
      #
      # It arrived as a **fresh NixOS 26.05 desktop install** (SDDM + Plasma 6 + Firefox +
      # CUPS, hostname `nixos`, a dynamic VLAN-225 lease at `10.3.1.191`, uid 1000, `nix-command`
      # not even enabled) holding nothing: no previous fleet, no home directory worth keeping,
      # no model files.  So the first switch of this machine is a role change with nothing to
      # preserve but its host keys, and its own README records what was on the disk when that
      # was decided — because "adopt it" is only safe while that reading is true.
      #
      # It gets the full `commonModules` set and nothing else: no `pkgsConfig`, no overlays,
      # no `extraArgs'`, and **no `./nvidia.nix`** — its GPU is a GT218 [GeForce 210] that
      # predates every driver branch this flake carries, and it is in the box only because the
      # i7-5820K has no iGPU (the card and the reasoning are in its README's hardware table).
      # It builds for itself like every box since 2026-11-23.  What it does **not** get, with
      # the reason written where the decision lives rather than discovered later: a row in
      # `machines/gw/ups.nix`'s `shutdownTargets` (nobody has established which socket strip
      # its PSU lead is in), a `common/monitoring-endpoints.nix` row (no service of its own to
      # check — the router's Servers-tab dial is the channel that measures it), and a `*.int`
      # name, which is a pair of door rows (AGENTS.md rules 14 and 24) rather than a box one.
      services4 = mkSystem {
        modules =
          commonModules
          ++ [
            # The only box that builds from `llama-cpp-qwen4`, through the same one-line
            # overlay shape aibox uses for `llama-cpp-leigh-vulkan` below (and for the same
            # reason: the input's package is not in nixpkgs, so `pkgs.llama-cpp-qwen4` has to
            # be put there).  `./machines/services4/llm-qwen4.nix` reads it as `ExecStart`.
            {
              nixpkgs.overlays = [
                (final: prev: {
                  llama-cpp-qwen4 = llama-cpp-qwen4.packages.${system}.default;
                })
              ];
            }
            ./machines/services4
          ];
      };

      aibox = mkSystem {
        # `piRoomSys` because this box serves that image: machines/aibox/netboot.nix
        # reads its build tree (kernel, initrd, kernel params, squashfs store) and
        # its boot logo.  It is passed in rather than imported because it is a
        # nixosSystem, not a module.
        extraArgs' = {inherit piRoomSys;};
        modules =
          [nixos-utils.nixosModules.containers]
          ++ commonModules
          ++ [
            # whisper-ws and the llama.cpp builds enter this box's package set here;
            # `packages.whisper-ws` below is the same derivation, so it can also be
            # built on its own without the whole system.
            {
              nixpkgs.overlays = [
                (final: prev: {
                  # llama-cpp-leigh-rocm = llama-cpp.packages.${system}.rocm;
                  llama-cpp-leigh-vulkan = llama-cpp.packages.${system}.vulkan;
                  # llama-cpp-cpu = llama-cpp.packages.${system}.default;
                  whisper-ws = whisperWsPkg;
                })
              ];
            }
            ./machines/aibox
          ];
      };

      # The Pi Room netboot image.  Here so it is evaluated and built by this
      # flake like every other machine — `nixos-rebuild --flake .#pi-room-sys`
      # would not do anything to a host, because there is no host: aibox boots
      # these machines over iPXE and they mount their store off aibox at runtime.
      # The why of the whole thing is in machines/pi-room-sys/README.md, the
      # `registry`/`rollback` flags of which are in mkSystem above.
      pi-room-sys = piRoomSys;

      # The router: the Supermicro X9SCL/X9SCM at 10.3.1.1 (`common/hosts.nix`'s
      # `router`), cut over from the OPNsense appliance on 2026-10-21 and described
      # in machines/gw/README.md, with dnsmasq generated from common/vlans.nix +
      # common/dns-records.nix + common/int-dns.nix and nftables from
      # common/config.nix.  What it does not get, and the two reasons, are in the
      # `routerModules` comment above: no NAS dependency on the box DNS waits for,
      # and no container engine on the box that runs dnsmasq.
      gw = mkSystem {
        modules = routerModules ++ [./machines/gw];
      };
    };

    # `nix build .#strata` - the Strata engine (HIP/gfx1030) plus its Python
    # serve layer and the one-time model-prep tools: what machines/aibox/strata.nix
    # installs as a service.  That file and ./machines/aibox/STRATA.md document the
    # hand-run model download/pack/MTP steps this package deliberately keeps out of
    # the store, and what a bump has to re-check (the ggml pin, `data/`, the serve
    # layer's import list, the gfx1030 gate).
    #
    # `nix build .#strata-cuda` - the same engine built for services2's RTX
    # 3060 (CUDA 13.0 / sm_86), from the bleeding-edge `strata` flake input.
    #
    # `nix build .#strata-cuda12` - the same engine built for services3's GTX
    # 1080 Ti (CUDA 12.8 / sm_61, `-DSTRATA_EXPERIMENTAL_SM60=ON`): CUDA 13
    # dropped Pascal, so this is upstream's "CUDA 12 engine" shape. Read the
    # header of ./machines/services3/strata-package.nix before moving the
    # toolkit.
    #
    # `nix build .#rocm10-runtime` - the ROCm 10.0.0 (TheRock) user runtime aibox's
    # engine can be told to load instead of nixpkgs' ROCm 7.2: an 8 GB image layer
    # from Docker Hub, filtered to `lib/`.  Read the header of
    # ./machines/aibox/rocm10-runtime.nix — including its size (24 GB of store for the
    # blob and the runtime) — before building it anywhere that is not aibox.
    #
    # `nix build .#whisper-ws` - the aibox WebSocket gateway (crates/whisper-ws,
    # built by its own recipe).  It is a package here as well as an overlay entry
    # so it can be built on its own without the whole aibox system.
    packages.${system} = let
      pkgsCuda = import nixpkgs {
        inherit system;
        config = {
          allowUnfree = true;
          cudaSupport = true;
        };
      };
    in {
      betelgeuse = pkgs.callPackage ./machines/services2/betelgeuse-package.nix {};
      whisper-ws = whisperWsPkg;
      # The wake tier: its own cargo workspace, because an ONNX-runtime dependency tree
      # in the shared lock would dirty every service's build (crates/voice-wake/package.nix).
      voice-wake = voiceWakePkg;
      # `flakeInputs.strata` is the source path itself, not a flake: see the input's
      # header.  Both engines take the same path, which is the whole point of it.
      strata = pkgs.callPackage ./machines/aibox/strata-package.nix {
        src = flakeInputs.strata;
      };
      # `nix build .#strata-q4lite` — Strata's standalone Qwen4-35B-A3B engine, from the
      # SAME input and the same story as the two above: aibox's card is gfx1035 reported
      # as gfx1030, so this is the HIP build for gfx1030 (upstream's own Linux AMD package
      # split is per-arch the same way: hip-rx6000). Its own CMake project
      # (engine/src/q4lite, "standalone like src/ling32"), so it is its own derivation —
      # read machines/aibox/strata-q4lite-package.nix's header for why that is upstream's
      # shape and not a second copy (rule 2 is about copies, and this is a second program).
      strata-q4lite = pkgs.callPackage ./machines/aibox/strata-q4lite-package.nix {
        src = flakeInputs.strata;
      };
      strata-cuda = pkgsCuda.callPackage ./machines/services2/strata-package.nix {
        src = flakeInputs.strata;
        stdenv = pkgsCuda.cudaPackages_13_0.backendStdenv;
        cudaPackages = pkgsCuda.cudaPackages_13_0;
      };
      # The main GGUF engine at Qwen4-35B-A3B's geometry. The standalone
      # `strata-q4lite-cuda` reads .strata packs; this reads the GSQ-RCO GGUF pack.
      strata-cuda-q4lite = pkgsCuda.callPackage ./machines/services2/strata-package.nix {
        src = flakeInputs.strata;
        geometry = "q4_lite";
        stdenv = pkgsCuda.cudaPackages_13_0.backendStdenv;
        cudaPackages = pkgsCuda.cudaPackages_13_0;
      };

      # `nix build .#strata-q4lite-cuda` — the SAME `strata` input and the SAME
      # `engine/src/q4lite` project as `.#strata-q4lite`, but on the **CUDA** backend for
      # services2's RTX 3060, which is the build shape that makes `STRATA_Q4_OPT` real:
      # `cmake/strata_geometry.cmake` compiles the Qwen4 decode/prefill speed-ups only when
      # `STRATA_GEOMETRY=q4_lite AND STRATA_ENABLE_CUDA AND NOT STRATA_ENABLE_HIP`, and the
      # project never sets `STRATA_ENABLE_CUDA` itself — so the CUDA package has to (see
      # `machines/services2/strata-q4lite-package.nix`'s header for the verbatim gate at this
      # pin). aibox's `.#strata-q4lite` above is the HIP/gfx1030 half of the same program and
      # compiles "the text they had", which is what its measured 36.7-40.5 tok/s prefill is;
      # this is the tensor-core half, and `q4_prefill.hpp`'s "tensor cores accumulate fp32"
      # needs an Ampere-or-newer NVIDIA card to mean anything.
      strata-q4lite-cuda = pkgsCuda.callPackage ./machines/services2/strata-q4lite-package.nix {
        src = flakeInputs.strata;
        stdenv = pkgsCuda.cudaPackages_13_0.backendStdenv;
        cudaPackages = pkgsCuda.cudaPackages_13_0;
      };

      # `nix build .#ik-llama-cuda` — the Qwen4 GGUF expert-offload engine for services2.
      # The input is source-only, so the package path is built from the flake's own nixpkgs
      # and the CUDA 13.0 set the box already uses. Read
      # `machines/services2/ik-llama-package.nix`'s header for the arch pin and the linker
      # flags.
      ik-llama-cuda = pkgsCuda.callPackage ./machines/services2/ik-llama-package.nix {
        src = flakeInputs.ik-llama;
        pkgs = pkgsCuda;
        cudaPackages = pkgsCuda.cudaPackages_13_0;
      };

      # `nix build .#strata-inkling-cuda` — the **Inkling-2-Mini** engine for services2's
      # RTX 3060, from the pinned `strata-inkling` input and the *same* package file: one
      # build recipe, two source pins (AGENTS.md rule 2, and the reason `strata-package.nix`
      # already took `src` as an argument instead of fetching its own).
      #
      # The `overrideAttrs` is not style, and both halves of it are load-bearing:
      #
      #   * upstream registers `pinned_shared_test` **outside** the `STRATA_BUILD_TESTS`
      #     guard and it fails to link (`undefined reference to
      #     strata::kernels::cpu::expert_layout()`), so a default-target `make` dies at 48 %
      #     — measured 2026-11-30, twice, and the only reason the first attempt looked like
      #     an Inkling problem rather than a test-target one. Naming the targets walks past
      #     it. This belongs in the package file itself the day the `strata` pin moves too;
      #     until then it lives here so the pinned-until-measured engines are untouched.
      #   * the targets must still include `strata` and `strata-device`, because
      #     `strata-package.nix`'s `installPhase` installs both unconditionally: a pack
      #     whose loader is missing is a build failure rather than a 3 a.m. surprise.
      #
      # What the card answers with this binary, measured 2026-11-30 on the SQ-10 pack: all
      # 3,072 experts resident with 1,814 MiB of the 11.7 GiB left, ~1.8 s to load, and
      # 41 / 56 / 79 tok/s decode for no-drafter / DSpark / DSpark+turbo-max.
      strata-inkling-cuda =
        (pkgsCuda.callPackage ./machines/services2/strata-package.nix {
          src = flakeInputs.strata-inkling;
          stdenv = pkgsCuda.cudaPackages_13_0.backendStdenv;
          cudaPackages = pkgsCuda.cudaPackages_13_0;
        }).overrideAttrs
        (final: prev: {
          makeFlags = ["strata" "strata-device" "strata-inkling"];
          postInstall = (prev.postInstall or "") + "\nfor b in strata-inkling; do f=$(find . -name \"$b\" -type f | head -1); if [ -n \"$f\" ]; then install -Dm755 \"$f\" \"$out/bin/$b\"; fi; done\n";
        });
      # `nix build .#strata-vision` - the **picture reader** (mmproj) of the
      # engine above, CPU-only and its own short build: since 0.2.16 it is
      # Strata's own vision tower and links no ggml, so it needs no CUDA and no
      # engine rebuild.  This is what `machines/services2/strata.nix` points the
      # config's `vision.exe` at; the mmproj file itself is model data, not here
      # (that file's header carries the download and its pinned digest).
      strata-vision = pkgs.callPackage ./machines/services2/strata-vision.nix {
        src = flakeInputs.strata;
      };
      strata-cuda12 = pkgsCuda.callPackage ./machines/services3/strata-package.nix {
        # The same source path as the other two — `flake = false`, so there is no
        # `.outPath` to take; see the input's header.
        src = flakeInputs.strata;
        stdenv = pkgsCuda.cudaPackages_12_8.backendStdenv;
        cudaPackages = pkgsCuda.cudaPackages_12_8;
      };
      rocm10-runtime = pkgs.callPackage ./machines/aibox/rocm10-runtime.nix {};
    };

    /*
    The hand-written assertion files, as flake checks (§2.6) — `ls common/check-*.nix` plus
    `machines/gw/lib/check-*.nix` is the list, and `just check-eval` runs the same ones.

    They are plain functions rather than modules — `nix eval --impure --raw -f
    <file>` runs them, which is what `just check` does because that form *prints*
    which record is wrong — and until now nothing but that recipe ran them, so CI or
    a stranger typing `nix flake check` got a green light on a tree whose network
    tables disagreed.

    Each one returns the string `"ok\n"` or throws with the finding, and the check
    below relies on that: forcing the value at *evaluation* is the test, so the check
    runs under `nix flake check --no-build` (no derivation is built and none needs
    to be — the derivation is one line of text, and on the router that difference is
    the whole rule about not compiling here).  The four entry points are then:
    `nix flake check` (this), `just check` (the same calls, with the message), and —
    for the network tables only — the module assertion in
    `machines/gw/lib/assert-network-tables.nix`, which is what stops a router being
    *built* from tables that disagree.  `"ok\n"` is the seam between them: if a
    checker ever returns the failures as a list instead of throwing, all of the
    comparisons change together.
    */
    checks.${system} = let
      # Force the checker and wrap its verdict in something `nix flake check` accepts.
      asCheck = name: report:
        assert (report == "ok\n");
          pkgs.runCommand "check-${name}" {__evalCheck = true;} ''
            printf '%s\n' '${name}: assertions hold' > $out
          '';
    in {
      # common/vlans.nix <-> common/dns-records.nix <-> the ACL in common/config.nix:
      # a VLAN id that is not in the first table or one address claimed twice is a
      # client that gets the wrong address rather than a build failure.
      network-tables = asCheck "network-tables" (import ./machines/gw/lib/check-network-tables.nix);

      # Every hand-maintained list of the fleet's machines — the `just` recipes' whitelists
      # and `all)` loops, `just known-hosts`' address list, the router's `--servers`,
      # services1's scrape rows, `common/ssh-hop.nix`, and the network-table check's own
      # `HOSTS.<name>` list — knows about every machine in `flake.nix`.  Added with
      # `services4` on 2026-12-03, after the exercise of writing its name into nine files by
      # hand; `common/check-machine-lists.nix`'s header states what a green run does not prove.
      machine-lists = asCheck "machine-lists" (import ./common/check-machine-lists.nix);

      # The klippy/print state tables read out of crates/moonraker-exporter still match
      # the Grafana value mappings and the Prometheus alert numbers generated from them.
      printer-states = asCheck "printer-states" (import ./common/check-printer-states.nix);

      # The instructions themselves: every `just <name>`, repo path and docs link in
      # AGENTS.md/README.md/justfile resolves to something that exists, and AGENTS.md
      # never describes the router as a shadow.  The one check here that can go red with
      # no code touched at all — which is exactly how `just dns-sync-sync` survived in
      # rule 14 for months after the recipe was deleted.
      doc-pointers = asCheck "doc-pointers" (import ./common/check-doc-pointers.nix);

      # Every `*.md` in the tree: one line per paragraph, no forced break, no glued heading,
      # list or fence, no ragged table, no unclosed fence (AGENTS.md rule 34).  It is here as
      # well as in `just check-eval` for the same reason as the others — a stranger typing
      # `nix flake check` must not get a green light on a tree whose documentation is
      # hand-wrapped again, because the next person to edit such a file pays for it in a diff
      # that hides a one-word change inside nine reflowed lines.
      markdown = asCheck "markdown" (import ./common/check-markdown.nix);

      # The 802.15.4 radios: exactly one Zigbee coordinator, at most one Thread radio, no two
      # rows claiming one USB node, every plugged-in dongle named by its /dev/serial/by-id path,
      # and Thread's IEEE 802.15.4 channel far enough from the Zigbee channel to be a different
      # network on the same 2.4 GHz.  The race this refuses is one the flake can *cause* — a
      # Thread radio named by number becomes the Zigbee coordinator on the next reboot, both
      # stacks start green, and the space's Zigbee mesh stops being maintained.  Same list as
      # the module assertions in `machines/services1/services/thread-router.nix` and
      # `machines/services1/services/matter-server.nix`, one implementation in
      # `common/radio-tables.nix`.
      radio-tables = asCheck "radio-tables" (import ./common/check-radio-tables.nix);

      # The rows `llm-hub` asks (`common/llm-hub-endpoints.nix`) against the two tables that
      # decide whether asking is possible: every row's name resolves at the front door
      # (`common/int-dns.nix`), is served by a door row (`common/front-door.nix`), and has
      # the engine key injected there — because the hub holds no credential of its own
      # (rule 31), so a row without `strataBearer` reads as a dead engine rather than as a
      # 401. Same implementation as the module assertion in
      # `machines/services1/services/llm-hub.nix` and the `just check-eval` step.
      llm-hub-endpoints = asCheck "llm-hub-endpoints" (import ./common/check-llm-hub-endpoints.nix);

      # The router's menu (`common/llm-plans.nix`) against the machine, door and DNS tables, and
      # against each box's own pack file (`machines/<box>/llm-node-packs.nix"). Same shape as
      # the row above, and the reason is the same: the menu offering a pack a box cannot load
      # is invisible on the page and fatal on the request path.
      llm-plans = asCheck "llm-plans" (import ./common/check-llm-plans.nix);

      # The voice assistant's device boundary: the turn logic still knows nothing about what kind
      # of hardware it is bolted to, and the adapters in `crates/voice-assistant/src/drivers/`
      # still exist to know it on its behalf.  Guards an architecture, not a data table — the
      # point is that the next microphone (a different camera, an ESP32, a phone) is a new
      # `drivers/` module and a row in the unit, never an edit to the turn logic.
      platform-boundary = asCheck "platform-boundary" (import ./common/check-platform-boundary.nix);

      # The document `crates/census` reads, rendered from the tables it compares against the
      # wire: every `*.int` name has a door row (rule 24's pair), every `answeredBy` socket
      # name is `exempt` and has a port to dial, every host-key label names a machine
      # `hosts.nix` answers, `localPrefixes` is non-empty and both `addn-hosts` bodies
      # parse.  A malformed row would make a verdict *wrong* rather than the build fail,
      # which is the failure `common/check-census-rows.nix`'s header argues for refusing.
      # AGENTS.md rules 8 and 21: no `builtins.getFlake` fed a path literal in any `*.nix` or
      # `*.just` in the tree — a `path:` flake reference copies the whole 7.7 GB working tree
      # into the store while holding the big lock, which is the exact cost measured on
      # 2026-12-15 when one was typed by hand for an attribute that did not exist. The store-path
      # escape hatch from `docs/nix-dev-workflow.md` matches none of the needles; the guard's
      # header owns the receipt and what a green run does not prove (it cannot police a shell).
      eval-hygiene = asCheck "eval-hygiene" (import ./common/check-eval-hygiene.nix);

      census-rows = asCheck "census-rows" (import ./common/check-census-rows.nix);

      # The Night Warden's rule table and action table as rendered from the tables: a rule that can
      # only ever answer `ok` (a source that yields nothing for the box), a rule URL outside the
      # network's own prefixes, a `file://` rule naming a path no module renders, a wake row that is a
      # reservation MAC rather than the physical NIC's, a restart action whose unit is on its own deny
      # list, and a rule that grants itself a verb. Pure evaluation, so it runs on the router, which is
      # the machine `docs/nix-dev-workflow.md` refuses a build on — the same reason `census-rows` is
      # here (`common/check-warden-rules.nix`'s header owns the argument).
      night-warden-rules = asCheck "night-warden-rules" (import ./common/check-warden-rules.nix);
      # The rows `crates/night-audit` asks, against the same tables: a row that can only answer `ok`
      # or `unknown`, a URL outside the network's own prefixes, a `file` row naming a path no module
      # renders, the pin row's expectation being a hand-typed number instead of the pin table's size, a
      # load threshold that is not the shared factor's consequence for this box, a scheme `evidence.rs`
      # has no arm for, and a table that carries an action half this crate must not have.
      night-audit-questions = asCheck "night-audit-questions" (import ./common/check-audit-questions.nix);

      # Every native member's calls into the shared crates (`json::`, `http::`, `llm::`, `service::`,
      # `web::`, `mcp::`, `ctime::`) against those crates' `pub fn` arities — a signature moved under a
      # caller is refused here, on the box that has no `cargo` (AGENTS.md rule 22), rather than only at
      # the deploy that builds. Pure evaluation (`common/check-crate-apis.nix`), so it runs on `gw`.
      crate-apis = asCheck "crate-apis" (import ./common/check-crate-apis.nix);

      # gw's netd configuration as rendered from the tables: the projection drops
      # nothing (a VLAN range with no pool, a front-door name with no record, a
      # reservation with no identifier).  Pure evaluation, so it runs on the router
      # — which is the machine that will hand the document to the daemon
      # (`docs/netd-2026-11-26.md`).  The daemon's own schema rules are its
      # `netd check`, run at build time by `common/netd/module.nix`.
      netd-config = asCheck "netd-config" (import ./machines/gw/lib/check-netd-config.nix);
    };

    # `nix develop`
    #
    /*
    Two shells, split by the one thing that has to be *compiled* (§2.4).

    `default` builds nothing: every package in it is substituted from the binary
    cache, including the whole Rust toolchain (the stable `rust-bin` set is prebuilt,
    and `lld` is nixpkgs').  `wasm` adds `CRANE.wasmBindgenCli`, which is the pinned
    wasm-bindgen 0.2.128 the four Dioxus bundles need and — because it is a cargo
    build of a crates.io tree — the only package in this file that compiles.  On a box
    that has never built a SPA, `nix develop` used to mean "compile Rust": fine on
    aibox, and on 2026-10-21 it put four `rustc` processes on gw, started by
    `just check` → `fmt-check` → `nix develop`, on the box that answers DNS for the
    whole network.

    `just check` skipping its build-shaped steps on gw, `_build-host-guard` refusing the
    others there, and `nix.settings.max-jobs = 2` plus a capped build cgroup closed that
    accident (machines/gw/default.nix — gw no longer delegates to anything, so the bound
    is the mechanism).  The shell stays split because the point was never where the
    compile happens, it is that "give me a shell" should not be a build at all.  So:
    `nix develop` for cargo/rustc/clippy/just/alejandra/node, and
    `nix develop .#wasm` — which the SPA recipes in the justfile ask for by name —
    when you are building a bundle.  Note this does not make
    `nix flake check` cheap: it still builds `packages.strata`, `strata-cuda`,
    `whisper-ws` and any devShell it is given, which is why the gate in this repo is
    `just check` (`--no-build`) and not the bare flake idiom.
    */
    devShells.${system} = let
      rust = pkgs.rust.packages.stable;
      CRANE = import ./common/crane.nix {
        inherit pkgs;
        crane = flakeInputs.crane;
      };
      # In-repo path dependencies (common-rs/, frontend/dto) are git-ignored symlinks;
      # cargo needs them, the Nix build does not.  Run the working-tree copy, not the
      # one copied into the shell's store path.
      linkHook = ''
        if [ -f ./common/shared-rs-links.sh ]; then
            bash ./common/shared-rs-links.sh >/dev/null
        fi
      '';
      basePackages = [
        rust.rustc
        rust.cargo
        rust.rustfmt
        rust.clippy
        pkgs.lld
        pkgs.just
        pkgs.git
        pkgs.jq
        # Nix formatter for the whole tree (`just fmt`); the repo standard is
        # alejandra — see .zed/settings.json and the justfile.  `nix fmt` takes it from
        # the flake's `formatter` instead, which is why `just fmt` and `just check`
        # work with no shell at all.
        pkgs.alejandra
        # node is needed by the headless-browser test suites (Playwright is driven by node;
        # its browser binaries come from nixpkgs, not from Playwright's own download).
        pkgs.nodejs
        # handy for debugging (zip/struct inspection of generated archives, etc.)
        pkgs.python3
      ];
    in {
      default = pkgs.mkShell {
        packages = basePackages;
        shellHook = linkHook;
      };

      # The SPA build toolchain: everything in `default` plus the *pinned* wasm
      # bindgen.  Not `pkgs.wasm-bindgen-cli`: the SPAs are pinned to wasm-bindgen
      # 0.2.128 in their Cargo.locks and the bindgen *schema* must match the CLI
      # version exactly, so nixpkgs' 0.2.121 would refuse to process the output.  This
      # is the same derivation common/crane.nix uses to build the bundles the flake
      # embeds, which is also why the local `dist/` and the deployed one agree — and
      # why entering this shell on a cold box compiles for a few minutes.
      #
      # The stable toolchain already ships the wasm32-unknown-unknown std library, so
      # `cargo build --target wasm32-unknown-unknown` needs no rustup and no network;
      # `lld` above is the wasm-ld.  `dist/` is git-ignored and rebuilt by the flake:
      # `just build-frontend [crate]`, or
      # `cd crates/frigate-monitor/frontend && nix develop .#wasm --command bash build.sh`.
      wasm = pkgs.mkShell {
        packages = basePackages ++ [CRANE.wasmBindgenCli];
        shellHook = linkHook;
      };
    };
  };
}
