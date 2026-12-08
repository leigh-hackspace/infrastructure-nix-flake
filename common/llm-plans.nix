# DATA — plain attrset read by `import` from anywhere in the tree; it is not a module and
# defines no options.
#
# The router's menu: which *(box, pack)* combinations `llm.int.leighhack.org` offers, and
# what each one costs. `crates/llm-hub/src/plan.rs` reads the rendered form of this file and
# joins it to what the engines reported, and `common/check-llm-plans.nix` refuses a row the
# fleet cannot honour.
#
# ## The join, and why the row is keyed by box
#
# `qwen3.8-flash-next-coder-iq1m` is not a name with one answer: it answers on services2 at
# 262144 tokens and on services3 at 131072 (measured 2026-11-28, `docs/llm-hub.md` §1). So a
# menu keyed by model cannot state which window you get, and a client cannot ask. Keying by
# box and rendering `services2/qwen3.8-flash-next-coder-iq1m` makes every row unambiguous by
# construction, and it is the same key the state file already uses for the same reason.
#
# ## The router makes no decisions, so this file holds none
#
# There is no order here, no preference, no failover tier, no "quality" rank. **Do not add
# one.** `common/llm-endpoints.nix` is the other product — chat failover, first answer wins,
# deliberately ordered — and its header owns that argument. This table answers one question
# per row: *can a human ask for this box running this pack, and what happens when they do.*
# A row that ranked boxes would be a router that quietly serves a different machine from the
# one that was named, which is worse than an error: the person believes they are on the fast
# card.
#
# ## What may be declared here, and what may never appear
#
# **Declared, because no running process can answer it:** which packs a box *can* load (the
# box's own `/etc/llm-node/packs.json` is checked to agree — the guard, not hope), which
# engine runs each, where to dial the box, and the cold-load cost. The cost is **advisory
# display**: the number a human needs in order to choose a row ("this one costs 55 s to
# switch to"), and the router never routes on it.
#
# **Never a model id, a context window or a modality.** Those are what the engine says at
# run time, through the reader in `crates/common-rs/llm`, on a timer, with the instant
# stamped (`crates/llm-hub/src/snapshot.rs`). `docs/pi-agent-models.md` is the history of a
# hand-copied copy of exactly these three facts, and `docs/llm-hub.md` is the receipt that
# asking is cheaper than remembering. The one exception is `pack` below, and it is not a
# claim about what is loaded: it is the *join key* the box's own pack file uses, so that the
# row and the box can be checked against each other.
#
# **Never a credential.** `via` is the front-door name to dial, and the door's row for that
# name injects the engine key (`common/front-door.nix`'s `strataBearer`) — so no key appears
# in this file, in the router's process, or in any store path it reads. The guard asserts
# that instead of trusting it, because the failure it prevents is quiet: a `via` row without
# the injected header 401s, which reads as a dead engine.
let
  # The address each box is dialled at. Computed here, into the rendered file, rather than
  # written per row: `common/hosts.nix` is the one address table, and a router that resolved
  # box *labels* itself is one DNS edit away from telling the wrong machine to move its GPU.
  HOSTS = import ./hosts.nix;

  # Menu order, left to right. A scan order for a person, not a preference — nothing reads
  # this list to choose.
  order = [
    # The default first: it is what boot starts (`machines/services2/magnitude.nix`), and a
    # person scanning the menu should meet the row their agent is already on.
    "services2/qwen4-35b-a3b-nvfp4"
    "services2/inkling-2-mini"
    "services2/qwen3.8-flash-next-coder-iq1m"
    "services2/qwen4-35b-a3b-balanced"
    "services2/qwen4-35b-a3b-compact"
    "services3/qwen3.8-flash-next-coder-iq1m"
    "aibox/qwen4-35b-a3b-ultra"
    "aibox/qwen3.8-flash-next-iq2xs"
    "services4/qwen4-35b-a3b-iq1s"
  ];

  combos = {
    # ── services2, the RTX 3060: one card, three packs, switched on request ─────────────
    #
    # Two of the fleet's boxes are switchable now, and for the same reason: one card, two
    # packs that each want all of it. services2's Coder pack and Inkling's SQ-10 pack each
    # want the whole 12 GiB (measured 2026-11-30 with an ad-hoc CUDA build of
    # `strata-inkling` at the `strata-inkling` input: SQ-10 loads all 3,072 experts into
    # VRAM in ~1.8 s, trunk 1.87 GB, 1,814 MiB free afterwards, and decodes 56–79 tok/s
    # against the Coder pack's 31–32); aibox's Qwen4 Ultra and 125B flash-next packs each
    # want the whole iGPU and most of its 59 GiB of RAM (2026-12-05, `machines/aibox/STRATA.md`).

    # **The box's inference default since 2026-12-08: Magnitude, not the strata engines.**
    # A second engine that spreads the model across VRAM, RAM and SSD and predicts the experts
    # it will need next; measured on this card (`machines/services2/STRATA.md`): prefill ~1,340
    # at a 4.5K prompt and ~1,370 at 25K (against 305), decode 23-43 (a wash), a 150K prompt
    # read in 216 s, and a growing conversation re-read in 0.8 s. The pack is the vendor's own
    # NVFP4 build, so its quality table is not Balanced's — that comparison is the argument
    # `STRATA.md` still owes, not something this table may claim.
    #
    # Switchable, and by the box's own controller: this is a pack *provided by* a unit
    # (`machines/services2/llm-node.nix`), so `llm-node ensure qwen4-35b-a3b-nvfp4` starts
    # `magnitude.service`, and the other three packs on this card each stop it before they
    # take the GPU — one owner at a time, from either direction.
    "services2/qwen4-35b-a3b-nvfp4" = {
      box = "services2";
      # The box's own name for the row, and the authority is its pack file
      # (`machines/services2/llm-node-packs.nix`) — a pack id must not contain `/`, because
      # the qualified menu id is `<box>/<pack>` and the router splits it once.
      pack = "qwen4-35b-a3b-nvfp4";
      # The card this row's facts come from (`common/llm-hub-endpoints.nix`): the box now
      # answers twice, and this row's engine is not the strata controller's menu.
      card = "services2-magnitude";
      # …and the engine's own name for the same model, because Magnitude calls it after the
      # GGUF it read: `hf:<owner>/<repo>/<path>.gguf`. This is the second join key
      # (`plan.rs::Combo::model_id`) and never a claim about what is loaded — a value that
      # does not match shows as `absent` on the next pass.
      modelId = "hf:magnitudedev/Qwen4-35B-A3B-GGUF/NVFP4/Qwen4-35B-A3B-NVFP4-00001-of-00002.gguf";
      title = "Qwen4-35B-A3B (NVFP4) on the RTX 3060 — Magnitude, tiers across VRAM, RAM and SSD";
      note = "Magnitude 0.3.20; ~10 GiB VRAM and ~22 GiB RAM at 150K; prefill ~1,370, decode 23-43; `/props` is 403, so the window is read from `context_length` and thinking from `reasoning.default_enabled` (`crates/common-rs/llm`)";
      switchable = true;
      via = "magnitude.int.leighhack.org";
      # The unit's own start: ~45 GB read from SSD, kernels compiled and tuned on the first
      # start after an update, then the model pinned. Measured 2026-12-08: ~2 min warm.
      loadMs = 180000;
    };

    "services2/inkling-2-mini" = {
      box = "services2";
      pack = "inkling-2-mini";
      # The name a human reads; the qualified id above is the machine's name for it.
      title = "Inkling 2 Mini (SQ-10) — Thinking Machines 26.4B looped MoE";
      note = "Inkling on the RTX 3060; `machines/services2/llm-node.nix`";
      switchable = true;
      via = "strata.int.leighhack.org";
      # Measured 2026-11-30: experts 1.46 s + trunk 0.33 s to a loaded engine.
      loadMs = 2000;
    };

    "services2/qwen3.8-flash-next-coder-iq1m" = {
      box = "services2";
      pack = "qwen3.8-flash-next-coder-iq1m";
      title = "Qwen3.8-Flash-Next Coder (IQ1_M) — the coding engine";
      # The row pi and the Slack bot dial today (`common/llm-endpoints.nix`, first in
      # `agentOrder`), now also reachable by name through the router.
      note = "CUDA 13 / sm_86, the tuned engine; `machines/services2/strata.nix`";
      switchable = true;
      via = "strata.int.leighhack.org";
      # `machines/services2/strata.nix`: 55 s to `ready:` after a unit start on this box.
      # Not the "~3 minutes" in `strata-package.nix`'s prose, which is the full pack
      # preparation path rather than a service start.
      loadMs = 55000;
    };

    # The quality row on the same card, and the box's boot pack since 2026-12-08. Upstream names
    # Balanced the 24 GB pack and this is a 12 GB card: the engine pins 10.09 GiB of the experts
    # in RAM and keeps 8.11 GiB in VRAM, so it runs, at a measured cost — decode 26.5-28.5 tok/s
    # against Compact's 63-68, prefill 305-310 against ~1,100 (`machines/services2/STRATA.md`).
    # What it buys is the number that predicts a re-derived belief: it "changes a sure word" in
    # 0.13 % of cases against Compact's 3.69 %.
    "services2/qwen4-35b-a3b-balanced" = {
      box = "services2";
      pack = "qwen4-35b-a3b-balanced";
      title = "Qwen4-35B-A3B (Balanced) on the RTX 3060 — quality row, experts tiered into RAM";
      note = "CUDA 13 / sm_86, strata-q4-lite; 18.20 GiB of experts, 8.11 GiB on the card and 10.09 GiB pinned in RAM, PLE 10.7 GiB locked — ~21 GiB of this box's 30.7 GiB. Decode 26.5-28.5 tok/s, prefill 305-310 tok/s, **65536** context (Compact reaches 262144 by keeping its experts on the card; this row cannot). 96.788 % next-token agreement, 0.13 % sure-word changes.";
      switchable = true;
      via = "strata.int.leighhack.org";
      # Cold start measured 2026-12-08: 18.20 GiB of experts read and tiered, then the 10.7 GiB
      # PLE table locked; `/health` answered at ~2.5 min. A wait, not a promise.
      loadMs = 240000;
    };

    "services2/qwen4-35b-a3b-compact" = {
      box = "services2";
      pack = "qwen4-35b-a3b-compact";
      title = "Qwen4-35B-A3B (Compact) on the RTX 3060 — 35B MoE, ~3.8B active";
      # The honest trade, measured 2026-12-06 on this card (`machines/services2/STRATA.md`,
      # "Qwen4-35B-A3B on the CUDA `strata-q4-lite`"): 99.3-100 % of the experts sit in VRAM with
      # `drive reads of experts: 0`, decode ~63-68 tok/s against the Coder pack's 28.1-33.9,
      # and the pack loads in ~1-2 s against ~55 s — because this is the CUDA build, the only one
      # that compiles `STRATA_Q4_OPT`. **Its ceiling is 262144, and the 65536 it first shipped
      # with was the MTP drafter's wall, not the card's**: the drafter claims ~0.75 GiB and holds
      # the reserve floor at 1000 MiB (11.11 of ~11.7 GiB, so 131072 died at `MTP init: cudaMalloc
      # (MTP scratch + KV)`), while with it off the floor is 640 MiB and `int8` serves **216,826
      # prompt tokens with a 4,000-token completion** at 100.0 % residency, zero faults.
      #
      # **Do not blame or restore `--kv q4_0`.** It was added thinking a halved KV mapping (1.29 ->
      # 0.70 GiB) was needed to reach 262144; it was not, and it is broken — at 131072 or 262144 a
      # ~108k-token prompt prefills and then dies mid-generation at `forward: logits D2H: an
      # illegal memory access was encountered` (HTTP 400, 3/3), which a prefill-only probe cannot
      # see because `q4_0` passes admission for 235,748 tokens when the answer asked for is 48
      # long. That withdrawn `235,748` is the reason this row's verification must generate, not
      # just read — and the Coder row stays the long-document-accuracy answer at 183,987 tokens.
      note = "CUDA 13 / sm_86, Strata's strata-q4-lite (the only CUDA build with STRATA_Q4_OPT); 2.1x decode and ~50x faster load than the Coder row, **262144 max context** with `--kv int8` and the MTP drafter off (`q4_0` faults mid-generation — see the row's comment); `machines/services2/llm-node.nix`";
      switchable = true;
      via = "strata.int.leighhack.org";
      # 1.1 s measured (`trunk 2.11 GiB, experts 8.00 GiB, 40 layers, load 1.1 s`); the bound
      # carries the first start after a bump on top.
      loadMs = 8000;
    };

    # ── the boxes that hold one pack: nothing to switch, so nothing to wait for ────────

    "services3/qwen3.8-flash-next-coder-iq1m" = {
      box = "services3";
      pack = "qwen3.8-flash-next-coder-iq1m";
      title = "Qwen3.8-Flash-Next Coder (IQ1_M) on the GTX 1080 Ti";
      note = "CUDA 12.8 / sm_61 (Pascal), the same pack as services2, slower; `machines/services3/strata.nix`";
      switchable = false;
      via = "strata3.int.leighhack.org";
      loadMs = 0;
    };

    "aibox/qwen4-35b-a3b-ultra" = {
      box = "aibox";
      pack = "qwen4-35b-a3b-ultra";
      title = "Qwen4-35B-A3B (Ultra) on the Radeon iGPU";
      # The pack id is the menu's join key, not a claim about the model: since 2026-12-05
      # the box serves Strata's Qwen4 engine (strata-q4-lite, the `.strata` Ultra pack +
      # PLE Q8_0 + MTP) as its boot pack, beside the 125B flash-next pack it served until
      # then — one card, two packs, moved on request (`machines/aibox/llm-node.nix`).
      note = "Qwen4 via Strata's strata-q4-lite, HIP / gfx1030; the box's boot pack; `machines/aibox/strata.nix`";
      switchable = true;
      via = "strata2.int.leighhack.org";
      loadMs = 15000;
    };

    "aibox/qwen3.8-flash-next-iq2xs" = {
      box = "aibox";
      pack = "qwen3.8-flash-next-iq2xs";
      title = "Qwen3.8-Flash-Next (IQ2_XS, 125B) on the Radeon iGPU";
      note = "HIP / gfx1030, the biggest model on the network and the only row with FP16 rocBLAS prompt GEMMs (~2.2x prefill of anything q4lite does on this card); the controller-owned pack, ~50 GiB of RAM; `machines/aibox/llm-node.nix`";
      switchable = true;
      via = "strata2.int.leighhack.org";
      # 23 s measured to a healthy endpoint on 2026-12-05 (the compat receipt, STRATA.md);
      # the bound carries the first-start-after-a-bump GEMM warm on top.
      loadMs = 45000;
    };

    # The CPU-only card, listed so its measured window reaches a client instead of being
    # reported as `unplanned — not routable` with no `meta` at all (which is what left
    # `services4/qwen4-35b-a3b-iq1s` reading as `contextWindow: null` in pi's file).
    #
    # `switchable = false` is the guard's rule, not a preference: services4 has no
    # `./llm-node-packs.nix`, so it has no controller and nothing to switch. Its engine is
    # a unit, its `--ctx-size 8192` is the only context it ever sets, and `docs/llm-hub.md`
    # §1 measured both of its sources agreeing — so the row's window is the engine's own,
    # reported live on every pass, with no memory and no declaration involved.
    #
    # Being on the menu is not being chosen. `common/llm-endpoints.nix` keeps this box out
    # of `agentOrder` because ~3.8 tok/s on 12 AVX2 threads is not what a bot should land
    # on while a 3060 and a 1080 Ti answer; a person who types `services4/…` has made the
    # choice the router's whole no-decisions rule defers to.
    "services4/qwen4-35b-a3b-iq1s" = {
      box = "services4";
      pack = "qwen4-35b-a3b-iq1s";
      title = "Qwen4-35B-A3B (IQ1_S) on services4 — CPU only";
      note = "No GPU (`--n-gpu-layers 0`): ~56B total params, ~3.8B active, decoding on AVX2-only Haswell-E at ~3.8 tok/s; `machines/services4/llm-qwen4.nix`";
      switchable = false;
      via = "qwen4.int.leighhack.org";
      loadMs = 0;
    };
  };
