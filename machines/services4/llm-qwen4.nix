# Qwen4-35B-A3B on `services4` — a CPU-only llama.cpp server, on the box `./README.md` rules out.
#
# Why it exists: the box has **32 GiB of RAM** (measured 2026-12-04: `MemTotal: 32773200 kB`,
# `8 × 4 GiB`, **all eight DIMM slots full**, DDR4-2400, `Error Correction Type: None`), 407 GiB
# of free NVMe, 12 idle threads and no service role — so the only way it stops being a
# paperweight is to run the one large model its RAM can hold. The operator asked for it knowing
# the hardware verdict below; the trade being made is *quality for "it answers"*.
#
# What the box is NOT — all read off the live box on 2026-12-04, not off `./README.md`, whose
# RAM row is stale (it records 23.4 GiB and `DIMM_C1 C2` empty, from the 2026-12-03 adoption;
# AGENTS.md rule 29's lesson that a doc's "measured on the box" can be quoting an older reading,
# arrived at again). Do not re-trust that row without `dmidecode -t memory`:
#
#   * `01:00.0` is still `10de:0a65` **GT218 [GeForce 210]** bound to `nouveau`, with **no
#     `/dev/nvidia*`**. Nothing can offload a layer to it (`--n-gpu-layers 0`), and Strata's
#     supported list (RTX 20–50, RX 7000/9000, RX 6000-experimental, Arc, Apple Silicon, Strix
#     Halo, DGX Spark) has never carried a Fermi card. So this is a **pure-CPU** run.
#   * `/proc/cpuinfo` carries `avx avx2 bmi2 f16c fma` and **no `avx512f`, no `avx512_vnni`, no
#     `amx`** — Haswell-E. That clears ggml's AVX2 floor but caps the CPU kernels at the pre-
#     AVX-512 tier, which is the other half of why this box is slow rather than merely small.
#   * quad-channel DDR4-2400 is a ~38 GB/s ceiling, and that is what a 3.8B-active MoE decode
#     rate divides into. **Measured 2026-12-04 on this box, this quant, `-t 12`:**
#     `llama-bench -p 1 -n 32` gives `tg32 = 3.80 / 3.83 tok/s` decode and `pp1 = 3.69 / 3.71
#     tok/s` prefill, and `llama-cli` agrees (`[ Generation: 3.8 t/s ]`). The **first version of
#     this unit served only 2.02-2.14 tok/s** (`eval time = 11363.94 ms / 24 tokens`) because it
#     added `--flash-attn on`, `--cache-type-k/v q8_0` and `--spec-type draft-mtp`; MTP's `draft
#     acceptance = 0.38710 (12 accepted / 31 generated), mean len = 2.09` bought nothing, and the
#     q8_0 KV cache had nothing to save (an 8k cache is ~0.5 GB of 30 GiB). So the unit now
#     passes no such flags: **bare is ~1.9x faster**, and the model still answers correctly
#     ("Paris") before degenerating into repetition, which is the quant, not the flags. Re-read
#     the live figure with `journalctl -u qwen4 -b | grep -E "eval time|prompt eval"`.
#
# Why llama.cpp and **not** the fleet's Strata fork, despite Strata being this network's usual
# engine for a next-gen Qwen MoE: Strata's newest release is **v0.2.25, 2026-12-03** — one day
# before Qwen4-35B-A3B shipped (2026-12-04) — and its catalog has no Qwen4-35B-A3B card and no
# `SQ` pack (`huggingface.co/strata-engine/Qwen4-35B-A3B-Strata` is a 404). Its `qwen4exp` is an
# **architecture id** that Qwen3.8-Flash-Next's own GGUFs already carry (`terminal/data/
# gguf_fingerprints.json`: `"arch": "qwen4exp"` for `unsloth/Qwen3.8-Flash-Next-GGUF`), so the
# string is not evidence that the new model is supported. Day-0 support is upstream
# (`huggingface.co/blog/qwen4`: llama.cpp, vLLM, SGLang, transformers, MLX), hence upstream
# llama.cpp here. Re-verify Strata has caught up with:
#   curl -s "https://api.github.com/repos/Niko1221/Strata/releases?per_page=1" | grep -o '"tag_name": "[^"]*"'
#   curl -s -o /dev/null -w '%{http_code}\n' https://huggingface.co/strata-engine/Qwen4-35B-A3B-Strata
# and if a Qwen4 pack exists, this unit should move to Strata — its expert-split + PLE-from-SSD
# design is a better fit for a GPU-less 56B-param MoE than plain llama.cpp.
#
# Why a **third** llama.cpp input rather than moving `llama-cpp-upstream`: that input's header
# in `../../flake.nix` says moving it "owes two edits in `machines/services3/llama.nix`" (its
# `npmDepsHash` and its hardcoded `version`), which is debt taken on a *parked* module for an
# unrelated endpoint. `llama-cpp-qwen4` follows the flake's existing "one input, one job"
# precedent (`llama-cpp`, `llama-cpp-upstream`, `strata`, `strata-inkling`) and moves nothing
# else: `nix flake update llama-cpp-qwen4` changes this unit alone.
#
# Why `UD-IQ1_S`, and the shard trap that decides it. The model is ~35B main parameters **plus
# ~20.5B Per-Layer N-gram Embedding (PLE) parameters** (~56B total), so the floor for a
# *complete* GGUF is high: unsloth's variants total 21.3 GB (IQ1_S), 23.4 GB (IQ2_XXS), 28.7 GB
# (IQ3_XXS), 35.2 GB (Q4_K_M); ggml-org's smallest is Q4_K_M at 36.0 GB. Against **30 GiB
# available** (`free -h`, measured — 32 GiB minus the OS) the 21.3 GB file is the only one that
# leaves room for an 8k KV cache and headroom. Note how this was got
# wrong once while planning: `UD-IQ1_S` is **two** shards (9,752,076,384 + 11,520,258,240
# bytes), and a Hub listing sorted by file size reports "9.8 GB" — one shard. A plan built on
# that number thinks the model is a fifth of its real size. `IQ1_S` is a ~1.5-bit class quant:
# it is the smallest thing that loads, not a recommendation, and the quality cost is the point.
#
# Why it now has a `*.int` name, and what that cost. A `*.int` name is two rows —
# `common/int-dns.nix` and `common/front-door.nix` — and rule 24's guards pair them, so naming
# this endpoint is a decision about the door, exactly as `./status.nix` (:8088) and
# `./census.nix` (:8087) still argue for their own pages. It was made on 2026-12-04 so that
# `llm-hub` could hold a card for it: `common/check-llm-hub-endpoints.nix` demands that every
# hub row's host be a label in the DNS table, a name the door serves, **and** a door row with
# `strataBearer = true`, because the hub holds no LLM credential of its own (rule 31) — so a
# card without all three reads as an engine that stopped answering when it is a 401 or a name
# that never resolved. Reach it at `https://qwen4.int.leighhack.org/v1` (or `http://10.3.1.23:8093/v1`
# from the LAN). It is in `common/llm-endpoints.nix` as the address mirror the hub header
# promises, and deliberately **not** in `agentOrder`: that list is the quality ordering for a
# chat turn, and nothing should land here while a 3060 and a 1080 Ti are answering.
#
# One quirk worth knowing before trusting a browser: `GET /` on llama.cpp answers **415 `Error:
# gzip is not supported by this browser`** to a client that does not send `Accept-Encoding: gzip`
# (measured 2026-12-04; `curl` without `--compressed` shows it, every browser does not). The
# name, the door row, `/v1/models`, `/props` and `/health` all answer 200 — the 415 is the
# bundled web app negotiating an encoding, not the endpoint being down.
#
# Weights live **off the store**, like aibox's `/home/leigh-admin/Models` (see
# `machines/aibox/strata.nix` on why model data is not in a derivation): `/var/lib/qwen4`,
# fetched by `qwen4-fetch.service` and **size-verified**, because a truncated shard is not an
# error at load time — it is a corrupt model that may still answer. The size check is the
# reason the fetch unit exists separately from the server.
#
# Verify:
#   systemctl status qwen4-fetch qwen4
#   curl -s 10.3.1.23:8093/v1/models | python3 -m json.tool   # the id, meta.n_ctx
#   curl -s 10.3.1.23:8093/props | python3 -m json.tool       # /props is at the root, not /v1
#                                                           # (docs/llm-hub.md §1)
#   curl -s 10.3.1.23:8093/completion -d '{"prompt":"Hello","n_predict":32}'
#   journalctl -u qwen4 -b | grep -E "load time|eval rate|spec"   # the measured numbers
{
  lib,
  pkgs,
  config,
  INFRA,
  ...
}: let
  cfg = config.services.qwen4;

  repo = "unsloth/Qwen4-35B-A3B-GGUF";
  baseUrl = "https://huggingface.co/${repo}/resolve/main/";

  # Every file is named with its exact byte length, because "it downloaded" is not a check:
  # `-C -` resumes, a retried `curl` can end on a short file, and llama.cpp loads a truncated
  # shard as a model rather than as a failure. Sizes read from the Hub API on 2026-12-04.
  #
  # The three relative paths are named rather than indexed out of `files` because list indexing
  # cannot survive this repo's formatter: `files[0]` is re-written to `files [0]`, which Nix reads
  # as calling a list, and the dotted `files.[0]` is not syntax at all. Two eval failures to learn
  # that, both caught by `just check-machines` (AGENTS.md rule 3).
  shard1Rel = "${cfg.variant}/Qwen4-35B-A3B-${cfg.variant}-00001-of-00002.gguf";
  shard2Rel = "${cfg.variant}/Qwen4-35B-A3B-${cfg.variant}-00002-of-00002.gguf";

  # Two files, not three: an earlier version also pulled a 2.0 GB `mtp-Qwen4-35B-A3B-Q8_0.gguf`
  # drafter for --spec-type draft-mtp. MTP measured 0.387 acceptance (12 accepted / 31
  # generated) at 2.02 tok/s, and the bare server measures 3.80-3.83 tok/s, so the drafter
  # bought nothing here and cost 2 GB of the 30 GiB available. It is not fetched, and the
  # file already on a box that ran the old unit is inert.
  files = [
    {
      path = shard1Rel;
      bytes = 9752076384;
    }
    {
      path = shard2Rel;
      bytes = 11520258240;
    }
  ];

  modelDir = "/var/lib/${cfg.stateDir}";
  # llama.cpp finds the second shard from the first's `-00001-of-00002` name, so one path is the
  # whole model.
  shard1 = "${modelDir}/${shard1Rel}";

  # Idempotent and resumable: a file already at its expected size is skipped, so a reboot or a
  # restart of this unit costs nothing, and a half-written one is resumed by `curl -C -` and
  # then re-checked. Any size mismatch exits 1, and `Restart = "on-failure"` tries again.
  fetchScript = pkgs.writeShellScript "qwen4-fetch" ''
    set -euo pipefail
    ${lib.concatMapStringsSep "\n" (f: ''
        want=${toString f.bytes}
        have=$(stat -c%s '${modelDir}/${f.path}' 2>/dev/null || echo 0)
        if [ "$have" = "$want" ]; then
          echo "have ${f.path} ($have bytes)"
        else
          echo "fetching ${f.path} (have $have, want $want)"
          mkdir -p "$(dirname '${modelDir}/${f.path}')"
          # An **absolute** `curl`, not a bare name: `writeShellScript` gives the unit a PATH of
        # coreutils, findutils, grep, sed and systemd — **no `curl`** — so a bare `curl` is
        # `command not found`, `status=127`, and that failed a whole activation on the first
        # deploy of this file.
        ${pkgs.curl}/bin/curl -fL --connect-timeout 15 --retry 20 --retry-delay 10 --retry-all-errors \
            -C - -o '${modelDir}/${f.path}' '${baseUrl}${f.path}'
          have=$(stat -c%s '${modelDir}/${f.path}' 2>/dev/null || echo 0)
          if [ "$have" != "$want" ]; then
            echo "INCOMPLETE: ${f.path} is $have bytes, want $want"
            exit 1
          fi
          echo "fetched ${f.path} ($have bytes)"
        fi
      '')
      files}
    echo "all ${toString (builtins.length files)} weights present at expected size under ${modelDir}"
  '';
