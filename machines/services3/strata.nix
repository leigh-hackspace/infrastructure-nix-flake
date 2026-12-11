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
# kind of co-residency), but it is the tightest number here. Measured again at
# 13:19 with real agent traffic: **2.30 GiB available — *below* that 2560 MiB
# floor, i.e. negative slack**, which is why the conversation cache below now buys
# its RAM from the expert complement (`STRATA_RESIDENT_HEADROOM_GIB`, in
# `engineArgs`' block) instead of asking for a park the floor cannot admit.
# **Measured on the box after that purchase (2026-12-10, 13:31 start):** the
# complement `30.23 GiB of experts in RAM` → **`27.21 GiB`** (`resident 27.21 GiB,
# pinned 27.00 GiB`), `prefill plan inputs: … 27.2 GiB RAM copy (165 lend slots
# kept) … 6.0 GiB available for the page cache`, and `MemAvailable` settling at
# **3.70 GiB** under load — above the 2560 MiB floor with ~1.2 GiB of margin, and
# enough to admit the 1.87 GiB snapshot the log then restored.
# Re-verify with: `free -b | awk '/Mem:/{print $7/2**30}' && sudo grep -a 'resident RAM:\|prefill plan inputs' /var/lib/strata/strata.log | tail -2`.
#
# **VRAM:** `646 MiB of VRAM free with everything loaded`, and the 12-token verify
# window captures at **546 MiB** — above the engine's 512 MiB paging guard by 34
# MiB. No `LOW: requests may stall` line and no GPU paging across a 73,534-token
# request, but thinner than the Coder pack ever ran. `--max-context 65536` halves
# the KV and gives back ~0.9 GiB, or `--vram-reserve-mib 512` prices the headroom
# into the expert cache instead; both are one line and neither is measured yet.
#
# ## 2026-12-10: 262144, paid for with the KV format
#
# Asked: can this box reach 256K? **Yes — but only with `--kv q4_0`, and the cost is
# long-document precision, not speed.** The arithmetic is on the card, not on the RAM:
# the engine calls 10.9 GiB of the 11,264 MiB usable and gave the expert cache 5.43 GiB
# of it at 131072/int8 (`expert cache auto: 5.43 GiB free … -> 3607 slots`, 1.287 MiB a
# slot), leaving 307–650 MiB free with the drafter's 12-token verify window already
# eating 546–634 MiB of that. Doubling the window with **int8** is simply not there —
# measured on this card by hand-running the same flags once (`--max-context 262144
# --kv int8`, strata stopped so the arena is free): the engine's own sizing takes the
# cache's free RAM from 5.43 GiB to **3.66 GiB** and the cache from **3607 slots to 2234**
# (**−1373, −38 %**), the 12-token verify window captures at **542 MiB** and `nvidia-smi`
# then reads **509 MiB free** — *below* the 512 MiB the engine treats as its paging guard,
# before a request has taken anything. services2 ran the same arm on this pack and got
# slots 1781 → 785, prompt chunk 7680 → 2048 and a 127K read at 744 tok/s instead of 1118
# (`machines/services2/STRATA.md`, "Context and the KV cache"), and this box is the more
# exposed of the two — its decode is PCIe-bound with only 4.28 GiB of a 31.6 GiB arena on
# the card, so taking 38 % of the cache back comes out of tok/s, not out of headroom.
# `q4_0` costs **+0.2 GiB over what is already spent**: 3327 slots (−280, −7.8 %), chunk
# still 8192. `k8v4` is the middle ground at ~+0.93 GiB ≈ 740 slots and "more precise than
# `q4_0` on long documents, prompts 2–5 % slower"; it is the fallback if the answer key moves.
#
# **What 256K does *not* buy here: conversation parking.** A park on this pack measures
# ~20.5 KiB/token, so a full 262,144-token window is a **5.4 GiB snapshot** — above the
# `--conversation-cache-mib 8192` ceiling (one park, not two) and above what
# `MemAvailable` can admit beside the 2560 MiB floor (measured 3.5 GiB on this box at
# 131072). The `--conversation-spill-mib 12288` tier can *hold* two such parks but cannot
# capture one the RAM will not take, and a restore from it is 5.4 GiB at this drive's
# measured 2.50 GB/s, ~2.2 s. So the window is bought and full-window parking is not:
# the `175,090 ms → 3,275 ms` reuse win is bounded by RAM, not by `--max-context`. Do not
# lower `--conversation-cache-min-free-mib` to answer that — on a swapless box that flag
# is the OOM guard, and the honest next step is the two 16 GiB DIMMs `./README.md` names.
#
# **Re-verify with** (all four, after any start of this unit):
#   sudo grep -aE 'engine started|expert cache auto:|prompt chunk auto|resident RAM:' /var/lib/strata/strata.log | tail -4
#   nvidia-smi --query-gpu=memory.used,memory.free --format=csv
#   python3 machines/services2/strata-tune/strata-needle.py https://strata-services3.int.leighhack.org 262144   # must be 2/2; measured prompt_n=241183, and asking it for 300000 is an HTTP 400, so 262144 is never itself the prompt_n
#   sudo grep -aE 'conversation cache: (parked|restored|skip parking|off)' /var/lib/strata/strata.log | tail -6
# A `LOW: requests may stall` line or a verify capture under 512 MiB is the walk-back:
# `--max-context 196608` or `--kv k8v4`, one line each.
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
# The door row is `strata-services3.int.leighhack.org` (common/front-door.nix, `strataBearer = true`),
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
  #   dense weights + buffers   ~5.5 GiB (10.9 GiB the engine calls usable, less the
  #                             5.43 GiB it reported free for the cache at the 131072 start)
  #   KV q4_0 @ 262144          1.92 GiB (7.3 KiB/token; int8 at the same window measured
  #                             3.66 GiB of cache RAM left, i.e. ~1.8 GiB more spent)
  #   expert cache              auto     = whatever is left (5.07 GiB ⇒ 3327 slots)
  #   free with everything up   ~600 MiB, of which the drafter's verify window takes ~550
  #
  # **262144 since 2026-12-10; 131072 before that, and 32768 at the very first boot.** The
  # whole argument is in the header above: at 32K the first boot used 10,447 MiB of the
  # card's 11,264 with 716 MiB free, and `--expert-cache auto` re-sizes from what is left
  # rather than refusing, so every doubling of the window comes out of the cache — which is
  # where a token's missed expert goes from a VRAM read to a RAM or SSD read, i.e. out of
  # decode rate. 262144 is affordable only because `--kv q4_0` makes the KV *smaller per
  # token* than the int8 it is replacing at half the window. 262144 is also the model's
  # **trained** `ctx_train`, so nothing here needs rope scaling (services2's row serves the
  # same pack at 262144).
  #
  # Watch the engine's own warning after the load: a `LOW: requests may stall; add
  # --vram-reserve-mib` line means the cache took too much of the card and this is one
  # line to walk back (`196608`, or `k8v4`).
  context = 262144;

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
      "q4_0"
      # **Why q4_0 and not int8: the window has to be paid for, and this card has no
      # headroom to pay it in GiB.** Hand-measured on this card, `int8` at 262144 leaves the
      # cache 2234 slots (3607 at 131072) and the card 509 MiB free after the verify window
      # — under its own 512 MiB paging guard; `q4_0` is 1.92 GiB, which is ~0.2 GiB more
      # than the int8 this box was already carrying at 131072, and 3327 slots. The price is precision on long documents, not
      # throughput: upstream's kv bench puts q4_0 at +13 % perplexity vs int8 on 8K-token
      # documents (KL 0.297 from fp16) while int8 is indistinguishable from fp16, and
      # `k8v4` sits between them at 2.65 GiB, "more precise than `q4_0` on long documents,
      # prompts 2–5 % slower". The answer key and a 262K needle are the gate for this line
      # (see the header's re-verify block); if either moves, `k8v4` is the fallback and it
      # costs ~740 cache slots.
      #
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
      # **The conversation cache (parking), bought with the expert complement.** The ranking is
      # the operator's, stated 2026-12-10: *"conversation parking is more important than raw
      # speed. if ram must be sacrificed, so be it"*. So this block spends RAM (headroom, below)
      # and pays for it in prompt reads — the opposite of every other trade this file makes.
      #
      # **Proven on the box the day it shipped (2026-12-10, 13:31 start, two alternating
      # conversations through `/v1/chat/completions`):**
      #
      #   * `parked 82927 tokens in 877.3 ms; parked=1 bytes=2006081564 evictions=0 snapshot_bytes=2006081564`
      #     — a **1.87 GiB** snapshot admitted, where the 04:15 run refused 1.4 GiB with `short by
      #     2034 MiB`; then `restored 82927 tokens (live) in 147.2 ms` and
      #     `prompt 83754 tokens = 82927 reused + 827 read in 3275 ms` against the same prompt's
      #     cold `0 reused + 82826 read in 175090 ms` — **175 s → 3.3 s, a 53x return.**
      #   * `parked 84112 … reused_kv_bytes=1178184192` (~1.1 GiB read back) and `restored 11949
      #     tokens (checkpoint) in 70.5 ms`, with `parked=2 … evictions=0` — both conversations
      #     held at once, nothing evicted, which is what the 04:15 run's `evictions 0 → 5` was.
      #
      # **What `--conversation-cache-mib 8192` did, and did not, do.** Measured on the run that
      # flag shipped into (`engine started` 04:15:44 → 13:19, 979 lines): it removed the
      # `conversation cache off: not enough free RAM to park conversations` verdict — **0 lines
      # this run, 9 on the run before** — and that is the whole of it. The same run parked 7
      # times and **restored 0** (`restored `: 0, `borrowed `: 0, nonzero `reused_kv_bytes`: 0)
      # while `evictions` climbed 0 → 5, because two gates it does not touch were shut:
      #
      #   * `skip parking (physical RAM admission; need 2372 MiB plus 2560 MiB floor, 2137 MiB
      #     available … short by 2795 MiB, more than the 2 parked hold (1033 MiB), so none was
      #     evicted)` × 4 — a park costs ~20.5 KiB/token on this pack (`parked 110861 tokens …
      #     snapshot_bytes=2404410124` = 2.24 GiB) and must fit **above** the 2560 MiB floor,
      #     while `MemAvailable` measured **2.30 GiB**: negative slack, so no snapshot of any
      #     size is admissible and a ceiling cannot manufacture RAM.
      #   * `the reply this request replaces is not parked (3278 tokens past the turn checkpoint
      #     at 108957)` × 17 — the live conversation had advanced past the checkpoint its own
      #     snapshot sits at, so there was no copy *of it* to supersede. Not a fault: a growing
      #     turn is served by `--prompt-cache` (`prompt 53999 tokens = 53524 reused + 475 read
      #     in 1913 ms … 6 checkpoints` — 99 % reuse with the conversation cache contributing
      #     nothing), and the parked slots exist for the conversation you come **back** to.
      #
      # **The floor gates `restored` too, and that is what makes the headroom line mandatory.**
      # `--help`: `--conversation-cache-min-free-mib N … RAM floor … when parking, saving **or
      # restoring** a session`. So a full-window (131072-token) snapshot costs ~2.6 GiB to write
      # *and* ~2.6 + 2.5 GiB available to read back. This box had 2.3, so the repair is real RAM
      # (`STRATA_RESIDENT_HEADROOM_GIB` below), never a lower floor: with **no swap** on this box
      # that floor is the only guard between a park and the OOM killer stopping a mid-request
      # engine, so it stays at upstream's 2560, spelled rather than inherited. Re-verify with
      # `sudo grep -aE 'conversation cache: (parked|restored|skip parking|evicted)' /var/lib/strata/strata.log | tail`.
      "--conversation-cache-mib"
      "8192"
      # 2560 is upstream's default, spelled so that a refusal line's `plus 2560 MiB floor` reads
      # as the config it names. It is deliberately **not** lowered to services2's 1024: that line
      # exists because services2's slack (1 894–2 436 MiB) is *smaller than the default floor*, so
      # nothing parks at any size. Here the headroom purchase puts available above floor + the
      # biggest snapshot this window can produce, which buys the park without selling the guard.
      # If `short by` survives at ~6 GiB available, the sessions are bigger than the arithmetic and
      # `1024` is the last flag before the DIMMs (`./README.md`) — say so in the commit, because it
      # spends the OOM margin on a swapless box.
      "--conversation-cache-min-free-mib"
      "2560"
      # Park only conversations worth a slot (upstream 0 = park everything): today's log had
      # `parked 119 tokens` and `parked 85 tokens` beside `parked 110861 tokens`, and with 4 slots
      # an 85-token side request competes with a 110K agent history. Costs no RAM, cannot slow a
      # request, only declines a park (`skip parking (629 tokens, below the 1024 minimum)`).
      "--conversation-cache-min-tokens"
      "1024"
      # **The SSD tier — the half that stops an eviction being a loss, and the reason `evictions=5`
      # was a bug report.** `--pack` sits at `/srv/strata/pack/q20-full`, not under `<data>/packs`,
      # so the engine starts `conversation cache: no SSD tier: no data folder (--pack is not under
      # <data>/packs; --conversation-spill-dir sets one)` and every `evicted 2 parked conversations
      # to admit this snapshot` above threw that session away — which is one reason nothing came
      # back to be `restored`. With the tier named, a park the RAM budget evicts, or a captured one
      # the post-capture floor re-check refuses, becomes a session file that still restores.
      #
      # It is the second half of this change, never a substitute for the first: services2's code
      # read (`conversation_memory.hpp:143` decides the park *pre-capture*; `ConversationSpill` is
      # fed only by an eviction or a post-capture refusal, `machines/services2/STRATA.md`) is what
      # says the disk cannot rescue a park the RAM cannot capture.
      #
      # `/srv/strata`, not services2's `/var/lib/strata`: this box's root filesystem has 51 GiB
      # free and the NVMe 325 GB, and `RequiresMountsFor = dataRoot` already orders the unit after
      # the mount. `12288` is ~4 full-window parks at the ~20.5 KiB/token this pack measures, on a
      # drive measured at 2.50 GB/s (slower than services2's, so a restore from the tier costs more
      # here). The tier is **not durable across a restart** — a start removes spill folders whose
      # lock nobody holds (`clean_dead`) — so a deploy costs every parked session one full
      # re-read; check for the `no SSD tier` line after any start, as its absence is the only
      # proof the flag took.
      "--conversation-spill-dir"
      "${dataRoot}/conversation-spill"
      "--conversation-spill-mib"
      "12288"
    ]
    ++ lib.optionals useMtp [
      "--mtp"
      mtpDir
    ];

  apiKey = builtins.readFile (config.sopsSecretText "strata_api_key");

  # **Editing anything in this JSON stops a live engine mid-request.** The file *is*
  # `ExecStart`'s `--config` argument, so a new `allowed_hosts` name, one `args` flag or one
  # `env` value moves the store path, `switch-to-configuration` therefore stops the unit (the
  # unit declares no inhibitor, and `Checking switch inhibitors...` passes vacuously), and the
  # caller whose request was streaming gets `[strata] done: N tokens … (error, cancel=False)`
  # and then `the engine stopped unexpectedly (process exited; status unavailable)`. That last
  # line's "the usual cause is running out of RAM" is upstream's guess at an *unreadable*
  # exit status — a child reaped after `SIGTERM` has no integer status to report — and it is
  # the wrong guess here: the truth is in `journalctl -u strata`, which reads `Stopping
  # Strata …` then `Deactivated successfully` with no `oom-kill` line in `journalctl -k`.
  # Batch such edits, and read the unit's journal before believing the engine's advice.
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
        "strata-services3.int.leighhack.org"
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

      # **The money for the parking block above: ~4 GiB out of the expert complement.**
      # `--resident-experts` is documented as "the low-RAM PC's resident mode (setup): …
      # 4 GiB headroom, plain mmap if it does not fit", and `--ram-keep-gib` names
      # `STRATA_RESIDENT_HEADROOM_GIB` as the override that "decides the headroom instead".
      # The default 4 is what left `MemAvailable` at 2.30–3.9 GiB against a 2560 MiB floor —
      # i.e. every `skip parking … short by 2034-2795 MiB` line in the log above. 4 → 8 should
      # land the `resident RAM: 30.23 GiB of experts in RAM` copy ~4 GiB lower and available
      # at ~6 GiB, which clears floor + a 2.6 GiB full-window snapshot with ~1 GiB to spare.
      #
      # **The price, measured on the box rather than borrowed from services2: ~4 % of prefill.**
      # Fewer resident experts means the prompt path reads them off the NVMe, and the engine says
      # so at start: `FileExpertSource: 165 of the prompt path's 2513 lendable slots keep their
      # experts in RAM too` and `WARNING: 2348 of 2513 lendable slots (93%) will read their
      # experts from the pack during a long prompt … one measurement: 18% uncovered cost 26%`.
      # services2 set the same 8 GiB and priced it at `943 tok/s against 1 200` (~21 %) on a
      # faster drive. **Measured here, same day, on this 2.50 GB/s drive:** the first cold reads
      # ran `prompt 11954 tokens = 0 reused + 11954 read in 23989 ms (498.3 tok/s)` and
      # `prompt 82826 tokens = 0 reused + 82826 read in 175090 ms (473.0 tok/s)`, against the
      # **493-502 tok/s** this file measured at 73K *before* the purchase — so the 93 % line's
      # "26 %" cliff did not materialise on this box; **the cold-prefill cost is ~4 %.** What the
      # purchase bought is in the next block: `175 090 ms → 3 275 ms` on the same conversation.
      #
      # **The two lines that decide whether it worked, in this order:**
      #   sudo grep -aE 'resident RAM: [0-9.]+ GiB of experts|lendable slots|prefill plan inputs' /var/lib/strata/strata.log | tail -4
      #   sudo grep -aE 'conversation cache: (parked|restored|skip parking|evicted)' /var/lib/strata/strata.log | tail
      # A `restored N tokens` line with no `short by` = the trade is being paid for. `165 of 2513`
      # is the receipt for the RAM, not a fault. `skip parking … short by` again at ~3.7 GiB
      # available means the conversations outgrew the arithmetic; the answers are the two 16 GiB
      # DIMMs `./README.md` names, or the floor line above going to 1024 — in that order, because
      # the floor spends the OOM guard on a swapless box.
      env.STRATA_RESIDENT_HEADROOM_GIB = "8";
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
    # user-space; strata then cannot reach the card and `strata-services3.int` 502s with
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
