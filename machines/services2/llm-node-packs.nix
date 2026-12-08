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
  # `qwen4-35b-a3b-balanced` leads because it is the boot pack since 2026-12-08: the quality
  # row, taken after Compact's 3.69 % "changes a sure word" produced agent turns that thought
  # for 377 s and looped. It decodes 2.4x slower (measured below), and that is the trade that
  # was asked for: slow and correct over fast and brain-damaged.
  order = [
    # The box's inference default since 2026-12-08: a different engine (Magnitude) with its
    # own unit, not one of the three packs the node runs itself. It leads because it is what
    # boot starts and what pi is on.
    "qwen4-35b-a3b-nvfp4"
    "qwen4-35b-a3b-balanced"
    "qwen3.8-flash-next-coder-iq1m"
    "qwen4-35b-a3b-compact"
    "inkling-2-mini"
  ];

  packs = {
    # **Magnitude, and the only pack here that is a unit.** `./llm-node.nix` renders it with
    # `unit = "magnitude.service"` and no argv (the controller's own words for that field: "a
    # pack provided by a unit is handed back, not started — the unit keeps its own user, state
    # dir, restart policy and conditions"). `./magnitude.nix` owns the unit; this file owns
    # what the menu says about it.
    #
    # The id is the box's name for the row — it is what `llm-node ensure` takes, what the
    # router's qualified id carries, and what `llm-node packs` prints. **It is not the
    # engine's model id**: Magnitude names the model after the GGUF it read
    # (`hf:magnitudedev/…-00001-of-00002.gguf`), and that string is `common/llm-plans.nix`'s
    # `modelId` for this row — the join key, kept beside the pack id for the reason
    # `plan.rs::Combo::model_id` states.
    "qwen4-35b-a3b-nvfp4" = {
      title = "Qwen4-35B-A3B (NVFP4) — Magnitude, tiers across VRAM, RAM and SSD";
      default = true;
      # The unit's start, measured 2026-12-08 (`STRATA.md`): the engine reads ~45 GB from SSD,
      # compiles/tunes its kernels on the first start after an update, then pins the model —
      # ~2 min warm, ~4 min after `magnitude update`. A wait, not a promise.
      loadMs = 180000;
      log = "/home/leigh-admin/.magnitude/logs/inference.log";
    };

    # The engine the box boots with, so that pi and the Slack bot — which dial
    # `strata.int.leighhack.org` directly and have no idea any of this exists — find a model
    # loaded. `machines/services2/strata.nix` owns its flags; 55 s is that module's measured
    # time to `ready:`.
    "qwen3.8-flash-next-coder-iq1m" = {
      title = "Qwen3.8-Flash-Next Coder (IQ1_M)";
      # No longer the boot pack as of 2026-12-08 (see `qwen4-35b-a3b-balanced` below); still one
      # `llm-node ensure` away, and still the long-document row.
      default = false;
      loadMs = 55000;
      log = "/var/lib/llm-node/qwen-coder.log";
    };

    # **Qwen4-35B-A3B Balanced — the quality row, and the boot pack since 2026-12-08.**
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
      default = true;
      # Cold start measured 2026-12-08: engine spawn, 18.20 GiB of experts read and tiered
      # (16.8 s of placement), then the 10.7 GiB PLE table locked. `/health` answered at ~2.5
      # min. The bound is a wait, not a promise: it is what `llm-node ensure` allows before it
      # calls the row failed.
      loadMs = 240000;
      log = "/var/lib/llm-node/qwen4-balanced.log";
      packDir = "/home/leigh-admin/Models/Qwen4-35B-A3B-Strata";
      packFile = "Qwen4-35B-A3B-Balanced.strata";
      # The same two files Compact uses: the n-gram lookup table is a property of the model, not
      # of the tier, and the drafter is pinned because it is part of the published pack on disk.
      pleFile = "Qwen4-35B-A3B-PLE-Q4.gguf";
      mtpFile = "Qwen4-35B-A3B-MTP.strata";
      tokenizerDir = "tokenizer";
      # `SHA256SUMS.txt` on the pack's repo, read 2026-12-08; `sha256sum -c` verified the 22.64 GB
      # download before it was ever loaded against this row.
      sha256 = "sha256-jy7lX+eLQmU5CeLSHKqKEg5+nPBVtK8wUGsr7KE0C+c=";
      sha256Ple = "sha256-LZj+HDB/qASX38XhCsR6/d7gFUohD0IEMf5RgxzaLGA=";
      sha256Mtp = "sha256-qIwV0nsnG7N5/wN1XEm+p2HVwX7FXdsLPvNuGj7ry8I=";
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
    "qwen4-35b-a3b-compact" = {
      title = "Qwen4-35B-A3B (Compact) — 35B MoE, ~3.8B active";
      default = false;
      # 1.1 s measured for `trunk 2.11 GiB, experts 8.00 GiB ... load 1.1 s`; the bound carries
      # the first start after a bump (the usage profile is re-read) on top.
      loadMs = 8000;
      log = "/var/lib/llm-node/qwen4.log";
      # Outside the store like every model here (`STRATA.md` owns that argument), so the
      # module cannot prove it is there — see ./llm-node.nix's "two things to re-verify".
      packDir = "/home/leigh-admin/Models/Qwen4-35B-A3B-Strata";
      packFile = "Qwen4-35B-A3B-Compact.strata";
      # The n-gram lookup table every pack needs. Q4, not aibox's Q8_0 (21.76 GB): this box's
      # 30 GiB of RAM is the Coder engine's, and Q4 is the 11.52 GB trade upstream documents.
      # `mtpFile` stays pinned and sha256-verified because it is part of the published pack on
      # disk, even though ./llm-node.nix now starts the row with `qwen4_mtp_mode = "off"`.
      pleFile = "Qwen4-35B-A3B-PLE-Q4.gguf";
      mtpFile = "Qwen4-35B-A3B-MTP.strata";
      # The CONVERTED directory (vocab.json, merges.txt, token_type.json), not the raw
      # `tokenizer-hf/`: serve regenerates into it, so it must stay writable, which is why it
      # is not a store path (machines/aibox/STRATA.md's "tokenizer trap").
      tokenizerDir = "tokenizer";
      sha256 = "sha256-V70Ou6GBPLvAZ3gD/mPqNaCbthMSc9p2Woot3peaSCk=";
      sha256Ple = "sha256-LZj+HDB/qASX38XhCsR6/d7gFUohD0IEMf5RgxzaLGA=";
      sha256Mtp = "sha256-qIwV0nsnG7N5/wN1XEm+p2HVwX7FXdsLPvNuGj7ry8I=";
    };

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