in {
  options.services.qwen4 = {
    enable = lib.mkEnableOption "Qwen4-35B-A3B on llama.cpp (CPU-only)";

    port = lib.mkOption {
      type = lib.types.port;
      default = 8093;
      description = "HTTP port. :8087 is the census, :8088 the dashboard, :8091 the router's Servers tab, :8090 frigate-monitor; :8092 is common/netd's undeployed default, so this takes :8093.";
    };

    stateDir = lib.mkOption {
      type = lib.types.str;
      default = "qwen4";
      description = "systemd `StateDirectory`, hence /var/lib/<name> — the off-store home of the weights.";
    };

    ctxSize = lib.mkOption {
      type = lib.types.int;
      default = 8192;
      description = ''
        KV cache budget, not the model's limit. Qwen4-35B-A3B's *native* context is 1M tokens,
        and a 1M KV cache does not exist on a 30 GiB box that has already spent 23.3 GiB on
        weights — so the context is capped, and the `meta.n_ctx` the endpoint reports is the
        honest, small number. Do not raise it past what is left after the weights.
      '';
    };

    threads = lib.mkOption {
      type = lib.types.int;
      default = 12;
      description = "nproc on this box (i7-5820K, 6c/12t). Leaving none free is fine: the box runs nothing else.";
    };

    variant = lib.mkOption {
      type = lib.types.str;
      default = "UD-IQ1_S";
      description = ''
        The unsloth quant directory, and the measured ceiling: `UD-IQ1_S` is not a compromise
        taken for RAM — on this box it is the *fast* one. `llama-bench -t 12 -p 0 -n 128` on
        2026-12-05, same box, same weights on disk: IQ1_S **3.79 ± 0.03 tok/s**, IQ2_XXS 3.04,
        and IQ1_S at `-t 6` 3.57 (so 12 threads is right too). A bigger quant reads more bytes
        per active expert and this box is dequant-bound on pre-AVX-512 Haswell, so the smallest
        quant wins; `UD-IQ3_XXS` (28.7 GB) would not fit beside the OS regardless. Do not raise
        this to "improve quality" without re-measuring — the quality/speed trade runs the way
        you would expect here, and ~3.8 tok/s is the number to beat, not a starting estimate.
        Changing the value changes which shard paths `qwen4-fetch` asks for.
      '';
    };

    alias = lib.mkOption {
      type = lib.types.str;
      default = "qwen4-35b-a3b-iq1s";
      description = ''
        The name `/v1/models` reports. Without `--alias`, llama.cpp answers with the **filesystem
        path** (`/var/lib/qwen4/UD-IQ1_S/Qwen4-35B-A3B-UD-IQ1_S-00001-of-00002.gguf`), which is
        what it did on the first deploy: legal, and useless to anything keying on a model id —
        `crates/common-rs/llm` reads that field to build pi's `models.json` and `llm-hub`'s cards
        (`docs/pi-agent-models.md`: an id is *discovered*, never hand-written, so the engine has
        to say something a person would type).
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    # A system account with a state dir and nothing else: no groups, no shell, no home in
    # /home. `StateDirectory` creates /var/lib/qwen4 owned by the user, which is where the
    # weights go and what a `nixos-rebuild --rollback` leaves alone.
    users.users.qwen4 = {
      isSystemUser = true;
      group = "qwen4";
      home = modelDir;
      shell = "/run/current-system/sw/sbin/nologin";
      createHome = false;
    };
    users.groups.qwen4 = {};

    # The weights. A oneshot, deliberately NOT wrapped in INFRA.mkNeverGiveUp: that helper
    # forces `Restart = "always"`, which for a oneshot means re-running a completed download in
    # a loop. `on-failure` is the right policy here — a size mismatch or a curl retry burn-out
    # is the failure it retries on.
    systemd.services.qwen4-fetch = {
      description = "Fetch Qwen4-35B-A3B ${cfg.variant} weights to ${modelDir}";
      after = ["network-online.target" "wait-for-network.service"];
      wants = ["wait-for-network.service"];

      # **No `wantedBy = multi-user.target` — a timer triggers this instead.** The first version
      # pulled the oneshot into the activation transaction, and one `curl` 127 there was enough
      # for `switch-to-configuration` to print `the following units failed:
      # qwen4-fetch.service` and exit 4 — which flips `/run/current-system` to the new
      # generation *without* confirming it, so `auto-rollback.timer` arms and the box hard-reboots
      # itself five minutes later (AGENTS.md rule 4; measured 2026-12-04, and `just rollback`
      # inside that window is what avoided it). A 21 GB download off the public WAN is precisely
      # the thing that must never be able to decide whether a switch succeeded.
      #
      # A oneshot's rate limit is a *unit* setting: `serviceConfig.StartLimitIntervalSec` is not
      # an option nixpkgs defines, so setting it there fails the eval outright.
      startLimitIntervalSec = 0;

      serviceConfig = {
        Type = "oneshot";
        User = "qwen4";
        Group = "qwen4";
        StateDirectory = cfg.stateDir;
        RemainAfterExit = true;

        # 21.3 GB on a gigabit link is minutes at best and an hour on a bad one; the rate limit
        # is off so a flapping WAN retries forever rather than parking the unit.
        Restart = "on-failure";
        RestartSec = 60;
        TimeoutStartSec = 4 * 3600;

        NoNewPrivileges = true;
        PrivateTmp = true;
        ProtectSystem = "strict";
        # Read-only except its own state dir, which is where the weights land.
        ProtectHome = true;
        ReadWritePaths = [modelDir];

        # `ExecStart` is a `serviceConfig` key, not a unit key — putting it at unit level fails
        # the eval with "The option `systemd.services.qwen4-fetch.ExecStart' does not exist",
        # which is what `just check-machines` caught here (AGENTS.md rule 3: no other gate on
        # this box evaluates a machine at all).
        ExecStart = fetchScript;
      };
    };

    # The download's schedule. `OnUnitActiveSec` keeps re-checking because `RemainAfterExit`
    # leaves the service `active` between passes, and a pass that finds every file at its
    # expected size costs three `stat`s — so this is also the self-heal for a weight file that
    # goes missing later.
    systemd.timers.qwen4-fetch = {
      description = "Ensure Qwen4-35B-A3B ${cfg.variant} weights are present and complete";
      wantedBy = ["multi-user.target"];
      timerConfig = {
        OnBootSec = "1min";
        OnUnitActiveSec = "10min";
        Persistent = true;
      };
    };

    # The server. `INFRA.mkNeverGiveUp` for the same reason as every long-lived unit here: a
    # model this large can fail its first load because the page cache is cold or the fetch
    # landed late, and a unit that gives up after five starts is a page that reads "down" until
    # someone notices (common/systemd.nix's header owns the argument).
    systemd.services.qwen4 = INFRA.mkNeverGiveUp {
      description = "Qwen4-35B-A3B (${cfg.variant}) on llama.cpp, CPU-only, :${toString cfg.port}";
      # `Requires`/`After` on the fetch unit are deliberately **absent**: naming them here pulls
      # the 21 GB oneshot back into this unit's transaction and re-couples the download to
      # activation, which is the exact failure the timer above exists to prevent. The unit
      # instead fails its `test -e` pre-flight every 5 s until the download lands — a journal line
      # that reads as "no weights yet", not as a broken engine.
      after = ["wait-for-network.service"];
      wants = ["wait-for-network.service"];
      wantedBy = ["multi-user.target"];

      serviceConfig = {
        User = "qwen4";
        Group = "qwen4";
        StateDirectory = cfg.stateDir;
        ExecStartPre = "${pkgs.coreutils}/bin/test -e ${shard1}";

        # --n-gpu-layers 0: the GT218 is in the slot for the console and can take no layer.
        # Nothing else is passed, and that is the measured result, not an omission. The first
        # version of this unit added --flash-attn on, --cache-type-k/v q8_0 and --spec-type
        # draft-mtp to keep an 8k cache small next to 23.3 GB of weights; llama-bench on the
        # same box and quant decoded at 3.80-3.83 tok/s bare while that unit served 2.02-2.14
        # tok/s, so the economy flags cost close to half the throughput and the drafter cost
        # another 2 GB of RAM. An 8k q8_0 KV cache is ~0.5 GB against 30 GiB available, so
        # there was nothing to economise. Read the rendered unit back after changing any of
        # these (AGENTS.md rule 10): systemctl cat qwen4
        ExecStart = ''
          ${pkgs.llama-cpp-qwen4}/bin/llama-server \
            --model ${shard1} \
            --alias ${cfg.alias} \
            --n-gpu-layers 0 \
            --threads ${toString cfg.threads} \
            --ctx-size ${toString cfg.ctxSize} \
            --host 0.0.0.0 --port ${toString cfg.port}
        '';

        NoNewPrivileges = true;
        PrivateTmp = true;
        ProtectSystem = "strict";
        ProtectHome = true;
        ReadOnlyPaths = [modelDir];
      };
    };
  };
}
