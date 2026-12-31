# `llm-node`: let `gw`'s inference router put **one of this box's packs** on the RTX 3060.
#
# services2 has one 12 GiB card and two packs that each want all of it. Measured 2026-11-30:
# the Coder pack occupies the card and streams its arena from RAM
# (`machines/services2/STRATA.md`), and Strata's `SQ-10` Inkling pack puts all 3,072 experts
# in VRAM with **1,814 MiB** of the 11.7 GiB left. There is no configuration in which both
# are resident, so "offer both" means "move the card", and moving it is this module.
#
# **Amended 2026-12-12: the second engine on this card is gone.** Magnitude (`./magnitude.nix`,
# `./magnitude-monitor.nix`, `crates/magnitude-monitor`) is removed, and until then it was the only
# unit with `wantedBy = multi-user.target`, so boot loaded a model because of a module that was not
# this one. `systemd.services.llm-node-warm`, below, is now the unit that loads a pack at boot, and
# `./llm-node-packs.nix`'s `default = true` row is the pack it names. The head-to-head numbers that
# made the decision are in `machines/services2/STRATA.md`, "Retired engines".
#
# ## What is *not* changed, and that is the point
#
# `./strata.nix` and its `strata.service` are untouched: still root, still its own state
# dir, still `Restart = always`, still the `ConditionPathExists` on the pack index, still
# every restart decision `STRATA.md` measured. For the Coder pack this module declares a
# **unit**, not a command, and the controller (`crates/llm-node`) *yields* the card to that
# unit and takes it back. So the failure mode of a broken controller is that Inkling cannot
# be loaded — and pi, the Slack bot and the voice assistant keep the endpoint they have
# always had, supervised by init, exactly as they were before this file existed. The
# alternative (the node owns both engines, `strata.service` off at boot) would have made a
# new program a dependency of the network's busiest inference path and required both halves
# to be switched together or booted the box with two engines on one card or none.
#
# ## How `gw` reaches this box, and how far it can go
#
# One accepted key, with `restrict` and a **forced command**: the only program it can ever run
# is `/etc/llm-node/ctl`, which accepts three verbs and three pack ids and executes nothing else.
# `restrict` kills forwarding, pty, agent, X11 and user rc; the forced command kills choice.
# It is a deliberate deviation from "re-use the agent hop key", and rule 33 is the reason — the
# hop key is root on every machine on the LAN, and the router should hold something narrower.
# See `common/llm-hub-identity.nix`.
#
# **The account is the operator's, and the controller runs through `sudo -n`.** Not by
# preference: root's `authorized_keys` on this box is not a file any module writes — it is
# seeded by `/etc/tmpfiles.d/ssh-root-provision.conf` from the sops secret
# `ssh.authorized_keys.root` with an `f^` rule, and both attempts to add a key there produced
# nothing at all (the key was absent from the built system; the file did not exist after a
# successful switch). It has to be measured rather than assumed, because the failure mode is a
# deploy that reports success.
#
# The engines run as root and the model files sit under a `0700` home, so the process that
# starts them still has to be root — hence `sudo -n` inside the wrapper, which that account has
# already. **So the account is not the boundary and the wrapper is**, and the honest comparison
# is with the hop key rather than with a perfect design: this key reaches one account on one box
# and can execute one file that knows three verbs, where the hop key is a root shell everywhere.
#
# ## Two things to re-verify before trusting a fresh box
#
# The model data is outside the store like every other pack here (`STRATA.md` owns that
# argument: it survives parking, GC and bumps because nothing hashes it), so the module
# cannot prove it is there — and a load that fails on a missing 10 GB file is a slow,
# confusing failure. Check with:
#
#   sha256sum /home/leigh-admin/Models/Inkling-2-Mini-Strata/Inkling-2-Mini-SQ-10.strata
#     # must print the digest pinned in ./llm-node-packs.nix
#   sudo -u root /run/current-system/sw/bin/llm-node packs        # what this box offers
#   sudo -u root /run/current-system/sw/bin/llm-node ensure inkling-2-mini
#   curl -s -m 60 http://10.3.1.21:8080/v1/models                 # and what answers
#
# and hand the router nothing until the last two agree.
{
  config,
  lib,
  pkgs,
  CRANE,
  flakeInputs,
  ...
}: let
  cfg = config.infra.llmNode;
  PACKS = import ./llm-node-packs.nix;
  ID = import ../../common/llm-hub-identity.nix;
  HOSTS = import ../../common/hosts.nix;

  # The Inkling engine: the *same* package file services2's Coder engine is built from, with
  # its own pinned input (`flakeInputs."strata-inkling"`, which the flake puts in every
  # module's arguments) and the target list upstream needs to build at all. Both halves of
  # the override are explained at `flake.nix`'s `packages.strata-inkling-cuda`, where the
  # same derivation is exposed for building on its own — the `undefined reference to
  # strata::kernels::cpu::expert_layout()` link failure of the unguarded `pinned_shared_test`
  # is the reason the targets are named, and `strata`/`strata-device` must stay in the list
  # because the install phase installs them unconditionally.
  inklingPkg =
    (pkgs.callPackage ./strata-package.nix {
      src = flakeInputs."strata-inkling";
    }).overrideAttrs
    (final: prev: {
      makeFlags = ["strata" "strata-device" "strata-inkling"];
      postInstall = (prev.postInstall or "") + "\nfor b in strata-inkling; do f=$(find . -name \"$b\" -type f | head -1); if [ -n \"$f\" ]; then install -Dm755 \"$f\" \"$out/bin/$b\"; fi; done\n";
    });

  P = PACKS.packs;
  ink = P."inkling-2-mini";
  # q4b = P."qwen4-35b-a3b-balanced";
  q20 = P."qwen3.8-flash-next-q2_0";
  ik = P."qwen4-35b-a3b-unsloth-ud-iq2_xs";
  muse = P."muse-glimmer-1.5-30b";
  gsq = P."qwen4-35b-a3b-gsq-rco-iq3_xxs";

  # The pinned Betelgeuse release, packaged from the release archive rather than a
  # moving source branch. Its model files stay in `./llm-node-packs.nix`.
  betelgeusePkg = pkgs.callPackage ./betelgeuse-package.nix {};

  # The `ik_llama.cpp` engine for the 131K Qwen4 row: the flake's own pinned input
  # built by `./ik-llama-package.nix`, exactly as `.#ik-llama-cuda` builds it at the top
  # level — the same `pkgs` (services2's `cudaSupport = true` set), the same CUDA 13.0
  # package set, so one derivation and one 36-minute build, not two. Read the package
  # header for the arch pin and the linker flag before touching the input.
  ikPkg = pkgs.callPackage ./ik-llama-package.nix {
    src = flakeInputs.ik-llama;
    cudaPackages = pkgs.cudaPackages_13_0;
  };

  # The standalone Qwen4 host, on the CUDA backend — the build shape that makes
  # `STRATA_Q4_OPT` real (see ./strata-q4lite-package.nix's header for the gate and the 1-vs-0
  # measurement). Passing the CUDA 13.0 `backendStdenv` is the same line `./strata.nix:81-82`
  # passes for the Coder engine, for the same reason: it is what lets nvcc use a gcc it
  # supports. `flakeInputs.strata` is the same bleeding-edge input `./strata.nix` builds from,
  # so one bump moves both engines on this box.
  q4Pkg = pkgs.callPackage ./strata-q4lite-package.nix {
    src = flakeInputs.strata;
    stdenv = pkgs.cudaPackages_13_0.backendStdenv;
    cudaPackages = pkgs.cudaPackages_13_0;
  };

  # The API key the engine demands. Read the *build-time* form, which is what
  # `./strata.nix` does for the same engine on the same port for the same reason (its header
  # has the full argument, including why the value is written into JSON unescaped). It is
  # gated by name through `infra.buildTimeSecrets`; a pack that needs no key is not a reason
  # to widen who can read this one.
  apiKey = builtins.readFile (config.sopsSecretText "strata_api_key");

  # The `ik_llama.cpp` engine takes the key as a *file*, not as an argv value:
  # `--api-key <value>` would put the secret in every `ps` output on the box, and
  # `--api-key-file` is the fork's own option (`common.cpp`). The file is a store path, so
  # the exposure class is the same one the Strata configs already accept — the value is
  # written into a `pkgs.writeText` output by every row here — and the gate is
  # `infra.buildTimeSecrets`, not the path's mode.
  apiKeyFile = pkgs.writeText "llm-node-api-key" apiKey;

  # The Inkling run config, in the shape `terminal/serve/server.py` reads — the same file
  # shape `./strata.nix` renders for the Coder pack, and with the same `allowed_hosts`, since
  # both engines take the card in turn and answer the *same* front-door name on the same
  # port. `arch = "inkling2_loop"` is what selects the looped-MoE engine inside the server,
  # and `model_name` is the pack's id from `./llm-node-packs.nix`: **not** a display name and
  # not free. `common/llm-plans.nix` joins the menu to what an engine reports by matching the
  # pack id against the reported model id, so renaming this string deletes a row from the
  # menu while leaving the box perfectly healthy — the drift `docs/pi-agent-models.md` is
  # about, in the one place this feature could still produce it.
  inklingConfig = pkgs.writeText "llm-node-inkling.json" (
    builtins.toJSON {
      arch = "inkling2_loop";
      exe = "${inklingPkg}/bin/strata-inkling";
      args = [
        "--native"
        "${ink.packDir}/${ink.packFile}"
        # 64K, not the 128K the pack asks for, and `k8v8` rather than the default fp16.
        # On a 12 GiB card the auto host-KV offload left only ~6.6K tokens of KV resident
        # and mapped 124K of context's KV into system RAM, which is the path upstream
        # Niko1221/Strata#6789 reports as a decode collapse on this exact card and pack
        # (6.0 -> 28-38 tok/s from these two flags). The pack does not get shorter; the
        # conversation gets a budget, and the alternative is a card that spends its time
        # shuttling KV over PCIe instead of generating.
        "--max-context"
        "65536"
        "--kv"
        "k8v8"
        # Two slots. With one, any side request (a title, a summary, another tab) replaces
        # the parked conversation and the next turn re-reads the whole history — upstream
        # #7083 and `docs/BATCHING.md` say the same thing, and `/props` on this engine
        # reported `total_slots: 1` until now. Costs ~164 MiB of VRAM per upstream.
        "--parallel"
        "2"
        "--draft"
        "auto"
        # Measured on this card 2026-11-30: 41.1 tok/s with no drafter, 56.2 with DSpark,
        # 78.9 with DSpark and `--turbo-max`. DSpark is selected by the environment, not by
        # `--draft` alone (see `env` below), which is why both are here.
        "--turbo-max"
        # Pictures, when the shard is beside the pack: measured 2026-11-30 on this card with
        # the reader on the CPU (upstream's own rule gives the CPU reader every card under
        # 24 GiB — the GPU reader would keep 1–1.4 GiB the experts are using), 5.0 s for a
        # 224×224 picture end to end, correct answer. Drop the two flags if the file is not
        # there; the engine then serves text and says so at start.
        "--vision"
        "${ink.packDir}/${ink.visionFile}"
        "--vision-reader"
        "cpu"
      ];
      # The server counts slots from these args (`--batch|--slots|--parallel`), so the
      # config has to agree with them rather than be the place that wishes it.
      parallel = 2;
      cwd = "${ink.packDir}";
      tokenizer = "${ink.packDir}";
      model_name = "inkling-2-mini";
      log = ink.log;
      allowed_hosts = [
        "10.3.1.21"
        "services2"
        "services2.int.leighhack.org"
        "strata-services2.int.leighhack.org"
      ];
      api_key = apiKey;
      # The driver's `libcuda.so.1`, which NixOS exposes here and the CUDA runtime looks for
      # on `LD_LIBRARY_PATH` — the same line and the same reason as `./strata.nix`.
      lib_dirs = ["/run/opengl-driver/lib"];
      env.CUDA_VISIBLE_DEVICES = "0";
      # Not flags: this engine reads them from the environment.
      #   STRATA_INK_DRAFTER      selects the DSpark drafter (`--draft auto` does not pick it,
      #                           which is why the 41 tok/s we measured had no drafter in it).
      #   STRATA_INKLING_SHARED_PREFIX  the prompt-checkpoint reuse for a *new* request that
      #                           shares a prefix with an earlier one (upstream #6764); off by
      #                           default, and without it only an exact continuation is reused.
      env.STRATA_INK_DRAFTER = "dspark";
      env.STRATA_INKLING_SHARED_PREFIX = "1";
    }
  );

  # The serve layer for the Qwen4 pack. **`strata-server` does not exist in
  # ./strata-q4lite-package.nix** — that derivation installs only `bin/strata-q4-lite`, exactly
  # as `machines/aibox/strata-q4lite-package.nix` states ("The serve layer is NOT here:
  # `strata-server` (python -m serve.server) still comes from ./strata-package.nix"). Pointing
  # the argv at `${q4Pkg}/bin/strata-server` therefore fails at the *start*, after the router
  # has already stopped `strata.service`: `llm-node: cannot start qwen4-35b-a3b-compact:
  # /nix/store/...-strata-q4-lite-cuda-unstable/bin/strata-server: No such file or directory`
  # (measured 2026-12-06 by asking `llm-node ensure` for it, which is also the only way to see
  # it — the menu, the guard and `/health` all stay green). So the serve layer is the same CUDA
  # `./strata-package.nix` `./strata.nix` builds from the same input, and `q4Pkg` appears only
  # as the config's `exe`.
  strataPkg = pkgs.callPackage ./strata-package.nix {
    src = flakeInputs.strata;
    stdenv = pkgs.cudaPackages_13_0.backendStdenv;
    cudaPackages = pkgs.cudaPackages_13_0;
    # The Qwen4 packs' serve layer is this package's (see the argv below), and it is the only
    # one of the two `strata-package.nix` instantiations that carries a serve patch. The engine
    # cache is separate: `strata-q4lite-conversation-cache.patch` gives the binary its host-RAM
    # snapshots, and these env vars are its admission settings.
    # `machines/services2/patches/strata-qwen4-reuse.patch` and `./strata-package.nix`'s
    # `serveRoot` own the whole argument. The same list in `./strata.nix:79` is what keeps the
    # two instantiations one derivation (one engine build) instead of two.
    servePatches = [
      ./patches/strata-qwen4-reuse.patch
      # A thinking request that asks for greedy decoding gets the model card instead
      # (`qwen4exp_q4_lite`'s card forbids it; greedy replays the same plan and tool call
      # forever). Off unless STRATA_CARD_WINS_GREEDY=1, which ./llm-node.nix sets for this pack.
      ./patches/strata-qwen4-card-wins-greedy.patch
      # `reasoning_loop_recovery: "recover"` looked for the *xhigh* effort sentence, so at the
      # default effort (high) it found nothing and did nothing: coverage 1.0, recoveries 0, and
      # every loop ran to the 24,576-token budget (upstream #8669). This finds the sentence the
      # template actually wrote, and stops re-applying the presence penalty the card forbids in
      # thinking. Both call sites name the same three patches so the package builds once.
      ./patches/strata-qwen4-loop-recovery.patch
    ];
  };

  # The main GGUF engine at Qwen4's geometry. This is a separate instantiation from
  # `strataPkg`: the Coder engine keeps its default geometry, and the GSQ pack needs
  # `q4_lite`. The serve layer is upstream's, without the standalone q4-lite patches.
  strataQ4Pkg = pkgs.callPackage ./strata-package.nix {
    src = flakeInputs.strata;
    geometry = "q4_lite";
    stdenv = pkgs.cudaPackages_13_0.backendStdenv;
    cudaPackages = pkgs.cudaPackages_13_0;
  };

  gsqConfig = import ./llm-node-gsq-config.nix {
    inherit lib pkgs strataQ4Pkg apiKey;
    gsq = gsq;
  };

  # The Qwen4 run config. `arch = "qwen4exp_q4_lite"` is what routes the start through the
  # serve layer's `qwen4_kind` (`qwen4_family.ARCH`, the same word as the shape's feed family),
  # and that translation owns the argv: `qwen4_mtp` becomes `--mtp <file> --spec 2`, and a flag
  # the engine does not know is dropped with a log line rather than an exit 2 — which is why
  # `--max-ctx` lives in `args` (a `STRATA_BUILD_FLAGS` name) and the drafter does not.
  #
  # `--max-ctx 262144` is the measured ceiling on this card, and it was measured with the drafter off: the
  # earlier 65536 here was the drafter's wall, not the card's. With MTP on at the engine's own floor, 131072 died
  # at `MTP init: cudaMalloc (MTP scratch + KV): out of memory` and a 28k prompt at `gdn_run(conv): out of memory`;
  # with the drafter off the reserve leaves room for the int8 KV, and 216,826 prompt tokens answer with a 4,000-token
  # completion (./llm-node-packs.nix, and `machines/services2/STRATA.md` for the bisect). The reserve in the args
  # below is what buys that room, and it is a dial rather than a fact about the card: 384 MiB measured faster than
  # the 640 MiB default on 2026-12-12, and arming the drafter takes that floor back — 1439 MiB printed on this
  # box — which is why the drafter and this window cannot both be on the row.
  # One builder, two tiers. `pack`, `maxCtx`, `modelName` and `log` are the only things that
  # differ between Compact and Balanced; everything else below is the measured argument for the
  # *engine and the card*, and a second copy of it would be two engines with the same name and
  # different behaviour (`docs/pi-agent-models.md` is the drift this avoids).
  qwen4ConfigFor = {
    pack,
    maxCtx,
    modelName,
    log,
  }:
    pkgs.writeText "llm-node-${modelName}.json" (
      builtins.toJSON {
        arch = "qwen4exp_q4_lite";
        exe = "${q4Pkg}/bin/strata-q4-lite";
        args = [
          "--model"
          "${pack.packDir}/${pack.packFile}"
          "--ple-gguf"
          "${pack.packDir}/${pack.pleFile}"
          "--max-ctx"
          maxCtx
          # **`int8`, not `q4_0` — `q4_0` corrupts memory on this engine build.** It was put here on
          # the theory that halving the KV mapping (1.29 -> 0.70 GiB) was the second half of what
          # bought 262144; it was not, and it faults. With `q4_0` at 131072 or 262144 a ~108k-token
          # prompt prefills and then dies mid-generation at `forward: logits D2H: an illegal memory
          # access was encountered` -> HTTP 400 (3/3 reproducible, 123 s in), while `int8` answers the
          # same request. A prefill-only probe cannot see it: `q4_0` clears admission for 235,748
          # tokens when the answer asked for is 48 long, because the fault is in the decode path.
          "--kv"
          "int8"
          # **`--vram-reserve 384` is the one dial on this row that moved decode.** The engine's own floor is
          # 640 MiB (`q4_main.cpp:102`) and writing a smaller one is the documented override ("An explicit
          # --vram-reserve is the person's and is left as given", `q4_main.cpp:459`). It is honoured: with it the
          # start line reads `q4lite tier: 8166 of 18640 MiB of experts on the card (41.0 %), floor 384 MiB`,
          # without it `7910 of 18640 MiB ... floor 640 MiB`. Measured 2026-12-12, one switch per arm, four reps
          # each, same pack and engine: a 900-token generation ran **43.2 / 45.4 / 47.3 / 46.2 tok/s** at 384
          # against **28.9 / 30.9 / 30.6 / 29.9** at 640, while the harness's 200-token decode stayed in the box's
          # usual spread either way (22.7-25.7 against 23.3-25.7). The gain is in long generations, which is what
          # an agent turn is. It is not free: that 384 MiB is where the elastic KV and the forward graphs go when
          # they grow, so a load that dies at long context is this line's failure mode, not the pack's.
          # Re-verify after a switch with:
          #   grep -a 'q4lite tier:' /var/lib/llm-node/qwen4-balanced.log | tail -1
          "--vram-reserve"
          "384"
        ];
        # **No `sampling` block, and that is the fix: the model card's table now has a key for
        # this row's `arch`, and it is per thinking state — which a static block cannot be.** The
        # block that used to sit here (77be0d4) was written when `MODEL_CARD_SAMPLING` had no entry
        # for `qwen4exp_q4_lite`; at pin `7f7dda38` it does (`serve/server_parts/http_api.py:672`),
        # and what it says is `qwen4_dialect.SAMPLING_THINKING` = temperature 1.0, top_p 0.95,
        # top_k 20, **presence_penalty 0.0**, against `SAMPLING_NON_THINKING` = 0.7 / 0.8 / 20 with
        # presence 1.5. The card's 1.5 belongs to the *non-thinking* half only, and a `sampling`
        # block applies to every request, so the old block pushed a penalty into thinking that the
        # card does not want and withheld it from the instruct half that does. Precedence is why
        # deleting it is the fix (`asks_greedy(*layers)`: the request, the Chat settings, then this
        # block, and only then the table) — a config block **beats** the card.
        # What a presence penalty does to a stuck thinking turn is not "stop it": it raises the cost
        # of the exact tokens, so the model says the same thing again in other words and the cycle
        # gets *longer* — the live report this answers ("looping, but the loops are bigger now").
        # Read back with no `sampling defaults from the config:` banner line, the `GEN` line
        # carrying `temperature=1.0` (sampled, not greedy), and two identical requests answering
        # differently — the determinism test that a log line cannot fake.
        # The fuse, and which way it points. `serve/server.py:9941` reads `reasoning_loop_recovery`
        # (#728) as `false` (the default: run the loop to `max_tokens`, `finish_reason: "length"`) |
        # `"stop"` | `"recover"`. `"recover"` over `"stop"` is a measured choice, not a preference: the
        # live session on this row logged `think=7377 hmm=639 stop=length` while `"stop"` was armed --
        # the guard missed a long-period cycle (`Niko1221/Strata-xeno#199`, `#216`: a 1,466-char-period
        # thinking loop "neither loop-guard rule sees") and the reasoning was discarded anyway, which is
        # the worst of both outcomes: no answer *and* the thinking lost. The two paths differ in the
        # source: `:6413` branches on `== "stop"`, while the `:6502` log names the other one
        # "instruction (reasoning_loop_recovery)" -- so `"recover"` injects an instruction and leaves
        # the request's thinking budget whole, which is the requirement here: **nothing caps or
        # truncates the reasoning, so no intelligence is traded for a faster failure.** What this
        # deploy *is* the measurement of is that injected instruction's quality, read off the session
        # transcript -- filler count per turn, `stopReason` (`toolUse`/`stop` rather than `length`),
        # and `thinking` length -- rather than from a cap's arithmetic. Re-verify with:
        #   sudo grep -oE 'reasoning_loop_recovery[^ ]*' /var/lib/llm-node/qwen4.log | tail
        # and the per-turn `thinking` lengths in ~/.pi/agent/sessions/<this cwd>/*.jsonl.
        reasoning_loop_recovery = "recover";
        cwd = "${pack.packDir}";
        # The CONVERTED directory, which serve regenerates into — writable, and outside the
        # store (machines/aibox/STRATA.md's tokenizer trap).
        tokenizer = "${pack.packDir}/${pack.tokenizerDir}";
        # The pack id from ./llm-node-packs.nix: the menu's join key, not a display name.
        model_name = modelName;
        log = log;
        # The same names as the other two packs: all three answer one front-door name on one
        # port, so the door's `strata-services2.int` row serves whichever holds the card.
        allowed_hosts = [
          "10.3.1.21"
          "services2"
          "services2.int.leighhack.org"
          "strata-services2.int.leighhack.org"
        ];
        api_key = apiKey;
        lib_dirs = ["/run/opengl-driver/lib"];
        # **The drafter is off, and this time that is a measurement, not an inheritance.** Three arms, one box,
        # one switch each, four reps each (2026-12-12), same pack, same engine pin, same 900-token generation:
        #   drafter on  -- draft 381/801 accepted, decode **13.1 / 13.8 / 13.7 / 14.8 tok/s**
        #   drafter off -- draft 0/0,                decode **45.3 / 48.9 / 47.0 / 46.3 tok/s**
        # The mechanism is in the tier line, not in the drafter's quality. Giving the engine a drafter makes it
        # take back its reserve floor (`q4_mtp_reserve.hpp`: reserve = scratch + KV + weights 203 + experts 254 +
        # graphs 350 + margin 143, **never below 1000**, and at `--max-ctx 262144` the arena term alone is 489 MiB,
        # so the floor printed on this box was **1439 MiB**), and the experts give up a GiB to pay for it:
        # `7112 of 18640 MiB of experts on the card (36.4 %)` with the drafter, `8166 ... (41.0 %)` without. On a
        # card whose decode is already the PCIe link (the 2026-12-08 section of ./STRATA.md), trading expert
        # residency for drafts goes the wrong way: the drafts arrived, 47 % of them were accepted, and the box
        # still ran three times slower. Upstream's own lane table puts the 3060 at 1.08-1.12x, the smallest of the
        # three cards it measured, and its #8080 measured MTP-on making a 12 GB CUDA card 15-55 % slower.
        #
        # **How the drafter would have to be armed, for whoever tries it again:** through this key, never through
        # `args`. Measured the same day: writing `--mtp <file> --spec 2` into `args` produced a child argv with
        # neither, because `serve/qwen4_kind.py`'s `draft_layer_off(cfg)` is authoritative over the arguments and
        # strips `--mtp --spec --spec-min-p --batch-mtp` whenever the mode word is `off`, whatever the person
        # wrote. The strata branch appends the flags itself (`qwen4_kind.py:545-550`) when the key is present and
        # the mode is not `off`: STRATA_BUILD_FLAGS["mtp"] + STRATA_SPEC_ARGS = `--mtp FILE --spec 2`.
        # Read an arm back from the argv and from a response's `timings` (`draft_n` / `draft_n_accepted`), never
        # from the start banner:
        #   sudo tr '\0' '\n' < /proc/$(pgrep -f bin/strata-q4-lite | head -1)/cmdline | grep -E '^--'
        qwen4_mtp = "${pack.packDir}/${pack.mtpFile}";
        qwen4_mtp_mode = "off";
        env.CUDA_VISIBLE_DEVICES = "0";
        # The q4-lite engine reads these itself.  Keep the same admission shape as
        # strata.nix: a bounded host-RAM cache, four parked slots, and a 1 GiB floor.
        env.STRATA_Q4_CONV_CACHE_MIB = "4096";
        env.STRATA_Q4_CONV_MIN_FREE_MIB = "1024";
        env.STRATA_Q4_CONV_MIN = "4096";
        env.STRATA_Q4_CONV_SLOTS = "4";
        # `--parallel` is NOT passed: `STRATA_BUILD_FLAG_READY["parallel"]` is False at this pin,
        # so the engine would reject it with exit 2, and upstream's own rule puts this card at
        # "Compact 12 GB: 1-3" slots anyway.
      }
    );

  # **Balanced: the quality row, and the boot pack since 2026-12-08.** Its experts do not fit the
  # card — the engine pins 10.15 GiB of them in RAM and keeps 8.05 GiB in VRAM — so the elastic KV
  # takes its cells out of those 8.05 GiB instead of free card memory: `0 chunks from free card
  # memory, 20 taken from the experts` on every growth, measured from 12 K prompt tokens up. The
  # window is 262144 for the same reason Compact's is: **this box's agent sessions run at 136-153 K
  # prompt tokens**, and a row that answers only to 65536 refuses exactly the turns it exists for
  # (measured: `prompt (71295 tokens) leaves no room to answer in the context (65536)`).
  # `--kv int8` for the same reason as Compact's: `q4_0` faults in decode on this engine build,
  # and `--max-ctx` does not change that.
  /*
     balancedConfig = qwen4ConfigFor {
    pack = q4b;
    maxCtx = "262144";
    modelName = "qwen4-35b-a3b-balanced";
    log = q4b.log;
  };
  */

  # **Qwen3.8-Flash-Next Q2_0 — the full 180B at 2-bit, on the file tier.** The same CUDA
  # `strata` binary `./strata.nix` runs for the Coder pack (one derivation, one engine build —
  # the same `strataPkg` call site), so the flags below are that pack's, re-sized for a model
  # four times the size on a box with 30 GiB of RAM. `./llm-node-packs.nix` owns the paths and
  # why each number is what it is; the receipts are `machines/services2/STRATA.md`, "Flash-Next
  # Q2_0 on the 3060: the 180B that does not fit, and the 12 % that lives on the NVMe".
  #
  # `--expert-profile` is `expert-profile.bin`, the **full model's** profile — never
  # `expert-profile-coder.bin`, which is the Coder fine-tune's (256 of 512 experts kept).
  # `./strata.nix:220` passes the coder one; the two are not interchangeable and the wrong one
  # is not a refusal, it is a wrong residency ranking — the experts kept page-locked are the
  # ones the ranking believes are hot (`machines/services3/strata.nix` makes the same point for
  # the same pack). Both ship in the package.
  #
  # No `--mtp` and no `vision` block: the GSQ-RCO GGUF ships no MTP head, so the drafter here is
  # the prompt-lookup (suffix) one the `--spec` window already drives (`suffix drafts: 11
  # windows, 9 of 24 drafts accepted`), and the picture path would cost a `mmproj` read beside a
  # 23.5 GiB pinned arena on a 30 GiB box. Neither is measured, so neither is claimed.
  q20Config = pkgs.writeText "llm-node-q20.json" (
    builtins.toJSON {
      # **No `arch` key, and that is the measured config.** `serve/server.py:10254` infers the
      # family from the tokenizer *only* when `arch_from_tokenizer` answers something, and for
      # this pack it answers nothing — `grep 'inferred model family' /var/lib/strata/q20.log` is
      # empty on the measured runs, so `cfg["arch"]` stayed unset and the engine took its
      # default Flash-Next path. Naming an `arch` here would be a flag nobody ran.
      exe = "${strataPkg}/bin/strata";
      args = [
        "--pack"
        q20.packDir
        "--native"
        q20.nativeGguf
        "--ple-gguf"
        q20.pleGguf
        "--expert-profile"
        "${strataPkg}/share/strata/data/expert-profile.bin"
        "--expert-cache"
        "auto"
        "--prefill"
        "auto"
        "--max-context"
        "262144"
        # `q4_0`, on the engine that has no `q4_0` fault. The Qwen4 row's warning is about the
        # `strata-q4-lite` binary's decode path (`illegal memory access` at ~108k tokens, 3/3);
        # this row starts the plain CUDA `strata`, and `./strata.nix:245` is this card's own
        # receipt that `q4_0` at 262144 is a working arm on it (990/1055, 974 @184K). It is what
        # buys the RAM: `--kv int8 --kv-resident 32768` streamed the KV off the card and won 4,754
        # expert slots (6.12 GiB) at the cost of the pinned arena (20.98 GiB, file tier 4.5 GiB,
        # 0.1 GiB of page cache) and the run (20.2–24.8 tok/s against 21.4–30.7).
        "--kv"
        "q4_0"
        # Low-RAM mode: the arena is 31.6 GiB and the card holds 4.93 GiB of it, so what the
        # complement cannot hold is read through the OS file cache rather than refused — see
        # `--resident-experts` in `machines/services3/strata.nix`, which is the same mode on a
        # box that does not need the file tier.
        "--resident-experts"
        "--spec"
        "4"
        "--spec-min-p"
        "0.5"
        # Parking, on — and the one line that makes it real. `--conversation-cache-mib 8192` is
        # a budget, not an admission: the gate is `available >= allocation + floor`, checked
        # *before* the capture, and at this row's `STRATA_RESIDENT_HEADROOM_GIB=2` the measured
        # `MemAvailable` under load is ~2 GiB (`STRATA.md`, "Deployed and measured through the
        # flake's own config": *"parking is refused on this row"*) — under upstream's 2560 MiB
        # default floor, so **every** park was refused (`skip parking (physical RAM admission;
        # … short by …)`) and one new-chat request evicted the only checkpoint the existing
        # conversation had, re-reading its whole prompt on the next turn. `1024` is this box's
        # own measured floor for the same engine and the same RAM (`./strata.nix`, 2026-11-26:
        # available 1 894-2 436 MiB, and 2560 "larger than the whole box's slack"), and the
        # excursion it permits is bounded by the gate itself. What it buys is parks up to
        # `available - 1024` — ~1 GiB, ~30K tokens at the measured 34 KiB/token; a bigger park is
        # still refused, honestly, and the lever for that one is the headroom this row refuses
        # to trade (`env.STRATA_RESIDENT_HEADROOM_GIB` below, and `STRATA.md`).
        # Re-verify after a switch with:
        #   sudo grep -aE "conversation cache: (parked|restored|skip parking)" ${q20.log} | tail
        # `4` is upstream's default, spelled rather than inherited, and costs no RAM: slots do
        # not allocate, only a park does (`./strata.nix`).
        "--conversation-cache-mib"
        "8192"
        "--conversation-cache-slots"
        "4"
        "--conversation-cache-min-tokens"
        "1024"
        "--conversation-cache-min-free-mib"
        "1024"
        # The SSD tier, spelled for the same reason `./strata.nix` spells it: the auto folder
        # requires `--pack` to sit under `<data>/packs/` and this pack is at
        # `/home/leigh-admin/Strata/pack/q20-full`, so without these lines the engine starts
        # `no SSD tier: no data folder` — dropping evicted parks instead of spilling them, a
        # silent regression. One card holds one engine at a time, so sharing the Coder pack's
        # folder is safe, and 12288 MiB is ~7 parks of the 1.7 GiB a 60K conversation costs on
        # a disk with ~115 GiB free.
        "--conversation-spill-dir"
        "/var/lib/strata/conversation-spill"
        "--conversation-spill-mib"
        "12288"
      ];
      # `/var/lib/strata`, the Coder pack's state dir, because that is the `cwd` the measured
      # runs used — the engine writes its own scratch there and nothing here needs a second one.
      cwd = "/var/lib/strata";
      tokenizer = "${q20.packDir}/tokenizer";
      # The pack id from ./llm-node-packs.nix: the menu's join key, not a display name.
      model_name = "qwen3.8-flash-next-q2_0";
      log = q20.log;
      # The same four names as every other pack on this card: all four answer one front-door
      # name on one port, so the door's `strata-services2.int` row serves whichever holds the card.
      allowed_hosts = [
        "10.3.1.21"
        "services2"
        "services2.int.leighhack.org"
        "strata-services2.int.leighhack.org"
      ];
      api_key = apiKey;
      backend = "cuda";
      lib_dirs = ["/run/opengl-driver/lib"];
      env.CUDA_VISIBLE_DEVICES = "0";
      # **The RAM margin, and the number this row refuses to trade.** The engine sizes the
      # page-locked complement as `available RAM − N GiB headroom − 0.25 GiB margin`; at `2` that
      # is `23.49 GiB` of the 26.71 GiB the GPU cache cannot hold, `file tier 3.2 GiB`, and
      # `2.5 GiB available for the page cache` — 21.4–30.7 tok/s. At `1` the complement is 24.14
      # GiB and the rate was 29.3–32.7, which is why it is written down rather than deployed: 1
      # GiB of slack above 23.5 GiB of pinned memory on a 30.7 GiB box that also runs the
      # observability stack is the margin an OOM kill takes first. Re-verify with
      # `sudo grep -a 'room for the complement\|prefill plan inputs' ${q20.log} | tail -2`.
      env.STRATA_RESIDENT_HEADROOM_GIB = "2";
    }
  );

  # **Which pack boot loads.** Read off `./llm-node-packs.nix` rather than written again here:
  # the unit below and the pack table are one fact, and a unit whose `ExecStart` names an id the
  # table does not have is the failure the assertion in `config` refuses.
  defaultPackIds = builtins.attrNames (lib.filterAttrs (id: p: p.default) P);
  defaultPackId = builtins.head defaultPackIds;

  # The packs, in the one form `crates/llm-node` reads. The Coder pack names `strata.service`.
  # Every command pack also names a generated systemd unit, so no engine inherits an ssh
  # session's cgroup. `loadMs` is the measured cold cost, shown to whoever is choosing a row
  # and never used to choose one for them.
  packRows = map (p:
    p
    // {
      unit =
        if (p.unit or "") != ""
        then p.unit
        else "llm-node-${p.id}.service";
    }) [
    {
      id = "muse-glimmer-1.5-30b";
      argv = [
        "${betelgeusePkg}/bin/bel-server"
        "-m"
        "${muse.packDir}/${muse.packFile}"
        "-c"
        "262144"
        "--parallel"
        "1"
        "--host"
        "${HOSTS.services2}"
        "--port"
        "8080"
        "-a"
        "Muse-Glimmer-1.5-30B"
        "--temp"
        "0"
        "--glimmer-mode"
        "agent"
        "--glimmer-draft"
        "${muse.packDir}/${muse.draftFile}"
        "--api-key-file"
        "${apiKeyFile}"
      ];
      stopUnits = [
        "strata.service"
      ];
      env.CUDA_VISIBLE_DEVICES = "0";
      env.LD_LIBRARY_PATH = "/run/opengl-driver/lib";
      log = muse.log;
      loadMs = muse.loadMs;
    }
    /*
       {
      id = "qwen4-35b-a3b-balanced";
      argv = [
        "${strataPkg}/bin/strata-server"
        "--engine"
        "strata"
        "--config"
        "${balancedConfig}"
        "--host"
        "${HOSTS.services2}"
        "--port"
        "8080"
      ];
      # One card, one model on it. `strata.service` is the Coder pack's unit and
      # `Restart = always` is why the *unit* has to be stopped rather than the process
      # killed: a killed engine is restarted by init mid-switch. (Until 2026-12-12 this
      # list also named `magnitude.service`, the second engine on the card.)
      stopUnits = [
        "strata.service"
      ];
      # The same two switches the Compact row carries, for the same reasons: the request line
      # is this row's permanent record (`cached` vs `read` is whether a turn paid a prefill),
      # and the debug line is what the model actually said, thinking included. The card-wins
      # switch matters *more* here, not less: this row is the one an agent runs on, and greedy
      # decoding in thinking is what replays the same plan and tool call turn after turn.
      env = {
        STRATA_REQUEST_LINES = "1";
        STRATA_DEBUG = "1";
        STRATA_CARD_WINS_GREEDY = "1";
        # Two engines on one card are not a thing, so the tier that answers here must not be
        # asked for `--parallel`; the serve layer reads this as the row's slot count.
        CUDA_VISIBLE_DEVICES = "0";
      };
      log = q4b.log;
      loadMs = q4b.loadMs;
    }
    */
    {
      id = "qwen4-35b-a3b-unsloth-ud-iq2_xs";
      # The 131K Qwen4 boot row: `ik_llama.cpp` on the Unsloth UD-IQ2_XS GGUF pair, not the
      # Strata engine. The viable arm puts 36 MoE layers on the host, uses q4_0 K/V,
      # keeps a 5120 MiB `classlru` expert cache in VRAM and sets the CUDA offload batch
      # to 16. The MTP drafter is off; its earlier arm was slower on this card. `-m` names
      # shard 1 and the engine's split-file reader loads shard 2 from the same `packDir`.
      # `--alias` sets the `/v1/models` id to the pack id, which is what `plan.rs` joins on.
      # `--jinja` uses the GGUF's embedded template; `-ctx-ckpt-i 2048` is the checkpoint
      # interval for the rewind path; `--metrics` is on. `-ctv turbo4` is **invalid on this
      # fork** — the cache types are `q8_0`/`q4_0`/`q8_KV`-family only (`STRATA.md`).
      argv = [
        "${ikPkg}/bin/llama-server"
        "-m"
        "${ik.packDir}/${ik.packFile}"
        "--alias"
        "qwen4-35b-a3b-unsloth-ud-iq2_xs"
        "-ngl"
        "99"
        "-ncmoe"
        "36"
        "-c"
        "131072"
        "-ctk"
        "q4_0"
        "-ctv"
        "q4_0"
        "-fa"
        "1"
        "--moe-cache-mib"
        "5120"
        "--moe-cache-policy"
        "classlru"
        "-cuda"
        "offload-batch-size=16"
        "--api-key-file"
        "${apiKeyFile}"
        "--jinja"
        "-ctx-ckpt-i"
        "2048"
        "--metrics"
        "--host"
        "${HOSTS.services2}"
        "--port"
        "8080"
      ];
      # One card, one model on it: the same rule as every other row here.
      stopUnits = [
        "strata.service"
      ];
      env = {
        CUDA_VISIBLE_DEVICES = "0";
        # The 30 GiB box cannot prefault the 27.30 GiB pinned host buffer inside
        # the unit's 26 GiB memory limit. The engine's own fallback avoids that
        # allocation; this 131K arm measured 58.37 tok/s with it.
        GGML_CUDA_NO_PINNED = "1";
      };
      # `loadMs` is the measured cold cost, and `ensure` honoured it: the switch from
      # the Q2_0 pack answered `"loaded"` with `switchMs: 5761` on 2026-12-17, the
      # mmap'd 24 GB shard pair reading fast, and `/health` answered 200 at that same
      # +5.8 s — `/v1/models` too, with `max_model_len: 65536`. One early `/health`
      # curl did print `000`: that was the probe's own `-m 5` cap expiring while the
      # same run hammered the engine, not the engine's timing — later probes were 200
      # stably. The bound is the wait `ensure` allows, not a promise about tick 0.
      log = ik.log;
      loadMs = ik.loadMs;
    }
    {
      id = "qwen3.8-flash-next-coder-iq1m";
      argv = [];
      unit = "strata.service";
      log = "/var/lib/strata/strata.log";
      loadMs = P."qwen3.8-flash-next-coder-iq1m".loadMs;
    }
    {
      id = "qwen3.8-flash-next-q2_0";
      argv = [
        "${strataPkg}/bin/strata-server"
        "--engine"
        "strata"
        "--config"
        "${q20Config}"
        "--host"
        "${HOSTS.services2}"
        "--port"
        "8080"
      ];
      # The same rule as the Qwen4 row: stop the unit, do not kill the process.
      stopUnits = [
        "strata.service"
      ];
      log = q20.log;
      loadMs = q20.loadMs;
    }
    {
      id = "qwen4-35b-a3b-gsq-rco-iq3_xxs";
      argv = [
        "${strataPkg}/bin/strata-server"
        "--engine"
        "strata"
        "--config"
        "${gsqConfig}"
        "--host"
        "${HOSTS.services2}"
        "--port"
        "8080"
      ];
      stopUnits = [
        "strata.service"
      ];
      log = gsq.log;
      loadMs = gsq.loadMs;
    }
    {
      id = "inkling-2-mini";
      argv = [
        "${inklingPkg}/bin/strata-server"
        "--engine"
        "strata"
        "--config"
        "${inklingConfig}"
        "--host"
        "${HOSTS.services2}"
        "--port"
        "8080"
      ];
      # The card has to be empty first, and `strata.service` is what occupies it for the
      # other pack. `Restart = always` is why stopping the *unit* is the only correct
      # move: killing the engine process would have systemd start it again mid-switch.
      stopUnits = [
        "strata.service"
      ];
      log = ink.log;
      loadMs = ink.loadMs;
    }
  ];
  packsJson = pkgs.writeText "llm-node-packs.json" (
    builtins.toJSON {packs = packRows;}
  );

  # Each command pack gets its own unit. The limits are a safety boundary, not a promise
  # that the current 30 GiB box can serve every pack comfortably. `earlyoom` acts first;
  # these limits are the backstop. A 64 GiB upgrade is the comfortable configuration.
  commandRows = lib.filter (p: p.argv != []) packRows;
  packUnits = lib.listToAttrs (map (p: {
      name = "llm-node-${p.id}";
      value = {
        description = "Inference pack ${p.id}";
        after = ["network-online.target"];
        wants = ["network-online.target"];
        serviceConfig = {
          ExecStart = lib.escapeShellArgs p.argv;
          Environment = lib.mapAttrsToList (k: v: "${k}=${lib.escapeShellArg v}") (p.env or {});
          StateDirectory = "llm-node";
          WorkingDirectory = "/var/lib/llm-node";
          MemoryHigh = "20G";
          MemoryMax = "26G";
          OOMScoreAdjust = 1000;
          Restart = "always";
          RestartSec = "30";
          TimeoutStartSec = "360";
          TimeoutStopSec = "120";
          StandardOutput = "append:${p.log}";
          StandardError = "append:${p.log}";
        };
        unitConfig = {
          StartLimitIntervalSec = 300;
          StartLimitBurst = 3;
        };
      };
    })
    commandRows);

  # The forced command. The *verbs* are written out by hand, and anything that is not one of
  # them is a refusal that quotes what it was given; the pack ids in `ensure` come from the pack
  # table, so a new row is switchable the moment it is declared. Every path is absolute because sshd's environment is not a
  # shell profile, and `llm-node`'s own paths are passed explicitly rather than relying on a
  # default a future module edit could move.
  # The ids the forced command will accept, **derived from `./llm-node-packs.nix`** rather than
  # listed again here. It was a hand-written list of three, and adding a fourth pack shipped a
  # row the hub could not switch to: `llm-node-ctl: refused: ensure qwen4-35b-a3b-balanced`,
  # exit 2, surfaced as a 502 from the router and nothing at all on the box (measured
  # 2026-12-08, the day the pack was added). One list, one place.
  ctlEnsurePatterns = lib.concatMapStringsSep " | " (p: ''"ensure ${p}"'') (builtins.attrNames PACKS.packs);
  ctl = pkgs.writeShellScriptBin "llm-node-ctl" ''
    #!/bin/sh
    # The only thing the router's key can execute on this box. No shell, no globbing, no
    # eval: the argument list is compared against a fixed set and then handed over verbatim.
    set -u
    # The controller runs as root, through the account the key reached: the engines are root
    # processes and the packs are under a `0700` home. Absolute paths because sshd's PATH is
    # not a login shell's, and a tool that fails to start must read as "the router could not
    # reach this box", never as "this box is down".
    SUDO=/run/wrappers/bin/sudo
    NODE=/run/current-system/sw/bin/llm-node
    PACKS=${packsJson}
    STATE=/var/lib/llm-node/state.json
    case "$SSH_ORIGINAL_COMMAND" in
      "status")
        exec "$SUDO" -n "$NODE" status --packs "$PACKS" --state "$STATE"
        ;;
      "packs")
        exec "$SUDO" -n "$NODE" packs --packs "$PACKS" --state "$STATE"
        ;;
      ${ctlEnsurePatterns})
        # shellcheck disable=SC2086
        exec "$SUDO" -n "$NODE" ensure "''${SSH_ORIGINAL_COMMAND#ensure }" --packs "$PACKS" --state "$STATE"
        ;;
      "")
        echo "llm-node-ctl: no command (expected: status | packs | ensure <pack>)" >&2
        exit 2
        ;;
      *)
        echo "llm-node-ctl: refused: $SSH_ORIGINAL_COMMAND" >&2
        exit 2
        ;;
    esac
  '';
