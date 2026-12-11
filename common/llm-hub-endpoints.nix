# DATA — plain attrset read by `import` from anywhere in the tree; it is not a module and defines no options.
#
# The rows `llm-hub` renders into `/etc/llm-hub/endpoints.json` (`crates/llm-hub`),
# one per card on `llm.int.leighhack.org`: what to call the endpoint and where to ask.
#
# ## Why a table, when the addresses are already in `common/llm-endpoints.nix`
#
# That table is *chat failover*: `agentOrder`, the pi/agent vocabulary (`api`, `compat`,
# the thinking maps), and a `note` written to be read as prose in a config file. The hub
# wants a display name, one line of it, and the address, in an order a person scans.
# Copying the whole endpoint row into the hub's file would put a thinking-style map on a
# status page, and pointing the hub at the chat table would let a bot's failover order
# decide a page's layout. So this table holds the hub's own two facts, and **every
# `baseUrl` here is the byte-identical address of a row in `common/llm-endpoints.nix`**
# — which is the one way these two files can be checked without a second socket: an
# address that drifts is a card that fails in front of someone (`just llm-hub-probe`)
# rather than a page that quietly lists an engine nobody asks.
#
# ## What must never appear here
#
# **A model id, a context window, or a modality.** Those are what the engines say at run
# time; `common/llm-endpoints.nix`'s header owns the argument and `docs/pi-agent-models.md`
# owns the history of a hand-copied copy of them. `note` is *provenance for a human* — which
# card is in that box, and which module owns it — and never a claim about what is loaded,
# because "what is loaded" is the fact that drifts and the reason this crate exists.
#
# **A credential.** Every `baseUrl` is a front-door `*.int` name whose row carries
# `strataBearer = true`, so the door injects the engine key on the LAN and the hub holds
# no LLM credential at all (rule 31's other half).
let
  hubOrder = [
    # Two cards for one box, because services2 now runs two engines on its one card and
    # they answer at different names: `services2` is the strata controller's menu (the
    # pack list, switchable), and `services2-magnitude` is Magnitude's own model list.
    # The card *id* is therefore no longer the box id — `common/llm-plans.nix`'s `card`
    # field names which card a row joins, and `plan.rs` reads a missing one as the box,
    # which is every row that predates this.
    "services2-magnitude"
    "services2"
    "aibox"
    "services3"
    "services4"
  ];

  endpoints = {
    "services2" = {
      name = "services2 — RTX 3060";
      baseUrl = "https://strata-services2.int.leighhack.org/v1";
      note = "CUDA 13 / sm_86, the tuned engine; `machines/services2/strata.nix`";
    };

    "services2-magnitude" = {
      name = "services2 — Magnitude (RTX 3060)";
      baseUrl = "https://magnitude.int.leighhack.org/inference/v1";
      note = "the second engine on the same card; `/props` is 403, so the window and the thinking flag are read from `/v1/models`; `machines/services2/magnitude.nix`";
    };

    "aibox" = {
      name = "aibox — Radeon iGPU";
      baseUrl = "https://strata-aibox.int.leighhack.org/v1";
      note = "HIP / gfx1030 on 59 GiB of RAM; one card, two packs moved on request (Qwen4 Ultra is the boot pack; the 125B flash-next is the controller-owned one); `machines/aibox/llm-node.nix`";
    };

    "services3" = {
      name = "services3 — GTX 1080 Ti";
      baseUrl = "https://strata-services3.int.leighhack.org/v1";
      note = "CUDA 12.8 / sm_61 (Pascal), the full 180B at 2-bit since 2026-12-10; `machines/services3/strata.nix`";
    };

    # No card at all, so `name` says what the box has instead — which is the only honest
    # label for a row whose speed is set by an AVX2-only CPU, not by a GPU tier.
    "services4" = {
      name = "services4 — no GPU, CPU only";
      baseUrl = "https://qwen4.int.leighhack.org/v1";
      note = "12× Haswell-E, AVX2 only, DDR4-2400; llama.cpp with no layer offloaded (`--n-gpu-layers 0`); `machines/services4/llm-qwen4.nix`";
    };
  };
in {
  inherit hubOrder endpoints;

  # The file `llm-hub --endpoints` reads, as JSON, in `hubOrder`: one object per row,
  # with the four keys `crates/llm-hub/src/endpoints.rs` reads and no others (that
  # reader drops a row with no `baseUrl` rather than rendering a card that can never
  # answer, which is the only shape of mistake it can make for us).
  #
  # `probeRoot` is absent on purpose: the reader derives `/props` from the URL's origin,
  # which is where both dialects serve it (measured 2026-11-28 — `/v1/props` answers 404
  # on all three), and a row that restated it could disagree with the address above it.
  # The key exists in the reader for the day an endpoint genuinely needs it.
  toJSON = builtins.toJSON {
    endpoints =
      map (id: {
        inherit id;
        name = endpoints.${id}.name;
        baseUrl = endpoints.${id}.baseUrl;
        note = endpoints.${id}.note;
      })
      hubOrder;
  };
}
