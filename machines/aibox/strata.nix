# Strata on aibox: Qwen4-35B-A3B (35B total / ~3.8B active MoE + 20.5B PLE) on the
# Radeon 660M iGPU + system RAM + NVMe.  Served on the LAN as
# https://strata-aibox.int.leighhack.org (a row in `common/front-door.nix`, terminated by
# `gw`) and, unproxied, on http://10.3.1.32:8080/v1.
#
# Since 2026-12-05 this unit serves Qwen4-35B-A3B (Strata's Ultra pack), where it served
# Qwen3.8-Flash-Next IQ2_XS until then.  The engine is a SECOND program from the same
# input — `strata-q4-lite` (./strata-q4lite-package.nix), Strata's standalone Qwen4
# engine that arrived with app 0.2.26 / engine 0.1.74 the day the model shipped — while
# the serve layer (`strata-server`, still ./strata-package.nix) is the one that grew the
# qwen4_kind/qwen4_dialect modules and the run-config keys below.  Everything before this
# paragraph — the Qwen3.8 measurements, the #267/#884 stall record, the plateau, the
# prefill walls — is ./STRATA.md, which stays the measurement record for this unit and
# for the engine it ran; the Qwen4 section at its top is this box's first readings.
# Only one of the two can be resident at a time (both want this box's whole 59.6 GiB),
# and the old pack's data on disk (~/Models/Qwen3.8-Flash-Next-GSQ-RCO-GGUF +
# ~/Strata/{pack,mtp}) is untouched, so reverting is a git revert of this file, not a
# re-download.
#
# Disabled 2026-10-17, re-enabled 2026-10-28 — deliberately not written as a `# PARKED`
# marker, because this module *is* imported and rule 23 makes that grep the list of what
# is not running.  It was disabled to make this box the
# network's builder, because the expert arena is ~33 GiB of RAM a build cannot have; it
# is back on because the engine is what this box was bought for, and on 2026-11-23 the
# builder duty went away altogether (common/nix-gc.nix's header), so the two no longer
# compete for the same 59 GiB — except when this box builds for itself, which is bounded
# in ./configuration.nix and protected here by `MemoryMin`/`OOMScoreAdjust` below.
# Read ./STRATA.md before changing context, the PLE choice or the runtime — it is the
# measurement record, for this engine and the one before it.
#
# Why this can work on a box with no VRAM (unchanged from the Qwen3.8 era, and Qwen4
# is the same argument at a smaller number): Strata is not an offloader. Its tiers are
# experts resident in RAM, a GPU tier for the hot ones, and the PLE n-gram table on the
# NVMe. On an iGPU every "VRAM" allocation is GTT, i.e. the SAME RAM as the expert
# tiers — so the GPU tier adds compute, not bandwidth, and what matters is how many
# bytes a token reads. Qwen4-35B-A3B is ~3.8B active against Flash-Next's ~6B, on a
# card whose dense 27B decodes at ~2 tok/s: this model is the reason the card is
# usable at all.
#
# Card/arch: rocminfo says gfx1035, which Strata's cmake refuses (it accepts
# gfx1100/gfx1101/gfx1200/gfx1201 validated, gfx1101/gfx1200 community,
# gfx1012/gfx1102/gfx1030/gfx1031 unvalidated - and still refuses gfx1035 at 0.1.52).
# gfx1035 is RDNA2 with the same wave32, 64 KiB LDS and v_dot4_i32_i8 ISA as gfx1030,
# so the engine is built for gfx1030 and HSA_OVERRIDE_GFX_VERSION=10.3.0 makes the
# runtime report gfx1030 (the same override this box's ROCm torch setups use for the
# 660M).
#
# ⚠️ llama-server and strata CANNOT be resident at once: llama-server holds ~33 GB of
# GTT for its model, and the IQ2_XS arena alone is 35.5 GiB. This module therefore
# clears llama-server's wantedBy (see displaceLlamaServer) so the box boots into
# Strata instead; `systemctl stop strata && systemctl start llama-server` still works
# for the small models.  It is a real trade, not a free one: `ai.int.leighhack.org`
# and `ai.leighhack.org` (origin vhosts on services1) proxy to 10.3.1.32:8081, i.e. to
# llama-server, and 502 while strata has the box.  ./STRATA.md "Operational notes"
# has the numbers for swapping the two by hand.
#
# Model data is NOT in the store and there is NOTHING to prepare by hand any more —
# unlike the Qwen3.8 pack (iq_pack + mtp runtime, the recipe that lived here until
# 2026-12-05), Strata's `.strata` files ship prepacked with their own tokenizer and
# expert guide.  Three files under /home/leigh-admin/Models/Qwen4-35B-A3B-Strata, each
# checksummed in that directory's CHECKSUMS.sha256 (the SHA-256s are published on
# huggingface.co/strata-engine/Qwen4-35B-A3B-Strata and pinned by
# terminal/strata_control/qwen4_family.py in the input):
#
#   Qwen4-35B-A3B-Ultra.strata      28.08 GB  the model (Ultra = 97.6 % next-token
#                                             agreement with the BF16 original; the
#                                             Balanced/Compact tiers are the fallbacks)
#   Qwen4-35B-A3B-PLE-Q8_0.gguf     21.76 GB  the PLE n-gram table every pack needs
#                                             (Q8_0 because this box's RAM holds it;
#                                             Q4 is 11.52 GB and the smaller trade)
#   Qwen4-35B-A3B-MTP.strata         0.38 GB  the optional MTP draft layer (the run
#                                             config's qwen4_mtp key; serve turns it
#                                             into --mtp … --spec 2)
#
#   BASE=https://huggingface.co/strata-engine/Qwen4-35B-A3B-Strata/resolve/main
#   curl -fsSL -C - -O "$BASE/Qwen4-35B-A3B-Ultra.strata"   # …and the two above
#
# Not fetched, deliberately: the Vision shard (0.89 GB) — `strata-q4-lite` does not read
# pictures yet on any backend (STRATA_BUILD_FLAG_READY["vision"] is False; upstream says
# pictures come with app 0.2.28) — and the Loop add-on (off by default upstream: a
# second reasoning pass, "slower, a little closer to the original").  Both are follow-ups,
# not oversights; ./STRATA.md's Qwen4 section says so.
#
# Check the card first (it costs seconds and is the only cheap proof the GPU path is
# alive at all):
#   $STRATA/bin/strata-device --list-devices   # with HSA_OVERRIDE_GFX_VERSION=10.3.0
#   $STRATA/bin/strata-device --selftest
#
# Logs: journalctl -u strata -f and /var/lib/strata/strata.log.  The engine binds
# 10.3.1.32 (its --host), NOT loopback, so a proxy_pass to 127.0.0.1:8080 is a silent
# 502 - and that address is reachable on the LAN because this box's firewall is off
# (machines/aibox/networking.nix), which is half the reason it has an api_key.
{
  config,
  lib,
  pkgs,
  INFRA,
  # The flake's `strata` input (upstream main), which arrives through specialArgs
  # (flakeInputs) exactly as it does for machines/services2/strata.nix. Since
  # upstream's 0.2.16 layout move the input is `flake = false`, so what arrives is
  # the source path itself - the tree both engines build from.
  strata,
  ...
}: let
  cfg = config.services.strata;

  # The address the engine binds, read from the table rather than written here
  # (common/hosts.nix is the one fact; machines/aibox/netboot.nix:18 does the same for
  # the TFTP address, and `just known-hosts` regenerates the pins from that table).
  # It appears three times in this file -- `--host`, `allowed_hosts` and the gate below
  # -- and all three must move together, so they read one binding.
  HOSTS = import ../../common/hosts.nix;
  lanAddr = HOSTS.aibox;

  # The serve layer (`strata-server` = python -m serve.server, plus the pack tools),
  # built from the flake's `strata` input (upstream main) - the same source services2's
  # CUDA engine builds from, so the two cannot drift by nine releases again.  The
  # flash_next engine binary it also builds is NOT what this unit serves — since
  # 2026-12-05 it is what `./llm-node.nix`'s controller-owned flash-next pack runs (the
  # same derivation, same input), and it remains the rollback path besides: the package
  # stays because the serve layer lives in it.
  strataPkg = pkgs.callPackage ./strata-package.nix {
    src = strata;
  };

  # The engine that actually serves: Strata's standalone Qwen4-35B-A3B program, same
  # input, its own CMake project (./strata-q4lite-package.nix says why it is separate).
  strataQ4Pkg = pkgs.callPackage ./strata-q4lite-package.nix {
    src = strata;
  };

  # The ROCm 10.0.0 (TheRock) userspace runtime.  Only reaches the engine when
  # cfg.rocm10Runtime is on; ./rocm10-runtime.nix explains the fetch, the size, and
  # why nixpkgs cannot express this (it has exactly one ROCm).
  rocm10 = pkgs.callPackage ./rocm10-runtime.nix {};

  # Model layout: three downloaded files, nothing prepared (the header above owns the
  # where/why, and STRATA.md's Qwen4 section the receipts).
  qwen4Dir = "/home/leigh-admin/Models/Qwen4-35B-A3B-Strata";
  ultraPack = "${qwen4Dir}/Qwen4-35B-A3B-Ultra.strata";
  pleGguf = "${qwen4Dir}/Qwen4-35B-A3B-PLE-Q8_0.gguf";
  mtpFile = "${qwen4Dir}/Qwen4-35B-A3B-MTP.strata";

  # aibox's budget (59.6 GiB RAM, no dedicated VRAM), for this engine. The numbers are
  # upstream's fit table (terminal/strata_control/qwen4_fit.py in the input) read against
  # this box, and STRATA.md's Qwen4 section is where the measured ones live once loaded:
  #   Ultra pack              26.2 GiB  the model file; experts tiered by the engine
  #                                     (its own --ram-budget-mib auto = physical - 10 GiB,
  #                                     Q4-ELASTIC auto)
  #   PLE Q8_0 table          20.3 GiB  host side (--embed-host); Q8_0 because this box's
  #                                     RAM holds it - Q4 is 10.7 GiB and the fallback
  #                                     dial if the box runs tight
  #   KV int8 at 262144       ~2.9 GiB  10,560 B/token over 10 full-attention layers +
  #                                     the 1.25 KiB/token indexer; the 30 GDN layers are
  #                                     a fixed ~63 MB. --kv int8 is "same quality as
  #                                     fp16, faster prompt reading" (the engine's own
  #                                     words); fp16 would double this line.
  #   working + MTP + buffers ~2 GiB
  # That is ~51 GiB of the 59.6 pool, against the Qwen3.8 config's measured 54 GiB used /
  # 6.9 GiB available - the same pressure, so `MemoryMin`/`OOMScoreAdjust` below are kept
  # as they were, and the box's build cap (./configuration.nix) is what keeps a compile
  # from being the thing that dies.
  #
  # Context: 262144, what this unit ran before and what the conversation record assumes;
  # the .strata builds cap at 524288 (upstream: 1M is for the Unsloth GGUF builds until
  # the engine's elastic KV grows past it), and 524288 would add ~2.9 GiB of KV. Raise
  # it only with a measurement behind it.
  context = 262144;

  # The key clients must present on /v1/* (`Authorization: Bearer <key>`, or
  # `x-api-key`; serve/server.py _authorized).  Upstream's startup warning for not
  # having one is "WARNING: no API key - anyone on your network can use this model",
  # and this box used to earn it: the engine binds 10.3.1.32 and this box's firewall
  # is off, so "LAN-only" was a habit rather than a rule.  Setting a key also switches
  # off the Host check and the browser-Origin guard, both of which exist to protect a
  # keyless server from strangers - so allowed_hosts below stops being the boundary
  # and stays documentation.
  #
  # It is the SAME secret services2's engine uses, because `gw` injects one key:
  # `strataBearer = true` in a front-door row renders
  # `proxy_set_header Authorization "Bearer …strata_api_key…"`, so a second key would
  # be a 401 on the door's path.  Read at build time through config.sopsSecretText
  # (common/sops.nix), which means - like nginx_sso_auth and status_dashboard_lan_token
  # and services2's own copy - it is inside a world-readable store path on every box
  # that builds or substitutes this system; that is what `infra.buildTimeSecrets` gates
  # and why each entry has to say why it cannot be a runtime secret.  Here the answer
  # is "it is interpolated into the JSON run config the unit execs".
  apiKey = builtins.readFile (config.sopsSecretText "strata_api_key");

  # The run config serve/server.py reads. For Qwen4 it is three keys richer than the
  # Qwen3.8 one, and the argv is NOT written here the way it used to be: `exe` naming
  # strata-q4-lite (or arch/model_name saying qwen4) routes the start through the serve
  # layer's qwen4_kind, whose job is exactly this translation - `qwen4_mtp` becomes
  # `--mtp <file> --spec 2`, the Loop key becomes the loop flags only when the build and
  # card are ready, and every flag the engine does not know is dropped with a log line
  # instead of an exit 2 (the engine's argv contract is
  # strata_control/qwen4_family.py's STRATA_BUILD_FLAGS/STRATA_SERVE_FLAGS tables, which
  # is upstream's single place for it - see that file's header for why the table exists).
  configFile = pkgs.writeText "strata-qwen4-ultra.json" (
    builtins.toJSON {
      exe = "${strataQ4Pkg}/bin/strata-q4-lite";
      args = [
        "--model"
        ultraPack
        "--ple-gguf"
        pleGguf
        "--max-ctx"
        (toString context)
        "--kv"
        "int8"
      ];
      cwd = "/var/lib/strata";
      # The serve layer's default tokenizer path is `<engine pkg>/share/strata/pack/full/tokenizer`,
      # which no package ships; Qwen4's tokenizer files live in the model repo's `tokenizer/`
      # folder (verified byte-for-byte against the repo's own SHA256SUMS), and serve generates
      # the vocab.json it needs into that directory on first start - so it must be writable,
      # which is why this names the model directory's copy, not a store path.
      tokenizer = "${qwen4Dir}/tokenizer";
      model_name = "qwen4-35b-a3b-ultra";
      # What the serve layer routes on (qwen4_kind.is_qwen4 / is_strata_build); both say
      # "Qwen4's Ultra build on the standalone host" and neither is a guess - they name
      # the same words upstream's own tables key on.
      arch = "qwen4exp_q4_lite";
      # The MTP draft layer: serve adds `--mtp <file> --spec 2` (K=2 is what upstream's
      # lanes measured, Q4-CORE #53/#56). "auto" lets it step off by itself if the engine
      # says mtp=0; there is no Loop key, because Loop is off by default upstream and its
      # HIP readiness is compile-checked only (see the header).
      qwen4_mtp = mtpFile;
      qwen4_mtp_mode = "auto";
      log = "/var/lib/strata/strata.log";
      # The names this server answers to.  nginx forwards the incoming Host header
      # upstream (NixOS' default `proxy_set_header Host $host`), and host_allowed() in
      # serve/server.py 403s anything unlisted - though with an api_key set that check
      # is skipped, so keep this list honest rather than load-bearing.  The front-door
      # row for strata-aibox.int.leighhack.org is what has to move with it
      # (common/front-door.nix + common/int-dns.nix; the guard in
      # machines/gw/int-dns.nix refuses a door that serves a name DNS does not answer).
      allowed_hosts = [
        lanAddr
        "strata-aibox.int.leighhack.org"
      ];
      api_key = apiKey;
      backend = "hip";
      # ROCm 10 instead of nixpkgs' ROCm 7.2, or not.  serve/server.py's child_env()
      # PREPENDS these to the engine's LD_LIBRARY_PATH, which is how a binary built
      # against 7.2.4 ends up running on 10.0.0 - and why the directories must exist,
      # which is why they are store paths (./rocm10-runtime.nix).
      lib_dirs = lib.optionals cfg.rocm10Runtime ["${rocm10}/lib"];
      env = {
        # gfx1035 -> gfx1030, unchanged from the Qwen3.8 era and unchanged in reason:
        # the card reports gfx1035, both engines are compiled for gfx1030, and upstream's
        # own Linux AMD packages draw the same arch line (hip-rx6000 is gfx1030/1031).
        HSA_OVERRIDE_GFX_VERSION = "10.3.0";
        HIP_VISIBLE_DEVICES = "0";

        # Kept from the Qwen3.8 config, because the mechanism is ROCr's and not the
        # engine's (upstream #750/#920): on this iGPU every GPU allocation is a KFD
        # userptr over the same DDR5 as the pinned host memory, and when the kernel
        # reclaims a pinned page the GPU's queues are suspended until it is restored.
        # strata-q4-lite pins host memory too (the PLE table and the expert tier are
        # host-resident by design), so the same trap is in reach and the same one-line
        # mitigation applies.
        HSA_USERPTR_FOR_PAGED_MEM = "0";

        # The GDN prefill scan runs FP32 on HIP (the WMMA chunk-scan variant is CUDA-only);
        # this sends every prompt token through the window kernels instead — the path Pascal
        # cards below sm_70 use by default, so it is a supported path, not an experiment.
        # Measured 2026-12-05 on the 8,809-token prompt: 232.5 s -> 223.7 s (-3.8%), GDN
        # stage -10%, generated tokens identical. The other levers measured the same day
        # (--chunk 4096, STRATA_Q4_TC_MIN_N, DENSE_TN, ONE_STREAM, NOFUSE, CPU governor,
        # the 0.1.75.0 bump) all moved nothing — see ./STRATA.md's 2026-12-05 section.
        STRATA_Q4_HIP_NO_CHUNK = "1";

        # The MoE prefill probe (./patches/strata-q4lite-prefill-q8.patch, applied by
        # ./strata-q4lite-package.nix): the routed experts' grouped kernels on dp4a with Q8_1 activations
        # instead of float ones. Measured 2026-12-05 on the 8,809-token prompt: 223.96 s -> 208.65 s
        # (-6.8%), moe_routed -21.5%, all other stages flat within 0.6%, quality 5/5 against the float path
        # (two answers byte-identical, three divergent-but-correct). Deterministic to 0.03 s across runs.
        # STRATA_Q4_PF_Q8=0 in this one place is the kill switch; the patch itself is a no-op without it.
        STRATA_Q4_PF_Q8 = "1";

        # The RDNA2 prompt kernels upstream merged for gfx1031/gfx1100 (2026-12-06 `556a2d980`, merged
        # `8564233ae`, already inside the flake's `7f7dda38` pin), unlocked for this iGPU by
        # ./patches/strata-q4lite-rdna23-gfx1030.patch.  Upstream's guard refuses an `integrated` device and
        # a card that does not name itself "RX 6700 XT", so all three lines are needed and the patch alone
        # would print `STRATA_RDNA23=1 refused on device 0`.
        #
        # Measured 2026-12-10 on the deployed argv, serve layer, one 6.9k-token cold read per arm, the SAME
        # binary both arms and only these three lines apart: **prefill 40.9 -> 50.0 / 50.1 tok/s (+22%,
        # 179 s -> 149 s; prompt_n 6,936 / 6,943 so neither arm hit the conversation cache)**.  That is the
        # wall this box has always had — at ~40 tok/s a 20k-token prompt is ~8 min.
        #
        # **The price, paid knowingly**: the same arms read `decode-400` **16.5 -> 10.2 tok/s (-38%)**.  It is
        # not the main engine's `rdna23_rx6700xt()` branches (relaxing only `q4_rdna23.cu` measured +17%
        # prefill and 16.6 -> 10.5 tok/s decode), and no env undoes it: on HIP `kTcDefault = 0` forces
        # `opt.tc_min_n = 0` (`q4_engine.cu:397`) and line 428 then raises the global `g_dense_tc_min_n` to 16
        # with no CLI to pin it, so the decode-side halo-reuse tests see a different threshold.  Pre-0.1.75.2
        # numbers (36.7 / 40.5 tok/s prefill, 14.0-16.6 decode) are therefore superseded on both axes, and
        # ./STRATA.md's stage ledger (gdn 37 / moe_routed 28 / attn 15 / hc_pre 14) predates this path.
        # Remove these three lines to go back; the patch is a no-op without them.
        STRATA_RDNA23 = "1";
        STRATA_RDNA23_RDNA2_PF = "1";
        STRATA_RDNA23_ALLOW_GFX1030 = "1";

        # Deliberately NOT carried over from the Qwen3.8 config, each because it names a
        # mechanism this engine does not have: STRATA_HIP_ADAPT_KERNEL_COPY and
        # STRATA_HIP_PROMPT_F16 are the flash_next engine's (its adaptive expert swaps
        # and its rocBLAS prompt GEMMs; strata-q4-lite links no rocBLAS at all), and
        # STRATA_WATCHDOG_S/STRATA_VERIFY_TRACE are that engine's verify-window stall
        # record (#267/#884/#29), whose whole write-up is ./STRATA.md and does not
        # transfer to Ling-lineage kernels. If a stall of this engine's own ever shows
        # up, its own knobs go in with its own receipts - not by inheritance.
      };
    }
  );
