# Strata on services3 — Qwen3.8-Flash-Next **Q2_0** (the full 180B model) on the GTX 1080 Ti.
#
# Third Strata instance in the network and the one on the oldest card: services2
# runs the 1-bit Coder pack on an RTX 3060 (CUDA 13 / sm_86) and aibox runs the
# 125B IQ2_XS tier on a Radeon iGPU (HIP / gfx1030). This one is **CUDA 12.8 /
# sm_61 (Pascal)** — CUDA 13 cannot compile for GP102 at all — and
# ./strata-package.nix is where that decision lives and is explained. Read that
# header and machines/services2/STRATA.md before changing an engine flag here; the
# flags below are services2's, re-sized for this box, and every *variance* from
# them is called out.
#
# ## Why the full Q2_0 pack replaced Coder IQ1_M on this box (2026-12-10)
#
# The 1-bit Coder pack was always a concession to a RAM cap this box no longer
# runs under. This file's own first version said so: its 23.4 GiB arena was "the
# only pack that leaves ~10 GB for the OS … the full model's Q2_0 arena is 34 GiB
# and does not fit beside anything" — measured when `./bad-ram.nix` held the box to
# `mem=30G`. That cap is **off** now (`cap = null`, the 272 measured-bad pages
# reserved by `./bad-ram-kernel.patch.in`; the `services3-bad-ram: reserved 272
# measured-bad pages` line in `journalctl -k -b`, and
# `MemTotal: 40998676 kB` = 39 GiB live), so the arena ceiling moved and the
# ranking with it.
#
# Measured on this card 2026-12-10, same engine derivation, same two flags:
#
# | | Q2_0 (this unit) | Coder IQ1_M (before) |
# | --- | ---: | ---: |
# | decode | **27.1 tok/s** | 17.6-21 |
# | prefill, 4.7K | 502 tok/s | 464-471 |
# | prefill, 73K | **493** (73,534 tok in 149 s) | 507 at 77,612 |
# | needle, 23,512 / 73,534 | **HIT / HIT** | HIT at 77,612 |
# | load to `ready:` | ~50 s | ~55 s |
#
# So the 1-bit pack was not buying throughput — it was buying a smaller arena —
# and the 2-bit model is both the better model and the faster one here: +30 %
# decode, prefill within 3 %.
#
# **The SSD-overflow hypothesis, measured and set aside.** The engine's own sizing
# says the experts do not spill to disk at all on this box:
#
#     prefill plan inputs: 31.6 GiB experts, 4.6 GiB in the GPU caches,
#                          30.2 GiB RAM copy (2513 lend slots kept), file tier 0.0 GiB
#     FileExpertSource: 2513 of the prompt path's 2513 lendable slots keep their experts in RAM too
#
# N of N: the first request faults the resident arena in from the NVMe (69 GB read,
# 1,573 major faults) and every request after that reads `0.0 MB of expert reads;
# 0 major faults`. What makes the big model viable is the **RAM**, not the SSD.
# Re-verify with: `sudo grep -a 'lendable slots\|prefill plan inputs' /var/lib/strata/strata.log | tail -2`.
#
# ## Why not Magnitude (the other way to run a big model on 11 GiB)
#
# Magnitude is the engine built for exactly this shape — a 66 GB model over a small
# GPU, RAM and SSD — and it now runs on services2. It refuses this card by design,
# measured 2026-12-10 on this box with the driver shim in place (`libcuda.so.1`
# visible via `$ORIGIN/../runtime`): `GPU unavailable: unsupported device: NVIDIA
# GeForce GTX 1080 Ti: compute capability 6.1 is below the sm_80 emission floor`,
# and `magnitude devices list` reports `No devices detected` on a box whose Vulkan
# ICD enumerates the card — its Vulkan backend does not claim NVIDIA devices.
# Upstream issue #191 (sm_60/61/70 builds) is open and unreleased. Strata's sm_61
# CUDA build is therefore the only engine that puts a big model on this card
# today; re-verify with `magnitude hardware` after any Magnitude release.
#
# ## The two margins, and the one line to widen each
#
# **RAM:** 35 GiB used, **4.0 GiB available** against the engine's own
# `memory guard: … floor 2560 MiB` — ~1.4 GiB of real slack. This box runs nothing
# else that wants GBs (unlike aibox, which has an OOM history from exactly this
# kind of co-residency), but it is the tightest number here.
#
# **VRAM:** `646 MiB of VRAM free with everything loaded`, and the 12-token verify
# window captures at **546 MiB** — above the engine's 512 MiB paging guard by 34
# MiB. No `LOW: requests may stall` line and no GPU paging across a 73,534-token
# request, but thinner than the Coder pack ever ran. `--max-context 65536` halves
# the KV and gives back ~0.9 GiB, or `--vram-reserve-mib 512` prices the headroom
# into the expert cache instead; both are one line and neither is measured yet.
#
# ## Where the data lives (and why not in the store)
#
# The 476 GB NVMe (`nvme0n1`, SK hynix PC601, wiped 2026-11-21 — it still held a
# previous owner's ZFS pool, and the whole disk is now one ext4 filesystem,
# label `STRATA`, mounted at `/srv/strata`: ./hardware-configuration.nix). The
# GGUF shards, the prepared pack and the engine log are all there:
#
#   /srv/strata/models/Qwen3.8-Flash-Next-GSQ-RCO-Q2_0/  61.9 GiB of GGUF (2 shards)
#   /srv/strata/pack/q20-full                            the pack (~1.4 GB)
#   /srv/strata/mtp                                      the MTP draft (~6 GB, unused — see `useMtp`)
#
# None of it is in the store, and none of it is deployed: it is prepared ONCE by
# hand, and the unit carries `ConditionPathExists` on the pack index so it will
# not crash-loop before that exists. The hand-run recipe, in full:
#
#   STRATA=$(cd ~/Projects/infrastructure-nix-flake && nix build .#strata-cuda12 --no-link --print-out-paths)
#
#   # 0. is the card what this build thinks it is? (must print sm_61 / 1080 Ti)
#   $STRATA/bin/strata-device --list-devices
#   $STRATA/bin/strata-device --selftest
#
#   # 1. the shards, `sha256sum`-checked against the pins in `terminal/setup.py`'
#   #    ISTA_FILES (see the `ggufDir` comment below) BEFORE they are ever loaded:
#   mkdir -p /srv/strata/models/Qwen3.8-Flash-Next-GSQ-RCO-Q2_0
#   #   https://huggingface.co/ISTA-DASLab/Qwen3.8-Flash-Next-GSQ-RCO-GGUF/resolve/main/Q2_0/
#   sha256sum /srv/strata/models/Qwen3.8-Flash-Next-GSQ-RCO-Q2_0/*.gguf
#
#   # 2. the pack (index + dense.bin + tokenizer, ~1.4 GB) from SHARD 1 only — the tool
#   #    finds shard 2 beside it, and its `index.txt` line is the sizing receipt:
#   #    "1079 tensors, 303 served natively, 0 in extra.bin". `native_experts.txt` marks
#   #    it a native (IQ) pack, which is what makes `--spec` mandatory below.
#   mkdir -p /srv/strata/pack/q20-full          # /srv/strata/pack is root-owned: sudo mkdir + chown
#   $STRATA/bin/strata-prep iq_pack.py \
#     --gguf /srv/strata/models/Qwen3.8-Flash-Next-GSQ-RCO-Q2_0/Qwen3.8-Flash-Next-GSQ-RCO-Q2_0-00001-of-00002.gguf \
#     --out /srv/strata/pack/q20-full
#
#   # 3. the MTP draft runtime (OPTIONAL, and off below — see `useMtp`):
#   $STRATA/bin/strata-prep mtp_fetch.py fetch --out /srv/strata/mtp
#   $STRATA/bin/strata-prep mtp_fetch.py verify --out /srv/strata/mtp
#   $STRATA/bin/strata-prep mtp_pack.py --src /srv/strata/mtp \
#     --experts q2_0 --out /srv/strata/mtp/mtp-q2_0.gguf
#   $STRATA/bin/strata-prep mtp_rt.py --gguf /srv/strata/mtp/mtp-q2_0.gguf --out /srv/strata/mtp/rt
#   cp $STRATA/share/strata/data/draft_vocab.bin /srv/strata/mtp/rt/
#
# ## Access
#
# `http://${HOSTS.services3}:8080/v1` — 10.3.1.22 since 2026-11-25, the box's own
# address from common/hosts.nix, now a **wired** one in the services block (VLAN 225)
# rather than the Wi-Fi dongle's lease in VLAN 226 — with
# `Authorization: Bearer <strata_api_key>` on every `/v1/*` call; `/health` needs none.
# The door row is `strata3.int.leighhack.org` (common/front-door.nix, `strataBearer = true`),
# which is how every client should reach it: the engine's own Host check and the door's
# key injection are both satisfied by that name.
#
# The reason the box binds its LAN address instead of loopback is unchanged in kind but
# simpler in degree since the move: the door is still another box and this one has no
# firewall (`./vlan225.nix`, like every other services box — the network's filtering is
# the router's nftables), so the LAN ACL at the door is the gate. What did change is that
# the door and this origin are now in the **same** block: the row's upstream address is
# read from common/hosts.nix, so the row followed the move by itself, and the VLAN-225-to-VLAN-225
# hop replaced the cross-block one that ./llama.nix used to argue about at length.
#
# One caveat about `allowed_hosts` below, measured from `gw` on 2026-11-22 rather than
# read off the code: `curl` to this port answers **200 on `/health` with any `Host`,
# including `Host: example.com`**. That is the behaviour services2's module already
# records — upstream runs the Host check only when the engine has *no* key, and this
# engine has one — so listing the name here is documentation of intent, not the gate.
# The gate is the LAN ACL on the door row plus the key the door injects; do not cite
# `allowed_hosts` as a control in anything that needs one.
{
  config,
  lib,
  pkgs,
  INFRA,
  strata,
  ...
}: let
  HOSTS = import ../../common/hosts.nix;
  cfg = config.services.strata3;

  # The CUDA 12.8 / sm_61 engine. Same source as services2's and aibox's (one
  # `strata` input, so the three cannot drift), a different toolkit and arch. The
  # input is `flake = false` since upstream deleted its root flake.nix, so it *is*
  # the source tree — there is no `.outPath` to take (machines/services2/strata.nix
  # passes it the same way).
  strataPkg = pkgs.callPackage ./strata-package.nix {
    src = strata;
    stdenv = pkgs.cudaPackages_12_8.backendStdenv;
    cudaPackages = pkgs.cudaPackages_12_8;
  };

  # Where the hand-prepared data lives. One root, on the NVMe.
  # The two shards are ISTA-DASLab's own published Q2_0 set, `sha256sum`-verified
  # against the engine tree's `terminal/setup.py` `ISTA_FILES` pins before first load:
  #   shard 1  37623740192 B  69820c02ec7d0b45ef2ebb19d6620299db749fe2aded7f39f93c6b88b199b720
  #   shard 2  28800138432 B  316b46f3a2dbd68c900f43136ab9449f9dcc3725dfd8c794847c204bc161e113
  # Shard 2 is the PLE n-gram table, and it is byte-identical to every other size's
  # shard 2 in that repo — only shard 1 differs between IQ2_XS / Q2_0 / IQ3_XXS / IQ3_S.
  dataRoot = "/srv/strata";
  ggufDir = "${dataRoot}/models/Qwen3.8-Flash-Next-GSQ-RCO-Q2_0";
  packDir = "${dataRoot}/pack/q20-full";
  nativeGguf = "${ggufDir}/Qwen3.8-Flash-Next-GSQ-RCO-Q2_0-00001-of-00002.gguf";
  pleGguf = "${ggufDir}/Qwen3.8-Flash-Next-GSQ-RCO-Q2_0-00002-of-00002.gguf";
  mtpDir = "${dataRoot}/mtp/rt";
  # The full model's routing profile — **not** `expert-profile-coder.bin`, which is the
  # Coder fine-tune's (256 of 512 experts kept). The two are not interchangeable: the
  # wrong one is a wrong residency ranking, not a refusal. Both ship in the package.
  expertProfile = "${strataPkg}/share/strata/data/expert-profile.bin";

  # The MTP draft head. **Off on the first bring-up on purpose**: it costs
  # roughly a gigabyte of the 11 GB of VRAM that the expert cache would
  # otherwise have, and this box has ~4x less VRAM than the card Strata's own
  # numbers come from. Turn it on only after a baseline decode rate exists to
  # beat — `--spec 4 --spec-min-p 0.5` — and measure it; on a card this slow it
  # is a real candidate for a win, but an unmeasured one.
  useMtp = false;

  # VRAM budget, written down because every number here is a choice:
  #   dense weights + buffers   ~5 GiB   (services2's measured figure for this pack)
  #   KV int8 @ 131072          ~1.8 GiB (services2's measured slope for this pack)
  #   expert cache              auto     = whatever is left (4.64 GiB ⇒ 3,607 experts)
  #   free with everything up   646 MiB (see "The two margins" above)
  #
  # **131072 since 2026-11-21, raised from the 32768 it first booted at.** The first
  # boot measured 10,447 MiB of the card's 11,264 used with 716 MiB free at 32K, and
  # `--expert-cache auto` re-sizes from what is left rather than refusing, so the
  # extra ~1.35 GiB of KV is taken out of the cache: ~4,100 slots become ~2,700, which
  # is where a token's missed expert goes from a VRAM read to a RAM or SSD read. That
  # is the price, and it is paid in decode rate, not in correctness. The model is
  # trained well past this (services2 serves the same pack at 131072), and the RAM
  # side does not move — the KV stays in VRAM, which is what `setup.py`'s
  # `kv_streaming_wanted` rule says once the arena is resident.
  #
  # Watch the engine's own warning after the load: a `LOW: requests may stall; add
  # --vram-reserve-mib` line means the cache took too much of the card and this is one
  # line to walk back (65536 halves the KV and gives back ~0.9 GiB).
  context = 131072;

  engineArgs =
    [
      "--pack"
      packDir
      "--native"
      nativeGguf
      "--ple-gguf"
      pleGguf
      "--expert-profile"
      expertProfile
      "--expert-cache"
      "auto"
      "--prefill"
      "auto"
      "--max-context"
      (toString context)
      "--kv"
      "int8"
      # **The K/V's *tier* — and why nothing is spelled for it here.** On 2026-11-22
      # someone read the live start and thought the K/V should stop living in VRAM,
      # so `--kv-resident 32768` was written into this list; it was **reverted the
      # same day**, unrewarded, before any switch of this box carried it. What the
      # live log said then and says still — on the Coder pack (`1690 of 1690`) and on
      # Q2_0 (`2513 of 2513`, measured 2026-12-10) alike — is that this box is already
      # at the top of its own ladder: `FileExpertSource: N of the prompt path's N
      # lendable slots keep their experts in RAM too` and `resident RAM mode: … (no
      # file reads)` — see `machines/services3/README.md` ("The RAM tier, measured")
      # for the whole ladder and both re-verify blocks. `git log -S --kv-unloaded --
      # machines/services3/` answers nothing: the `--kv-unloaded 16384 16384 0 0`
      # the README quotes was applied by hand at a console, never by this module,
      # so it is not in this start and cannot be assumed. If the K/V tier is wanted
      # here, measure it: read the `expert cache auto: N GiB free … -> N slots` line
      # before and the `lendable slots` line after, and land it as its own commit —
      # never inside one whose subject is something else.
      # Low-RAM mode: the arena (31.6 GiB of experts, of which 4.6 GiB fits the card)
      # is larger than this card, so the experts the GPU cache does not hold are
      # copied into RAM once (--resident-experts) instead of being read back through
      # the file cache (--mmap-experts). The 39 GiB this box reports live (see "Why
      # the full Q2_0 pack…") is what makes that the right trade here, and it is the
      # mode upstream's own docs name for "a 32 GB PC with a 12 to 16 GB GPU".
      "--resident-experts"
      # **The verify window, and it is not optional on a native (IQ) pack.** The engine
      # refuses one without `--spec T (T >= 2)` — measured 2026-11-21: `strata
      # generate: ... is a native (IQ) pack: it needs --native SHARD1, --spec T (T >= 2)
      # and --prefill CHUNK`, with `--prefill auto` resolving later and `--native`
      # already given, so `--spec` was the only thing missing. It is the speculative
      # window width, and it drives the **prompt-lookup (suffix) drafter**, which is on
      # by default and needs no MTP weights — so a window is useful here even with
      # `useMtp = false`. `--spec-min-p` is the acceptance floor the draft policy uses
      # before it will spend a verify row.
      "--spec"
      "4"
      "--spec-min-p"
      "0.5"
      # **The conversation cache (parking) — on by the engine's own sizing, with one guard added here.**
      # Nothing in this argv asks for it: with no cache option set, the engine sizes it from the RAM
      # left after the model loads and prints the number — measured 2026-12-10 on this unit:
      # `conversation cache sized from the free RAM: 4096 MiB for up to 4 parked conversations`.
      # And it **restores**, which the network's open finding said it never did on this box:
      # `conversation cache: restored 79143 tokens (live) in 142.7 ms`, `parked 110861 tokens …
      # reused_kv_bytes=1124421120` (~1.05 GiB read back) and `borrowed 10207 tokens from a parked
      # conversation, which stays parked, in 56.6 ms` — 13 nonzero `reused_kv_bytes` lines in one
      # day's log. `docs/follow-ups.md`'s "parks and never restores: `reused_kv_bytes = 0`" was
      # measured 2026-11-22 on the 1-bit pack and is corrected there with these receipts.
      #
      # **The one flag added, and why it is free.** `--conversation-cache-min-tokens 1024` parks
      # only conversations of at least N tokens, so a short side request cannot take a slot from a
      # long agent history. It costs no RAM and cannot slow a request; it only declines a park.
      # Today's log is the argument for it: `parked 119 tokens`, `parked 85 tokens` and
      # `dropped 1 superseded copy` sit beside `parked 110861 tokens` — with only 4 slots, a
      # 85-token title request competes with a 110K conversation for one of them.
      #
      # **Why nothing bigger is spelled here, and what would have to be paid for it.** The cache
      # switches itself off under load, and the arithmetic says why: a 110,861-token conversation
      # parks at `snapshot_bytes=2404410124` — **2.24 GiB for one agent turn** — while this box's
      # `MemAvailable` sits ~572 MiB above the engine's own `--conversation-cache-min-free-mib 2560`
      # floor (`conversation cache off: not enough free RAM to park conversations`). The 31.6 GiB
      # expert arena and the park cache are drawing on the same 39 GiB, so *holding* parking for
      # agent-sized turns means taking RAM out of the arena — `--resident-budget-gib`
      # (`STRATA_RESIDENT_HEADROOM_GIB` upstream), which services2 priced at "91 % of lendable
      # slots uncovered, a 61K prompt read at 943 tok/s against 1 200" on a box with a faster drive
      # than this one's measured 2.50 GB/s. That trade is the operator's, not a default to slip in
      # beside a pack change: `FileExpertSource: 2513 of 2513` (N of N) is this box's documented
      # best, and this file's whole thesis is that RAM is what makes the 2-bit pack viable here.
      # `--conversation-spill-dir` (the SSD tier) is **not** the one-line fix `docs/follow-ups.md`
      # hypothesised: services2's receipt — "the SSD tier cannot rescue a park the RAM cannot
      # capture" — is what today's `off: not enough free RAM to park` line demonstrates, since the
      # refusal is on the park itself and there is nothing to spill. Re-verify with:
      # `sudo grep -a 'conversation cache' /var/lib/strata/strata.log | tail -5`.
      "--conversation-cache-min-tokens"
      "1024"
    ]
    ++ lib.optionals useMtp [
      "--mtp"
      mtpDir
    ];

  apiKey = builtins.readFile (config.sopsSecretText "strata_api_key");

  configFile = pkgs.writeText "strata-q2_0-sm61.json" (
    builtins.toJSON {
      exe = "${strataPkg}/bin/strata";
      args = engineArgs;
      cwd = "/var/lib/strata";
      tokenizer = "${packDir}/tokenizer";
      # The engine's own name for the model, and therefore the menu's join key:
      # `common/llm-plans.nix`'s `pack` for this row is this exact string, because
      # `crates/llm-hub/src/plan.rs` joins `<box>/<pack>` against what the engine
      # lists in `/v1/models`. A drift here is a row that reads `absent`.
      model_name = "qwen3.8-flash-next-q2_0";
      log = "/var/lib/strata/strata.log";
      allowed_hosts = [
        "${HOSTS.services3}"
        "services3"
        "strata3.int.leighhack.org"
      ];
      api_key = apiKey;
      backend = "cuda";
      # libcuda.so.1 is the driver's, which NixOS exposes here; the toolkit's own
      # libraries are on the binary's RUNPATH.
      lib_dirs = ["/run/opengl-driver/lib"];
      env.CUDA_VISIBLE_DEVICES = "0";
      # **The one card-specific switch that matters on Pascal.** A consumer
      # Pascal GPU (GP102 included) runs FP16 arithmetic at 1/64 of its FP32
      # rate, so cuBLAS's FP16-operand GEMMs are the slowest thing on the card
      # — this makes the large dense projections `cublasSgemm` on FP32 copies
      # instead, which is the same route upstream measured as a large prompt win
      # on a Tesla P40 (the other sm_61 card: 430-474 tok/s from 360-432).
      # Upstream says to run `gemm_f32_parity` (a `-DSTRATA_BUILD_TESTS=ON`
      # build) against your toolkit's cuBLAS before setting it, because the
      # equality is a property of the cuBLAS build; that check has NOT been run
      # here, and the honest statement is "faster, rounding-equivalent by
      # upstream's measurement on another sm_61 card, unverified on ours".
      # Revert is deleting the line.
      env.STRATA_DENSE_F32 = "1";
    }
  );