in {
  inherit order combos;

  # The file `llm-hub` reads, as JSON: the keys `crates/llm-hub/src/plan.rs` reads, and
  # nothing else. A model id is absent because the menu is not a claim about what any
  # engine is running.
  toJSON = builtins.toJSON {
    combos =
      map (key: {
        inherit key;
        box = combos.${key}.box;
        # Empty for every row whose box answers on one endpoint; services2's Magnitude row
        # names its own card because that box now has two engines.
        card = combos.${key}.card or "";
        addr = HOSTS.${combos.${key}.box} or combos.${key}.box;
        pack = combos.${key}.pack;
        # The engine's own name for the same model, when it is not the pack id (Magnitude
        # names a model after the GGUF it read). Empty for every row that does not need it,
        # and `plan.rs` reads empty as "the pack id is the name".
        modelId = combos.${key}.modelId or "";
        title = combos.${key}.title;
        note = combos.${key}.note;
        via = combos.${key}.via;
        switchable = combos.${key}.switchable;
        loadMs = combos.${key}.loadMs;
      })
      order;
  };

  # The boxes named here, de-duplicated and sorted. The guard reads this rather than
  # recomputing it, so a box spelled two ways is one error and not two. Sorted because it
  # comes out of an attrset; the *menu* order is `order` above, and nothing reads this for
  # order.
  boxes = builtins.attrNames (builtins.listToAttrs (map (k: {
      name = combos.${k}.box;
      value = null;
    })
    order));
}
