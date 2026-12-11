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
# A pack name is not a name with one answer: `qwen3.8-flash-next-coder-iq1m` answered on
# services2 at 262144 tokens and on services3 at 131072 (measured 2026-11-28,
# `docs/llm-hub.md` §1), `qwen4-35b-a3b-iq1s` answers 8192 on services4, and services3's
# Q2_0 row was raised from 131072 to 262144 on 2026-12-10 (`machines/services3/README.md`). So a menu keyed by model cannot state which window you get, and a client
# cannot ask. Keying by box and rendering `services2/qwen3.8-flash-next-q2_0` makes every row
# unambiguous by construction — and the two live `q2_0` rows are the proof: one pack id, one
# engine, one model, two boxes, and a bare name is a 404 naming both. It is the same key the
# state file already uses for the same reason.
#
# ## What the menu carries today (2026-12-10), and where the rest is
#
# Three rows: `services2/qwen3.8-flash-next-q2_0`, `services3/qwen3.8-flash-next-q2_0` and
# `aibox/qwen3.8-flash-next-iq2xs`. The other six (`services2/qwen4-35b-a3b-nvfp4`,
# `services2/inkling-2-mini`, `services2/qwen3.8-flash-next-coder-iq1m`,
# `services2/qwen4-35b-a3b-balanced`, `aibox/qwen4-35b-a3b-ultra`,
# `services4/qwen4-35b-a3b-iq1s`) were taken off on 2026-12-10 at the operator's request —
# **not** because a measurement invalidated them, so nothing here says they are bad. The rows
# are deleted, not parked as a `parked = true` half-row, because
# `common/check-llm-plans.nix` refuses an `order` that omits a `combos` key (two rows with one
# qualified id, or a row no scan order reaches, are the same bug) and the alternative was a new
# flag in the guard for a state nobody had to invent. The full text of every parked row — its
# `note`, its measured `loadMs`, the comments that say which module owns the sizing — is in
# `git show d2fcb03 -- common/llm-plans.nix`, and re-enabling one is that row pasted back into
# both `order` and `combos`.
#
# Parking a row does **not** stop the box serving its pack. Each box's engine still answers
# `/v1/models` for whatever it is resident on, so a displaced pack lands on the menu's *unplanned*
# half as `state: "unplanned — offered by no row, not routable"` — §8's outer join refusing to
# under-report. Measured on the live router after this deploy: `services2-magnitude/hf:…` and
# `services4/qwen4-35b-a3b-iq1s` are listed that way today, and `aibox/qwen4-35b-a3b-ultra` joins
# them the day aibox's card is on its boot pack (it was on the 125B when asked, so it was not
# reported). `docs/llm-hub.md` §8 carries the client-visible consequence. Two guards moved with the
# rows, because both read this table rather than a copy: `common/night-audit-questions.nix`'s
# `modelKey` had to name a surviving row (its own check refuses a key `order` does not carry), and
# `common/night-warden-rules.nix`'s `llm/undeclared` rule is now emitted only for a box with a row,
# which is what its `note` always claimed.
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
    # The same pack id as the row below it, on a different card — the collision §8 of
    # `docs/llm-hub.md` is built on, in its newest pair: asking the router for a bare
    # `qwen3.8-flash-next-q2_0` is a 404 naming both boxes, and `<box>/<pack>` is the only
    # way to name one. Listed next to its twin so the pair is visible on the page.
    "services2/qwen3.8-flash-next-q2_0"
    "services3/qwen3.8-flash-next-q2_0"
    "aibox/qwen3.8-flash-next-iq2xs"
  ];

  combos = {
    # ── services2, the RTX 3060 ─────────────────────────────────────────────────────────
    #
    # The box's controller still declares five packs (`machines/services2/llm-node-packs.nix`:
    # the NVFP4 Magnitude row, Inkling's SQ-10, the 1-bit Coder pack, Balanced and this one),
    # and `llm-node ensure` can still move the card to any of them — only one of them is on the
    # menu as of 2026-12-10. That is not the box's shape changing: two of the fleet's boxes are
    # switchable, and for the same reason — one card, packs that each want all of it. services2's
    # Coder pack and Inkling's SQ-10 pack each want the whole 12 GiB (measured 2026-11-30 with an
    # ad-hoc CUDA build of `strata-inkling` at the `strata-inkling` input: SQ-10 loads all 3,072
    # experts into VRAM in ~1.8 s, trunk 1.87 GB, 1,814 MiB free afterwards, and decodes 56–79
    # tok/s against the Coder pack's 31–32); aibox's Qwen4 Ultra and 125B flash-next packs each
    # want the whole iGPU and most of its 59 GiB of RAM (2026-12-05, `machines/aibox/STRATA.md`).

    # **The same pack on the small-RAM box, and the row that proves the file tier is a real
    # option.** services3 (below) holds this model's whole 31.6 GiB arena in RAM because it has
    # 39 GiB live; services2 has 30.7 GiB and a far faster card, so it pins 23.5–24.5 GiB of the
    # hottest experts page-locked (the complement is sized from `MemAvailable` at start, so it
    # is a range, not a constant), lets 4.93 GiB live in VRAM (3,831 slots), and reads the
    # remaining 2.3–3.2 GiB of the arena through the OS file cache during decode — a warmed run
    # measures 81–84 % expert cache hit, `+1.5–2.3 % of the routed experts over PCIe`, 6,551 blob
    # reads (9,982 MB) on one 500-token request. What that costs, measured on this card
    # 2026-12-10 (engine 0.1.75.2, the flake's own pin): **21.4–30.7 tok/s at 262144** (22.5 on
    # the first cold request off a `ready:` at 77 s), against the same pack's 27.1 tok/s at
    # 131072 on the 1080 Ti. The RAM margin is `STRATA_RESIDENT_HEADROOM_GIB=2`; the `=1` arm
    # measured 29.3–32.7 and is refused here for the reason `./llm-node-packs.nix` states, and
    # `--kv int8 --kv-resident 32768` measured 20.2–24.8. `machines/services2/llm-node.nix` owns
    # the sizing; `machines/services2/STRATA.md` owns the receipts.
    "services2/qwen3.8-flash-next-q2_0" = {
      box = "services2";
      # Must equal the engine's `model_name` in `machines/services2/llm-node.nix`, because that
      # is what the engine lists in `/v1/models` and `plan.rs` joins on it.
      pack = "qwen3.8-flash-next-q2_0";
      title = "Qwen3.8-Flash-Next (Q2_0, 180B) on the RTX 3060 — 24 GiB in RAM, the rest on the NVMe";
      note = "CUDA 13 / sm_86, the full model at 2-bit with **262144** context on a 30 GiB box: 31.6 GiB of experts, 4.93 GiB in 3,831 VRAM slots, 23.5–24.5 GiB page-locked in RAM (`STRATA_RESIDENT_HEADROOM_GIB=2`), 2.3–3.2 GiB read off the NVMe through the page cache — decode **21.4–30.7 tok/s** once warm (22.5 on the first request), ~640 MiB of VRAM free, `ready:` 77 s, `machines/services2/llm-node.nix`. services3 holds the same arena entirely in RAM at 131072; this row is the 3060's answer for a box without the DIMMs. The `--kv q4_0` here is not the `q4_0` the Qwen4 row forbids: that fault is in the `strata-q4-lite` binary, and this pack starts the plain CUDA engine `./strata.nix` already ran at `q4_0`/262144 on this card.";
      switchable = true;
      via = "strata-services2.int.leighhack.org";
      # `ready:` measured **77 s** after `ensure` returned, on this row's own config through the
      # router's ssh shape (2026-12-10). The bound is not that number: allocating 23.5–24.5 GiB
      # of page-locked complement is what the engine itself bills as "1–3 minutes" on a box this
      # full, and the bound is the wait `llm-node ensure` allows before calling the row failed.
      loadMs = 240000;
    };

    # ── the boxes that hold one pack: nothing to switch, so nothing to wait for ────────

    # The network's big-model row on an NVIDIA card. services3 took it from Coder IQ1_M on
    # 2026-12-10:
    # the 1-bit pack's 23.4 GiB arena was sized for this box's old `mem=30G` cap, and with the
    # cap off (`machines/services3/bad-ram.nix`'s `cap = null`, 39 GiB live) the 2-bit pack both
    # fits and wins — measured on this card, same engine derivation: decode 27.1 tok/s against
    # 17.6-21, prefill 493 at 73,534 tokens against 507 at 77,612, needle HIT at 23,512 and
    # 73,534. `machines/services3/strata.nix` owns the sizing, the two margins and the
    # Magnitude refusal that rules out the other engine for this card.
    #
    # **Not switchable, and that is the box's shape, not a preference:** services3 has no
    # `./llm-node-packs.nix` and therefore no controller, so there is nothing to move the card
    # to and `common/check-llm-plans.nix`'s rule (`switchable` is a property of the box) decides
    # the flag. A second pack here would need the controller services2 and aibox run — and both
    # packs want all 11 GiB, so "offer both" would mean "move the card".
    "services3/qwen3.8-flash-next-q2_0" = {
      box = "services3";
      # Must equal the engine's `model_name` in `machines/services3/strata.nix`, because that is
      # what the engine lists in `/v1/models` and `plan.rs` joins on it.
      pack = "qwen3.8-flash-next-q2_0";
      title = "Qwen3.8-Flash-Next (Q2_0, 180B) on the GTX 1080 Ti";
      note = "CUDA 12.8 / sm_61 (Pascal), the full model at 2-bit — not the 1-bit Coder fine-tune; 31.6 GiB of experts, 4.28 GiB on the card in 3327 slots, 27.64 GiB resident in RAM, **262144** context at `--kv q4_0` (262144 at `int8` does not fit: 2234 slots and 509 MiB free on the card), needle 2/2 at 241,183 tokens; decode 24.0 tok/s, prefill 486.7 at 73,062; `machines/services3/strata.nix`";
      switchable = false;
      via = "strata-services3.int.leighhack.org";
      loadMs = 0;
    };

    # aibox keeps its controller (`machines/aibox/llm-node-packs.nix` declares two packs), so
    # this row stays `switchable = true` even though the menu no longer names the other one: the
    # flag is the box's shape, and `llm-node ensure` can still move the card. The pack the box
    # *boots* on (`qwen4-35b-a3b-ultra`) is off the menu since 2026-12-10, so whenever the card is
    # on it the menu's unplanned half lists it — see the header, and `machines/aibox/STRATA.md` for
    # which pack is the unit and which the child.
    "aibox/qwen3.8-flash-next-iq2xs" = {
      box = "aibox";
      pack = "qwen3.8-flash-next-iq2xs";
      title = "Qwen3.8-Flash-Next (IQ2_XS, 125B) on the Radeon iGPU";
      note = "HIP / gfx1030, the biggest model on the network and the only row with FP16 rocBLAS prompt GEMMs (~2.2x prefill of anything q4lite does on this card); the controller-owned pack, ~50 GiB of RAM; `machines/aibox/llm-node.nix`";
      switchable = true;
      via = "strata-aibox.int.leighhack.org";
      # 23 s measured to a healthy endpoint on 2026-12-05 (the compat receipt, STRATA.md);
      # the bound carries the first-start-after-a-bump GEMM warm on top.
      loadMs = 45000;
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
        # Empty for every row whose box answers on one endpoint; a Magnitude row would name
        # its own card because that box has two engines (`plan.rs::Combo::card`), and no live
        # row needs it since 2026-12-10.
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