in {
  options.services.strata3 = {
    enable = lib.mkEnableOption "Strata (Qwen3.8-Flash-Next Q2_0, 180B) on services3's GTX 1080 Ti (CUDA 12.8 / sm_61)";
  };

  config = lib.mkIf cfg.enable {
    # The engine's arena is shared memory by `--resident-experts`, and shmem is
    # swappable; with no swap on this box the setting only decides what the
    # kernel reaches for under page-cache pressure. It is services2's dial for
    # the same reason (that file measured it) and it costs nothing to agree.
    boot.kernel.sysctl."vm.swappiness" = 10;

    # A driver bump + a `switch` leaves the old NVIDIA module under new
    # user-space; strata then cannot reach the card and `strata3.int` 502s with
    # every unit healthy. The guard makes the unit say so, and mkNeverGiveUp
    # below keeps it retrying until the reboot. common/gpu-driver-match.nix.
    infra.nvidiaDriverMatchGuard = {
      enable = true;
      units = ["strata"];
    };

    systemd.services.strata = INFRA.mkNeverGiveUp {
      description = "Strata (Qwen3.8-Flash-Next Q2_0 across the GTX 1080 Ti and RAM)";
      after = ["network-online.target"];
      wants = ["network-online.target"];
      wantedBy = ["multi-user.target"];

      # Don't crash-loop before the hand-run model prep has produced a pack.
      unitConfig.ConditionPathExists = "${packDir}/index.txt";
      # The pack is on a separate filesystem, so the condition and the engine both have
      # to come after it is mounted. Without this, a boot can evaluate
      # ConditionPathExists against the still-empty mountpoint, skip the unit as "not
      # met" and leave an engine that never starts and nothing failed.
      unitConfig.RequiresMountsFor = dataRoot;

      serviceConfig = {
        ExecStart = "${strataPkg}/bin/strata-server --engine strata --config ${configFile} --host ${HOSTS.services3} --port 8080";
        StateDirectory = "strata";
        RestartSec = 10;
        # Loading the model is a multi-minute, tens-of-GB operation.
        TimeoutStartSec = "infinity";
        TimeoutStopSec = 120;
        # The resident expert arena is page-locked where it can be.
        LimitMEMLOCK = "infinity";
      };
    };
  };
}