in {
  options = {
    services.strata = {
      enable = lib.mkEnableOption "Strata (Qwen4-35B-A3B, strata-q4-lite) on aibox's Radeon iGPU";

      displaceLlamaServer = lib.mkOption {
        type = lib.types.bool;
        default = true;
        description = ''
          Clear llama-server's wantedBy so the two do not fight for RAM at boot.
          Set false to keep llama-server starting (then strata must be started by
          hand after stopping it).  Note what that costs on the network: the
          `ai.int`/`ai.leighhack.org` vhosts proxy to llama-server's :8081.
        '';
      };

      rocm10Runtime = lib.mkOption {
        type = lib.types.bool;
        default = true;
        description = ''
          Load the ROCm 10.0.0 (TheRock) userspace runtime from ./rocm10-runtime.nix
          instead of nixpkgs' ROCm 7.2, by putting it in the run config's lib_dirs.
          The reason is upstream #879 (a non-finite / poisoned verify window), which
          the network's other Strata box reproduces on ROCm 7.2.x and not on 10.0.0
          with the same binary and source.  Set false to go back to the nixpkgs ROCm
          with no rebuild of the engine - one flag, one restart, and
          ./STRATA.md records what each runtime did on this card.
        '';
      };
    };
  };

  config = lib.mkIf cfg.enable {
    # The house "never give up" policy (common/systemd.nix): Restart=always plus
    # startLimitIntervalSec=0, so a startup that fails while a leftover engine
    # still holds the GTT keeps retrying instead of parking in `failed` (the
    # "killed engine keeps its GTT" crash-loop). RestartSec below paces each
    # attempt; the helper leaves it alone.
    systemd.services.strata = INFRA.mkNeverGiveUp {
      description = "Strata (Qwen4-35B-A3B across the Radeon iGPU, RAM and NVMe)";
      # Parked while a build runs, by a verb that always puts it back: ./offload.nix. This
      # is the unit whose 33-39 GiB arena is the reason the box stopped being the fleet's
      # builder (./STRATA.md), so the pause is the only window in which a big compile here
      # is safe rather than merely fast.
      after = [
        "network-online.target"
        "sys-subsystem-net-devices-vlan225.device"
      ];
      requires = ["sys-subsystem-net-devices-vlan225.device"];
      wants = ["network-online.target"];
      wantedBy = ["multi-user.target"];

      # Don't crash-loop before the hand-run model prep has produced a pack.
      unitConfig.ConditionPathExists = ultraPack;

      serviceConfig = {
        # Wait for the address before binding it -- the tftpd unit's measured fix, copied
        # for the same failure on the same address.  `10.3.1.32` comes from DHCP on
        # vlan225 and `systemd.network.wait-online` is disabled on this box
        # (machines/aibox/networking.nix:43), so `After=network-online.target` orders
        # against a target nothing holds open and the serve layer wins the race often
        # enough to matter: measured 2026-12-10 14:09-14:15, `cannot listen on
        # 10.3.1.32:8080: Cannot assign requested address [99]` eight times across five
        # boots, and the front door logged 39 `connect() failed (111: Connection
        # refused)` for `strata-aibox.int` in that 14:0x/14:1x hour alone (its journald, the
        # only witness -- the door keeps no access log, and this box's own
        # /var/lib/strata/strata.log logs no request lines at all, so neither can say
        # "served").  `mkNeverGiveUp` already kept the unit from parking in `failed`; the
        # point, as ./netboot.nix:84-97 puts it for the identical tftpd race, is to make
        # the *first* start succeed rather than the fourth.
        #
        # Both halves of the copy are load-bearing and neither is assumed (AGENTS.md rule
        # 10): `ip` is spelled absolutely because a unit's PATH is the five packages in
        # `path=:` -- coreutils, findutils, gnugrep, gnused, systemd -- and a bare `ip`
        # makes the gate itself fail 45 times, which is a worse version of the bug; and
        # the grep tests `${lanAddr}/` so it matches the CIDR suffix rather than any
        # longer prefix.  45 s stays under systemd's default start timeout and it fails
        # loudly rather than binding something else.
        ExecStartPre = "+${pkgs.bash}/bin/bash -c 'for i in $(seq 45); do ${pkgs.iproute2}/bin/ip -4 addr show dev vlan225 2>/dev/null | grep -q ${lanAddr}/ && exit 0; sleep 1; done; echo strata: ${lanAddr} never appeared on vlan225 1>&2; exit 1'";
        ExecStart = "${strataPkg}/bin/strata-server --engine strata --config ${configFile} --host ${lanAddr} --port 8080";
        # A store path is read-only only against **non-root**: 0444 files in 0555
        # directories, and root walks straight past that on ext4.  This unit has no `User=`,
        # so the first time the engine imports its Python control layer (`strata_control`),
        # CPython writes `__pycache__/*.pyc` **into the package's own store path** — and a
        # NAR records the file list and contents but *not mtimes*, so adding files breaks
        # the hash nix recorded.  Measured here 2026-11-16: 5 of 5 strata paths held
        # 14-56 post-registration .pyc files; `nix path-info` and the running engine looked
        # perfect, and the symptom appeared on services1 as `hash mismatch importing path`
        # 898 derivations into a `just check-build`.  Repaired by deleting them (caches are
        # regenerable; the engine never restarted) — `docs/nix-dev-workflow.md`, Gotchas,
        # owns the mechanism, and `common/store-hygiene.nix` is the weekly net that fails a
        # unit when it happens again.
        #
        # Not in the package wrapper (`strata-package.nix` already exports PYTHONPATH
        # there), because that would rebuild the 39 MB package for a runtime habit and
        # would still not cover a `nix-shell`-style root run.  Not a non-root `User=`
        # either, which is the structurally better answer: the engine needs the MEMLOCK
        # limit and the kfd/GTT access it has today, and that is a different experiment
        # than a one-token guard.
        #
        # The same line is in `machines/services2/strata.nix` on purpose: that box is
        # measured clean but has the identical shape (root, same package, no PYTHON* env),
        # and the only thing separating it is that nothing has imported `strata_control`
        # yet.  COST OF APPLYING THIS LINE: systemd restarts the unit, and an engine reload
        # here is tens of GB — it belongs in a window, not on top of an unrelated switch.
        Environment = ["PYTHONDONTWRITEBYTECODE=1"];
        # The engine log (config "log") is written here; StateDirectory creates it.
        StateDirectory = "strata";
        RestartSec = 10;
        # Loading the model is a multi-minute, tens-of-GB operation.
        TimeoutStartSec = "infinity";
        TimeoutStopSec = 120;
        # The resident expert arena is page-locked where it can be.
        LimitMEMLOCK = "infinity";
        # --- the two lines that make "this box's RAM is strata's" true ------------------
        # Measured, both failure modes, both on this box, both because nothing bounded
        # either side of it until 2026-11-23:
        #   * 2026-11-21 17:54-17:57 — the kernel OOM killer ended `strata` and
        #     `strata-host` twice (33-34 GiB anon each) while `mksquashfs` from
        #     netboot-recut.service was running, dying in kfd_ioctl_alloc_memory_of_gpu.
        #     The OOM killer scores by RSS, and the endpoint is the biggest thing here, so
        #     an unbounded build kills the service a person is talking to.
        #   * 2026-11-23 13:01:31 — the engine's own #29 watchdog ended it mid-decode with
        #     844 MiB RAM available, 2.2 GiB in swap and 34 189 major page faults in the
        #     process, after 9 599 ms of "the graphics driver paused the GPU … while Linux
        #     moved memory the GPU uses" in that request.  That pause *is* reclaim, on a
        #     card whose whole "VRAM" is GTT pages of the same DDR5 as the arena, and
        #     upstream's #649 is the same mechanism named from the other side: a
        #     memory-starved box misses the verify handshake.
        #     /proc/vmstat since boot said the rest: 53.9 M pages scanned in *direct*
        #     reclaim (~206 GiB), 46.6 M/61.1 M swap-ins/outs, 9.0 M major faults.
        # So: protect the arena from reclaim, and make the build the thing that dies.
        # `MemoryMin` is cgroup memory protection — the kernel reclaims from every other
        # group before it touches this one — and 40 GiB is the arena plus its caches
        # (measured unit peak 39.3 GiB via systemd, 46.1 GiB on the worst run) sized to
        # leave the 59 GiB box ~19 GiB for ./configuration.nix's capped build cgroup,
        # whisper, immich and the page cache.  It is protection, not a cap: the unit stays
        # unbounded above, because a MemoryMax here would OOM the engine itself.
        # `OOMScoreAdjust` then makes the ranking explicit: if the box does run out, a
        # compiler dies and the endpoint lives.  The negative adjustment is not a
        # privilege claim — leigh-admin has passwordless sudo here anyway — it is the
        # kernel being told which of two failures is the cheap one.
        MemoryMin = "40G";
        OOMScoreAdjust = -700;
        # No core dumps, and this is not hygiene: the engine's hang watchdog
        # (#29/#267) SIGABRTs itself, and on the R9700 box each dump was 32 GB of
        # weights and KV - here it would be more, on the filesystem that holds the
        # models - for a binary with no symbols to put in it.  The journal names the
        # stall (layer + token) and that is all a dump ever told you.
        LimitCORE = "0";
      };
    };

    # The two cannot be resident at once (see the header).
    systemd.services.llama-server.wantedBy = lib.mkForce (
      if cfg.displaceLlamaServer
      then []
      else ["multi-user.target"]
    );

    # No `services.nginx` here, on purpose, and it is a rule rather than an accident:
    # `gw` terminates TLS for every name the network has one of and serves every row
    # of `common/front-door.nix`, and `common/int-dns.nix` + `machines/gw/int-dns.nix`
    # are what keep the two in step.  This box used to expose the engine as
    # `aibox.int.leighhack.org/llm/`; since the front-door move aibox has no nginx,
    # and `strata-aibox.int.leighhack.org` is a row there pointing at 10.3.1.32:8080.
  };
}
