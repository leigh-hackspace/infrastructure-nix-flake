# The packs services2 can put on its RTX 3060, as one fact with two readers.
#
# DATA — plain attrset, imported by `./llm-node.nix` (which renders it into the
# `/etc/llm-node/packs.json` the controller reads) and by
# `common/check-llm-plans.nix` (which compares it with the router's menu). It is not a
# module and defines no options, because a fact that lives in a module cannot be checked
# from a pure evaluator, and this one has to be.
#
# ## Why a file and not two
#
# `common/llm-plans.nix` states that the menu offers `services2/inkling-2-mini`; something
# on the box has to state that it can actually load that pack, with which command, at what
# cost. If those were written down twice, the menu could offer a pack the box refuses — which
# is the drift `docs/pi-agent-models.md` is about, in a new costume. So the box declares its
# packs here, the router's table is checked **against** it, and the ids are the only part the
# two share: the command line stays on the box, because it contains paths, a key file and
# flags this box measured.
#
# ## What the argv arrays are, and why they are not written here
#
# They are *rendered* by `./llm-node.nix` from the same attrs the systemd units use — for
# the Coder pack, literally the config file `./strata.nix` already builds (its `exe`, its
# measured `engineArgs`, its vision block, its key). A second copy of those flags in a data
# file would be a second engine with the same name and different behaviour, and every tuning
# decision in `STRATA.md` would apply to only one of them. So this file names the packs, and
# `./llm-node.nix` supplies the commands.
{
  # Menu order is the order a person reads the page in; the join is by id, never by order.
  # `muse-glimmer-1.5-30b` leads because it is the boot pack: Betelgeuse's agent profile at
  # 262144 tokens with its mixed DFlash draft. `qwen3.8-flash-next-q2_0` remains one `ensure`
  # away. `qwen4-35b-a3b-balanced` is the quality row.
  order = [
    "muse-glimmer-1.5-30b"
    "qwen3.8-flash-next-q2_0"
    "qwen4-35b-a3b-balanced"
    "qwen4-35b-a3b-ik-iq4_xs"
    "qwen3.8-flash-next-coder-iq1m"
    "inkling-2-mini"
  ];

  packs = {
    # **There is no NVFP4 row here any more.** Magnitude — the second engine on this card, with its
    # own unit, its own 45 GB pack and its own `*.int` name — was removed on 2026-12-12. Measured on
    # the same card the same day (`./STRATA.md`, "Retired engines"): prefill ~1,900 tok/s against
    # strata's ~640, decode 33.7 tok/s against 41–47, and a served window of 131,072 — under the
    # 136–153 K prompt tokens this box's own agent sessions run at. One card, one engine, and the one
    # that stayed is the one that answers the turns.

    # Every pack the node can load answers the same name on the same port, because pi and the Slack
    # bot dial `strata-services2.int.leighhack.org` directly and have no idea any of this exists.
    # `machines/services2/strata.nix` owns this pack's flags; 55 s is that module's measured time to
    # `ready:` — the quickest of the four, which is why a boot unit that loads it is a cheap fallback
    # if the default pack ever fails to come up.
    "qwen3.8-flash-next-coder-iq1m" = {
      title = "Qwen3.8-Flash-Next Coder (IQ1_M)";
      # The box's boot pack until 2026-12-08; still one `llm-node ensure` away, and still the
      # long-document row.
      default = false;
      loadMs = 55000;
      log = "/var/lib/llm-node/qwen-coder.log";
    };

    # **Qwen4-35B-A3B Balanced — the quality row.** It was the boot pack from 2026-12-08 to
    # 2026-12-12; the Q2_0 pack below carries that flag now, and this row is one `ensure` away.
    #
    # Upstream names this the 24 GB pack, and this is a 12 GB card: it runs anyway, because the
    # engine tiers the experts it cannot hold into *pinned host RAM* instead of refusing. Measured
    # on this box 2026-12-08 (`STRATA.md`), the engine's own load lines:
    #
    #     q4lite tier: 8304 of 18640 MiB of experts on the card (38.5 %), the rest in pinned RAM
    #     experts: 3939 in VRAM (8.11 GiB), 6301 in pinned host memory (10.09 GiB)
    #     PLE table: locked in RAM (10.7 GiB; RAM budget 28.7 GiB, experts pinned 10.3 GiB)
    #
    # so it costs ~21 GiB of this box's 30.7 GiB of RAM (6 GiB left), while VRAM is unchanged at
    # 11.3 of 12.3 GiB. **The price is speed, and it is measured, not estimated**: decode
    # 26.5-28.5 tok/s against Compact's 63-68, prefill 305-310 tok/s against ~1,100, and a
    # 25,012-token prompt read in 82 s against ~23 s.
    #
    # What it buys, from the pack's own published table: next-token agreement **96.788 %** against
    # Compact's 89.288 %, and — the number that predicts an agent re-deriving a wrong belief — it
    # "changes a sure word" in **0.13 %** of cases against Compact's **3.69 %**, a 28x difference.
    # That is the whole reason this row exists, and the operator's stated trade: slow and correct
    # over fast and brain-damaged.
    #
    # The counterpart, from the same day: a 3060 owner on the tracker measured Balanced passing
    # their 13 golden cases and 3/3 needle retrieval at 32.7k, where Compact failed a factual
    # case — and measured its prefill at 255 tok/s, which is this box's 305-310.
    "qwen4-35b-a3b-balanced" = {
      title = "Qwen4-35B-A3B (Balanced) — quality row, experts tiered into RAM";
      # Not the boot pack: see `qwen3.8-flash-next-q2_0` below.
      default = false;
      # Cold start measured 2026-12-08: engine spawn, 18.20 GiB of experts read and tiered
      # (16.8 s of placement), then the 10.7 GiB PLE table locked. `/health` answered at ~2.5
      # min. The bound is a wait, not a promise: it is what `llm-node ensure` allows before it
      # calls the row failed.
      loadMs = 240000;
      log = "/var/lib/llm-node/qwen4-balanced.log";
      packDir = "/home/leigh-admin/Models/Qwen4-35B-A3B-Strata";
      packFile = "Qwen4-35B-A3B-Balanced.strata";
      # The n-gram lookup table is a property of the model, not of the tier. The drafter is pinned because it
      # is part of the published pack on disk; `./llm-node.nix` names it in the run config and leaves
      # `qwen4_mtp_mode = "off"`, because arming it on this card was measured (2026-12-12) and costs a factor
      # of three. The pin is here so the arm can be re-run, not because it runs.
      pleFile = "Qwen4-35B-A3B-PLE-Q4.gguf";
      mtpFile = "Qwen4-35B-A3B-MTP.strata";
      tokenizerDir = "tokenizer";
      # `SHA256SUMS.txt` on the pack's repo, read 2026-12-08; `sha256sum -c` verified the 22.64 GB
      # download before it was ever loaded against this row.
      sha256 = "sha256-jy7lX+eLQmU5CeLSHKqKEg5+nPBVtK8wUGsr7KE0C+c=";
      sha256Ple = "sha256-LZj+HDB/qASX38XhCsR6/d7gFUohD0IEMf5RgxzaLGA=";
      sha256Mtp = "sha256-qIwV0nsnG7N5/wN1XEm+p2HVwX7FXdsLPvNuGj7ry8I=";
    };

    # **Qwen4-35B-A3B (ik_llama.cpp, UD-IQ4_XS) — the 131K row.** The engine is
    # `ik_llama.cpp` at 294604f, built by `./ik-llama-package.nix` for sm_86 / CUDA 13.0,
    # not the Strata engine: it has no `q4-lite` decode fault and its expert cache is a
    # VRAM-resident hot set. The row moved off UD-IQ2_XS on 2026-12-17: the 2-bit pack's
    # agent sessions ran visible thinking loops, and `unsloth/Qwen4-35B-A3B-GGUF`
    # discussion #64 measured the same card and RAM class on UD-IQ4_XS + MTP: 43.2 tok/s
    # at `-ncmoe 40` and 51.4 at `-ncmoe 34`, both at 131,072, with the drafter accepted
    # 57-84 % of the time and 53-55 tok/s held through a ~45k-token agentic session.
    # That arm ships here: `-ncmoe 34`, `--spec-type mtp` on the published `Q8_0` drafter,
    # `-ngld 99`, `--moe-cache-mib 512`, `q8_0` K / `q4_0` V, flash attention on. IQ4_XS
    # thinks longer than a bigger quant: a client that caps `max_tokens` low (the
    # discussion saw 5,000) can cut a thought off and return empty. This stack's rows
    # declare `maxTokens: 32768`, so the cap is not on this path.
    #
    # The n-gram table (shard 2) is a property of the model, not of the quant: the repo
    # publishes the identical 10.73 GiB object (`sha256Shard2` below equals the
    # UD-IQ2_XS pin it replaces), so the swap hard-linked the existing shard 2 to the new
    # filename and downloaded only shard 1 (`./STRATA.md`). `-ctv turbo4` is a mainline
    # cache type and is **invalid** here; `q4_0` is the V-side choice. The `mmproj` is
    # pinned on disk but not on the argv: no vision arm has been loaded on this row, so
    # `--mmproj` is not passed and the row reports text (`./STRATA.md`).
    "qwen4-35b-a3b-ik-iq4_xs" = {
      title = "Qwen4-35B-A3B (ik_llama.cpp, UD-IQ4_XS + MTP) — the 131K row";
      default = false;
      loadMs = 60000;
      log = "/var/lib/llm-node/qwen4-ik.log";
      packDir = "/home/leigh-admin/Models/Qwen4-35B-A3B-ik";
      packFile = "Qwen4-35B-A3B-UD-IQ4_XS-00001-of-00002.gguf";
      mmprojFile = "mmproj-F16.gguf";
      mtpFile = "mtp-Qwen4-35B-A3B-Q8_0.gguf";
      # Published LFS digests from the repo, read 2026-12-17 (`CHECKSUMS-iq4xs.sha256`
      # next to the files). Shard 2's digest is the value the UD-IQ2_XS row already
      # pinned, which is what proves the hard link is the published byte; the drafter is
      # pinned so a silently-replaced 1.9 GB file is a build failure rather than a quiet
      # quality change.
      sha256 = "sha256-msHW0gdlavRXVx96zQaJbwrxpxxAzRTqHJnSwdK9GDI=";
      sha256Shard2 = "sha256-QZuThW55pvIzgWDZjTtrdQQsV3hq+SwwEEBbe4CNxLQ=";
      sha256Mtp = "sha256-Ce57vtjrboEIxNXq2/s08k6JmnTrrmWmZ157DWYNfPY=";
      sha256Mmproj = "sha256-OAXeSRQdJpXX05nsZ3Zrn52bX3sABQwfPnizeTvnesY=";
    };

    # **Muse Glimmer 1.5 30B — the fast agentic row.** Betelgeuse v0.10.1 serves the published
    # FQ4_G256 target with the mixed DFlash draft in `agent` mode at `-c 262144`. The target and
    # draft are outside the store, and both digests are the values in the model repository's
    # `SHA256SUMS`. The boot unit loads this pack; the other packs remain available by id.
    "muse-glimmer-1.5-30b" = {
      title = "Muse Glimmer 1.5 30B (FQ4_G256 + DFlash mix) — agent, 262144";
      default = true;
      loadMs = 300000;
      log = "/var/lib/llm-node/muse-glimmer.log";
      packDir = "/home/leigh-admin/Models/Muse-Glimmer-1.5-30B-Betelgeuse-GGUF";
      packFile = "Muse-Glimmer-1.5-30B-FQ4-G256.gguf";
      draftFile = "drafts/Muse-Glimmer-DFlash-mix.gguf";
      sha256 = "sha256-SRBUIj2t4szVkSBtcYY4Uob9hzZ75OBbYpeUjo0nKsg=";
      sha256Draft = "sha256-pfaZsiXDBQU4YCJ1PlQA/zgGzYWfvLjZT3QrTtZGpmM=";
    };

    # **Qwen3.8-Flash-Next Q2_0 — the full 180B at 2-bit, on the only 30 GiB box that has a
    # fast enough card to make the file tier worth paying.** services3 serves the same pack with
    # every expert in RAM (`machines/services3/strata.nix`); this box cannot, and does not need
    # to. Measured here 2026-12-10 (`STRATA.md`, "Flash-Next Q2_0 on the 3060"), engine 0.1.75.2,
    # the flake's own `strata` pin:
    #
    #     expert cache auto: 5.72 GiB free, 550 MiB reserved -> 3831 slots (4.93 GiB of VRAM)
    #     FileExpertSource: RAM budget 23.49 GiB: 18243 of the 26.71 GiB of experts the GPU
    #                       cache does not hold, by profile rank; the rest are read from the files
    #     prefill plan inputs: 31.6 GiB experts, 4.9 GiB in the GPU caches, 23.5 GiB RAM copy,
    #                       file tier 3.2 GiB; 2.5 GiB available for the page cache
    #     643 MiB of VRAM free with everything loaded
    #
    # so ~12 % of the arena lives on the NVMe and is read through the OS page cache during
    # decode — 81–84 % expert-cache hit, `+1.5–2.3 % of the routed experts over PCIe`, 6,551
    # blob reads (9,982 MB) across one 500-token request — and it still decodes **21.4–30.7
    # tok/s** at **262144** context. That is the trade this row exists to offer: the 180B model,
    # at 2-bit, on a card that cannot hold it, on a box with no RAM to spare.
    #
    # **The RAM budget is `STRATA_RESIDENT_HEADROOM_GIB = "2"`, and it is a refusal, not a
    # default.** The engine's own sizing says the whole resident complement (26.71 GiB) does not
    # fit (`resident complement 26.71 GiB exceeds available RAM (25.74 GiB) minus the 2 GiB
    # safety headroom`), so it keeps the hottest 23.49 GiB page-locked and files the rest.
    # `STRATA_RESIDENT_HEADROOM_GIB=1` was measured the same afternoon on the same arm: 24.14
    # GiB pinned, and 29.3–32.7 tok/s — ~15 % faster than the 2 GiB arm's 21.4–30.7. It is not
    # deployed, because this is the box that also runs the observability stack, and
    # 1 GiB of slack above a 23.5 GiB page-locked arena on 30.7 GiB of RAM is a margin the OOM
    # killer eats first; the `1` arm is one env line to re-measure if that ever stops being true.
    # `4` and `8` were attempted and never loaded (`h4.log`/`h8.log` are a serve-layer usage
    # error, not a measurement), so only `1` and `2` are numbers.
    #
    # `--kv q4_0` at 262144 is the other half of the sizing, and it is **not** the `q4_0` that
    # `./llm-node.nix` forbids on the Qwen4 row: that fault is in the `strata-q4-lite` binary's
    # decode path, and this pack runs the plain CUDA `strata`, the same binary `./strata.nix`
    # deployed `--kv q4_0` at 262144 on this very card for an hour (990/1055, 974 @184K). The
    # streamed alternative measured the same day — `--kv int8 --kv-resident 32768` — won the
    # card (4,754 slots, 6.12 GiB) and lost the arena (20.98 GiB pinned, file tier 4.5 GiB, 0.1
    # GiB of page cache left) and the run (20.2–24.8 tok/s); `q4_0` keeps more experts in RAM
    # and reads fewer blobs off the disk. See `STRATA.md` for both arms' lines.
    # **The box's inference default since 2026-12-12, and the pack `llm-node-warm.service` ensures at
    # every boot.** Exactly one pack may carry `default = true`; the assertion beside the unit in
    # `./llm-node.nix` refuses a box that declares two, because the unit's `ExecStart` names one id.
    "qwen3.8-flash-next-q2_0" = {
      title = "Qwen3.8-Flash-Next (Q2_0, 180B) — the full model at 2-bit, experts on the NVMe";
      default = false;
      # `ready:` **77 s** after the serve layer spawned the engine, measured on this config
      # through the router's own ssh shape (2026-12-10: `ensure` answers `"loaded"` at +6 s,
      # `/health` 200 at +77 s). The bound is not that number: allocating 23.5–24.5 GiB of
      # page-locked complement is what the engine itself bills as "1–3 minutes" on a box this
      # full, and 240000 is what `llm-node ensure` allows before it calls the row failed. A
      # wait, not a promise.
      loadMs = 240000;
      log = "/var/lib/llm-node/flash-next-q2_0.log";
      # The hand-prepared pack, outside the store like every model here (`STRATA.md` owns that
      # argument). `iq_pack.py` wrote it from shard 1 on 2026-12-10; its `index.txt` line is the
      # sizing receipt — "1079 tensors, 303 served natively, 0 in extra.bin" — and
      # `native_experts.txt`'s v3 header marks it a native (IQ) pack, which is what makes
      # `--native SHARD1` and `--spec T (T >= 2)` mandatory in `./llm-node.nix`.
      packDir = "/home/leigh-admin/Strata/pack/q20-full";
      # The two published shards, `sha256sum`-checked against the engine tree's `terminal/setup.py`
      # `ISTA_FILES` pins — the same two digests `machines/services3/strata.nix` cites for the
      # same published set: shard 1 `69820c02ec7d0b45ef2ebb19d6620299db749fe2aded7f39f93c6b88b199b720`
      # (37,623,740,192 B, the weights) and shard 2 `316b46f3a2dbd68c900f43136ab9449f9dcc3725dfd8c794847c204bc161e113`
      # (28,800,138,432 B, the PLE n-gram table, byte-identical across every size in that repo).
      nativeGguf = "/home/leigh-admin/Models/Qwen3.8-Flash-Next-GSQ-RCO-Q2_0/Qwen3.8-Flash-Next-GSQ-RCO-Q2_0-00001-of-00002.gguf";
      pleGguf = "/home/leigh-admin/Models/Qwen3.8-Flash-Next-GSQ-RCO-Q2_0/Qwen3.8-Flash-Next-GSQ-RCO-Q2_0-00002-of-00002.gguf";
    };

    # Strata's Qwen4-35B-A3B **Compact** tier on the standalone `strata-q4-lite` CUDA engine —
    # the pack upstream names for a 12 GB card (`strata-engine/Qwen4-35B-A3B-Strata`: Compact
    # 12 GB / Balanced 24 GB / Ultra 32 GB), and the only Qwen4 this card can hold.
    #
    # **Its context ceiling is 262144, and the 65536 this row first shipped with was the MTP
    # drafter's wall, not the card's.** Measured 2026-12-06 (`machines/services2/STRATA.md`,
    # "Qwen4-35B-A3B on the CUDA `strata-q4-lite`"): with the drafter on, `--max-ctx 131072` died
    # at `MTP init: cudaMalloc (MTP scratch + KV): out of memory` and a 28k prompt at
    # `gdn_run(conv): out of memory` — the drafter claims ~0.75 GiB and the reserve floor is 1000
    # MiB with it, so `trunk 2.11 + experts 8.00 + 1.00 = 11.11` of ~11.7 GiB left no room. With
    # it off the floor drops to **640 MiB**, which is alone enough: at `--max-ctx 262144 --kv
    # int8` the engine takes **216,826 prompt tokens with a 4,000-token completion (289 s) at
    # 100.0 % of the experts on the card**, zero faults, zero OOM.
    #
    # **Do not put `--kv q4_0` back on this argv.** It was added on the theory that halving the
    # KV mapping (1.29 -> 0.70 GiB) was the second half of what bought 262144; it was not, and it
    # is broken. With `q4_0` at 131072 or 262144, a ~108k-token prompt *prefills* and then dies
    # mid-generation at `forward: logits D2H: an illegal memory access was encountered` -> HTTP
    # 400 (reproduced 3/3, 123 s in both arms), while `int8` at the same `--max-ctx` answers the
    # same request. `q4_0` clears the engine's admission check for 235,748 tokens because that
    # probe asked for 48-token answers — the bug is in the *decode* path, so a prefill-only test
    # cannot see it. That is also why this row's earlier `235,748` figure is withdrawn: it was
    # real about prefill and untested about generation.
    #
    # What it buys, measured the same day on this card: **99.3-100 % of experts in VRAM (8.00 GiB)
    # with `drive reads of experts: 0`** — against the Coder pack's 16.26 GiB pinned-RAM tier,
    # 54-75 % hit and thousands of file blob reads — **decode ~63-68 tok/s** against
    # 28.1-33.9, and **load 1.1-2.3 s** against ~55 s. Prefill is a wash (~990-1120 against
    # ~1150): GPU-resident experts do not move the dense S_K GEMV. The drafter earned none of the
    # memory it was taking: its own `timings` report `draft_n 0, draft_n_accepted 0`.
    #
    # `sha256` values are the published `SHA256SUMS.txt` digests of the files as downloaded
    # 2026-12-06, so a silently-replaced 11 GB pack is a build failure, not a quiet quality
    # change — the same rule `inkling-2-mini` above applies to its own file.

    # Thinking Machines' Inkling 2 Mini, Strata's own SQ-10 pack: 26.4B looped MoE, all
    # 3,072 experts in VRAM, 1.87 GB of trunk, ~1.8 s to load, 56–79 tok/s decode with the
    # built-in DSpark drafter (measured 2026-11-30 on this card, `docs/llm-hub.md`).
    #
    # The pack file and its tokenizer live outside the store, like every other model here
    # (`machines/services2/STRATA.md` is the argument: model data survives parking, GC and
    # bumps because it was never in the path anything hashes). Its digest is pinned below so
    # a silently-replaced 10 GB file is a build failure rather than a quiet quality change.
    "inkling-2-mini" = {
      title = "Inkling 2 Mini (SQ-10)";
      default = false;
      loadMs = 2000;
      log = "/var/lib/llm-node/inkling.log";
      packDir = "/home/leigh-admin/Models/Inkling-2-Mini-Strata";
      packFile = "Inkling-2-Mini-SQ-10.strata";
      # `sha256sum` of the file as downloaded from `strata-engine/Inkling-2-Mini-Strata`
      # on 2026-11-30, which matches the repo's own SHA256SUMS.txt.
      sha256 = "sha256-rJ1FqtA+STDb2dRvnF7OIrL3Wh2kWh5JvSTNVYsGWTQ=";
      # The picture shard is optional: without it the same pack answers text, and the engine
      # says so at start rather than failing.
      visionFile = "Inkling-2-Mini-Vision.strata";
      sha256Vision = "sha256-ZYnv9H+cILw6A9+pPUTfEL9PBKjMYu6KSk3VHSNvxnc=";
    };
  };
}
