# `llm-node`: let `gw`'s inference router put **one of this box's packs** on the RTX 3060.
#
# services2 has one 12 GiB card and two packs that each want all of it. Measured 2026-11-30:
# the Coder pack occupies the card and streams its arena from RAM
# (`machines/services2/STRATA.md`), and Strata's `SQ-10` Inkling pack puts all 3,072 experts
# in VRAM with **1,814 MiB** of the 11.7 GiB left. There is no configuration in which both
# are resident, so "offer both" means "move the card", and moving it is this module.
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
  q4b = P."qwen4-35b-a3b-balanced";
  q20 = P."qwen3.8-flash-next-q2_0";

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
    # one of the two `strata-package.nix` instantiations that carries a serve patch: the
    # q4-lite engine cannot reuse a conversation across turns by itself, and the fix is Python.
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

  # The Qwen4 run config. `arch = "qwen4exp_q4_lite"` is what routes the start through the
  # serve layer's `qwen4_kind` (`qwen4_family.ARCH`, the same word as the shape's feed family),
  # and that translation owns the argv: `qwen4_mtp` becomes `--mtp <file> --spec 2`, and a flag
  # the engine does not know is dropped with a log line rather than an exit 2 — which is why
  # `--max-ctx` lives in `args` (a `STRATA_BUILD_FLAGS` name) and the drafter does not.
  #
  # `--max-ctx 262144` is the measured ceiling on this card, and the reason is `qwen4_mtp_mode =
  # "off"` below — the earlier 65536 here was **the drafter's wall, not the card's**. With MTP on,
  # 131072 died at `MTP init: cudaMalloc (MTP scratch + KV): out of memory` and a 28k prompt at
  # `gdn_run(conv): out of memory`; with it off the 640 MiB floor leaves room for the int8 KV, and
  # 216,826 prompt tokens answer with a 4,000-token completion (./llm-node-packs.nix, and
  # `machines/services2/STRATA.md` for the bisect).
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
        # **The drafter is off, deliberately, and it is the whole reason the row reaches 262144.**
        # `MTP: weights 203 MiB, experts 254 MiB, scratch + KV 309 MiB` is ~0.75 GiB the drafter
        # claims, and the reserve floor is `1000 MiB` with it versus `640 MiB` without -- ~1.4 GiB,
        # which is the difference between a 65536 cap and a 262144 one. What it bought, measured
        # through the serve layer's own `timings` on the two arms of the same day:
        #   MTP on  (65536, int8): draft_n 0, draft_n_accepted 0, decode 68.2 / 67.6 t/s
        #   MTP off (262144, int8):                                     decode ~63-68 t/s
        # The drafter accepted **zero drafts**, so it was paying 0.75 GiB of a 11.7 GiB card for no
        # measurable decode gain -- and `"off"` is written out rather than leaving `qwen4_mtp`
        # unset, so a serve-layer default change cannot silently re-arm it.
        #
        # The pack's `mtpFile` stays pinned and sha256-verified in ./llm-node-packs.nix because it is part
        # of the published pack on disk; nothing starts it.
        qwen4_mtp_mode = "off";
        env.CUDA_VISIBLE_DEVICES = "0";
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
  balancedConfig = qwen4ConfigFor {
    pack = q4b;
    maxCtx = "262144";
    modelName = "qwen4-35b-a3b-balanced";
    log = q4b.log;
  };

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
        # Parking, on: 8 GiB of budget, and only conversations worth a slot. `2560` is left at
        # upstream's default and unspelled, because this box's measured `MemAvailable` with the
        # arena pinned (2.5 GiB for the page cache) sits *at* that floor — so a park of any size
        # is likely to be refused with `skip parking (physical RAM admission; … short by …)`, and
        # `--conversation-cache-min-free-mib` is the flag that would change the answer, unmeasured
        # here. Do not read `--conversation-cache-mib 8192` as parking being available.
        "--conversation-cache-mib"
        "8192"
        "--conversation-cache-min-tokens"
        "1024"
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

  # The four packs, in the one form `crates/llm-node` reads. The Coder pack names a **unit**;
  # the other two name a command the node owns. `loadMs` is the measured cold cost, shown to
  # whoever is choosing a row and never used to choose one for them.
  packsJson = pkgs.writeText "llm-node-packs.json" (
    builtins.toJSON {
      packs = [
        {
          # **Magnitude, and the one pack here that is a unit and not an argv.** The
          # controller's `unit` field exists for exactly this ("a pack provided by a unit is
          # handed back, not started: the unit keeps its own user, state dir, restart policy
          # and conditions"), which is what `./magnitude.nix` is — a service with its own
          # user and its own driver shim, not a process this controller owns. `argv` is
          # empty on purpose; the id is the engine's own model id, which is also the join key
          # `common/llm-plans.nix` carries.
          id = "qwen4-35b-a3b-nvfp4";
          unit = "magnitude.service";
          # No `stopUnits`: this pack *is* the unit, so stopping it before starting it would
          # be the one row that unloads itself.
          log = P."qwen4-35b-a3b-nvfp4".log;
          loadMs = P."qwen4-35b-a3b-nvfp4".loadMs;
        }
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
          stopUnits = [
            "strata.service"
            # The other engine on this card (`./magnitude.nix`): one GPU cannot hold two
            # models, and the failure of trying is a CUDA out-of-memory that reads as a bad
            # pack. The controller stops a declared unit before it starts its own child, and
            # Magnitude is the pack that is *provided by* a unit, so the two directions use
            # the same mechanism from opposite sides.
            "magnitude.service"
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
          # One card, one model on it: the two units that occupy it are the Coder pack's and
          # Magnitude's, and `Restart = always` on the first is why the *unit* has to be stopped
          # rather than the process killed. The same pair as the Qwen4 row, from the same reason.
          stopUnits = [
            "strata.service"
            "magnitude.service"
          ];
          log = q20.log;
          loadMs = q20.loadMs;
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
            # The other engine on this card (`./magnitude.nix`): one GPU cannot hold two
            # models, and the failure of trying is a CUDA out-of-memory that reads as a bad
            # pack. The controller stops a declared unit before it starts its own child, and
            # Magnitude is the pack that is *provided by* a unit, so the two directions use
            # the same mechanism from opposite sides.
            "magnitude.service"
          ];
          log = ink.log;
          loadMs = ink.loadMs;
        }
      ];
    }
  );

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
        # Both packs answer the same name on the same port, which is what lets the front
        # door's `strata-services2.int` row serve either without knowing anything was swapped. That is
        # only true while `./strata.nix` still binds this address and port.
        assertion = HOSTS.services2 == "10.3.1.21";
        message = "infra.llmNode hardcodes the Coder engine's 10.3.1.21:8080 (the address the front door's strata-services2.int row proxies to); if services2 moved, the Inkling config above must move with it.";
      }
    ];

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