in {
  options.infra.llmNode = {
    enable =
      lib.mkEnableOption ''
        the inference router's model controller on this box (llm-node)'';

    package = lib.mkOption {
      type = lib.types.package;
      default = CRANE.crate {
        pname = "llm-node";
        version = "0.1.0";
        member = "llm-node";
        # Transitive, and only the Nix build checks the list (AGENTS.md's `crane` note):
        # `json` for the pack and state files, `service` for argv. `libc` is the crate's own
        # dependency and comes through the normal cargo path.
        sharedCrates = ["json" "service"];
      };
      defaultText = lib.literalExpression "CRANE.crate { pname = \"llm-node\"; ... }";
      description = "The one-engine-at-a-time controller (crates/llm-node).";
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        # The menu on `gw` and this box's declaration of what it can load are one fact with
        # two homes, so they are compared at build time — `common/check-llm-plans.nix` is the
        # same comparison from the other side, and this is the half that runs when somebody
        # deploys this box with the check skipped.
        assertion = (import ../../common/check-llm-plans.nix) == "ok\n";
        message = "common/llm-plans.nix disagrees with this box's ./llm-node-packs.nix, the machine table or the front door; the throw names the row.";
      }
      {
        # One boot unit, one `ExecStart`, one pack id. Two packs marked `default = true` would
        # make `defaultPackId` a coin flip at build time and nobody would notice until a reboot
        # loaded the wrong model.
        assertion = lib.length defaultPackIds == 1;
        message = "machines/services2/llm-node-packs.nix must mark exactly one pack default = true; llm-node-warm.service loads the one it finds, and it found ${builtins.toString defaultPackIds}.";
      }
      {
        # Both packs answer the same name on the same port, which is what lets the front
        # door's `strata-services2.int` row serve either without knowing anything was swapped. That is
        # only true while `./strata.nix` still binds this address and port.
        assertion = HOSTS.services2 == "10.3.1.21";
        message = "infra.llmNode hardcodes the Coder engine's 10.3.1.21:8080 (the address the front door's strata-services2.int row proxies to); if services2 moved, the Inkling config above must move with it.";
      }
    ];

    # **The boot unit starts the default pack's generated unit.** `llm-node ensure` asks
    # systemd to start `llm-node-<id>.service`; it does not fork an engine into this unit or
    # into an ssh session. `RemainAfterExit` keeps this small controller unit active. The
    # generated pack unit owns the engine and its cgroup, including the memory limits.
    # `TimeoutStartSec` stays above the pack's `loadMs` (Muse: 300 s). `StateDirectory` creates
    # `/var/lib/llm-node` for the controller's state and the pack logs.
    systemd.services =
      packUnits
      // {
        llm-node-warm = {
          description = "Load services2's default pack on the RTX 3060 at boot";
          after = ["network-online.target"];
          wants = ["network-online.target"];
          wantedBy = ["multi-user.target"];
          serviceConfig = {
            Type = "oneshot";
            RemainAfterExit = true;
            StateDirectory = "llm-node";
            TimeoutStartSec = 360;
            ExecStart = "${cfg.package}/bin/llm-node ensure ${defaultPackId} --packs /etc/llm-node/packs.json --state /var/lib/llm-node/state.json";
          };
        };
      };

    environment.systemPackages = [cfg.package];

    environment.etc = {
      "llm-node/packs.json".source = packsJson;
      # The forced command, at a path that survives every rebuild: sshd is told to run
      # `/etc/llm-node/ctl`, and `environment.etc` repoints that name at the new store path on
      # activation. A store path in the authorized_keys line instead would silently stop the
      # router dead on the first rebuild, which reads as a broken network (rule 32's lesson).
      "llm-node/ctl".source = "${ctl}/bin/llm-node-ctl";
    };

    # The router's key, in the operator account's `authorized_keys` — the one mechanism here
    # that demonstrably writes the file (`common/users.nix`'s list, which this appends to via
    # the usual list merge; nothing hand-written in that account's `authorized_keys` survives a
    # switch either, so a key added here or there, not in both).
    #
    # `restrict` first, then the forced command. The path named is `environment.etc`, a name
    # that survives every rebuild: a store path in this line would stop the router dead on the
    # first upgrade, which reads as a broken network — the lesson `common/ssh-hop.nix` records
    # for the client half.
    users.users.leigh-admin.openssh.authorizedKeys.keys = [
      ''restrict,command="/etc/llm-node/ctl" ${ID.publicKey}''
    ];

    # Where the controller writes its record of what ran. Not a `StateDirectory`: `llm-node`
    # is invoked over ssh and is not a unit, so nothing would create this for it, and a
    # controller that cannot write its state reports `idle` about a box running a model.
    systemd.tmpfiles.rules = ["d /var/lib/llm-node 0755 root root - -"];
  };
}
