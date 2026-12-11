# DATA — plain attrset read by `import` from anywhere in the tree; it is not a module and defines no options.
#
# The inference endpoints this network can put a chat agent in front of: which one
# exists, what it is called, where its OpenAI-dialect root is, and in what order to
# try them. `common/pi-endpoints.nix` imports this file for `name` and `baseUrl`
# rather than repeating them (AGENTS.md rule 2: one fact, one place), and keeps its
# own `compat`/`thinkingLevelMap` blocks because those are pi-specific and belong
# with pi. `machines/services1/services/slack-agent.nix` renders `agentOrder` into
# the file `slack-agent --endpoints-file` is handed.
#
# One row here is not an engine: `llm-hub` is `crates/llm-hub` on `gw`, whose menu rows *are*
# the engines. It lives in this table so the consumers cannot disagree about that address either
# — pi dials it as one endpoint (`common/pi-endpoints.nix` keeps one row for the three
# in-network engines rather than three), and `slack-agent` deliberately does not: its row
# carries `agent = false`, and the reason is in the row's own note.
#
# ## What must never appear in this file
#
# **A model id.** Every row is a URL; the id, the context window and the modalities
# are what `GET {baseUrl}/models` says at run time. A hand-written copy of those
# facts existed here once under pi's name, every class of it had already drifted, and
# it is deleted over it — `docs/pi-agent-models.md` and rule 31. `slack-agent probe`
# is the command that prints what it actually discovered on each box.
#
# **A credential.** Every `baseUrl` here is a front-door `*.int` name whose row
# carries `strataBearer = true`, so nginx injects the engine key on the LAN and no
# client holds one (`common/nginx/front-door.nix`, `common/front-door.nix`). That has
# been true of every row since 2026-11-21, when services3's llama.cpp (the last row
# gated only by the LAN ACL) was replaced by a Strata engine and took the header with
# it; the LAN ACL still gates every `*.int` name as well.
#
# ## `agentOrder`, and why the order is a decision
#
# First answer wins, so this is the quality ordering as much as the resilience one.
# Measured 2026-11-16 with `just slack-agent-probe` and `just slack-agent-ask`,
# re-measured 2026-11-21 when services3 changed engine, and re-read 2026-12-10 when
# that box moved off the 1-bit Coder pack: services2 answers the tool-calling
# benchmark correctly; aibox is a bigger general model with twice the context and,
# since 2026-11-23, the box whose RAM is no longer shared with the fleet's builds
# (machines/aibox/STRATA.md is the record of what that sharing cost the engine); and
# services3 is the **27 tok/s 180B at 2-bit** on an 11 GB Pascal card — no longer a
# copy of services2's pack (`machines/services3/strata.nix` owns why, with the
# measured comparison), still slower than services2 and still a first token that can
# take minutes at long context, so it is the third arm and not the first. `zen3` is
# excluded from the agent because it is off-network and unreachable from several of
# these boxes by design.
let
  # The failover order for chat.  The keys are the door's `<engine>-<box>` names, so an
  # id here and the `*.int` name it dials are the same fact stated once.
  agentOrder = ["strata-services2" "strata-aibox" "strata-services3"];

  endpoints = {
    "llm-hub" = {
      name = "llm.int (the inference router — every card, one endpoint)";
      shortName = "llm.int (router)";
      baseUrl = "https://llm.int.leighhack.org/v1";
      note = ''
        Not an engine: `crates/llm-hub` on `gw`, whose menu rows *are* the engines — it answers
        `/v1/models` with `<box>/<pack>` ids that carry each row's own `meta.n_ctx`, and it
        switches the card a name asks for before it forwards. One URL therefore reaches every
        in-network card, which is why `common/pi-endpoints.nix` has one row for the three
        engines instead of three (`docs/pi-agent-models.md` owns that table).

        `agent = false`: `slack-agent` walks `agentOrder` and takes the **first answer**, which
        is a decision about which engine answers best. This endpoint refuses exactly that
        decision — a bare name with two answers is a 404 naming both (`docs/llm-hub.md` §8) —
        so pointing the bot here would move the choice from the bot's order into the flake,
        silently, and would put a queue depth and a model switch in front of a bot that already
        has its own failover. The per-engine rows below stay, and stay in `agentOrder`, for that
        consumer.'';
      agent = false;
    };

    "strata-services2" = {
      name = "Strata (services2, RTX 3060)";
      shortName = "services2 (RTX 3060)";
      baseUrl = "https://strata-services2.int.leighhack.org/v1";
      note = ''
        The CUDA engine, and the one the user asked to put the bot in front of.
        `machines/services2/strata.nix`; door row `strata-services2.int.leighhack.org`
        (`strataBearer`, so the LAN gets the key injected).'';
    };

    "magnitude" = {
      name = "Magnitude (services2, RTX 3060)";
      shortName = "services2 (Magnitude)";
      baseUrl = "https://magnitude.int.leighhack.org/inference/v1";
      note = ''
        The second engine on services2's card and the box's default since 2026-12-08:
        `machines/services2/magnitude.nix`, door row `magnitude.int.leighhack.org`
        (`strataBearer`, so the LAN gets the key injected). Same GPU, same model family as
        the Strata rows on this box — Qwen4-35B-A3B — but a different engine and a different
        pack (the vendor's NVFP4 build): prefill ~1,370 tok/s against Strata's ~305, decode
        a wash. `/props` is a 403 here; the window and the thinking flag come from
        `/v1/models` (`context_length`, `reasoning.default_enabled`).'';
    };

    "strata-aibox" = {
      name = "Strata (aibox)";
      shortName = "aibox (iGPU)";
      baseUrl = "https://strata-aibox.int.leighhack.org/v1";
      note = ''
        aibox's Radeon iGPU engine, `machines/aibox/strata.nix`, door row
        `strata-aibox.int.leighhack.org`. Qwen4-35B-A3B (Strata's strata-q4-lite,
        the Ultra pack) since 2026-12-05 — the biggest model on the network
        again, and a different register of answer from the Coder packs.'';
    };

    "strata-services3" = {
      name = "Strata (services3, GTX 1080 Ti — Pascal, slowest)";
      shortName = "services3 (GTX 1080 Ti)";
      baseUrl = "https://strata-services3.int.leighhack.org/v1";
      note = ''
        `machines/services3/strata.nix`, door row `strata-services3.int.leighhack.org`
        (`strataBearer`, like the other two). The **full 180B Qwen3.8-Flash-Next at
        Q2_0** since 2026-12-10 — *not* the same pack as `strata-services2`, which
        still serves the 1-bit Coder fine-tune; this box took the 2-bit model from it
        after the `mem=30G` cap came off, and it measures faster as well as better
        (27.1 tok/s decode against the 1-bit pack's 17.6–21 on this same card). Still
        the slowest of the three engines and the one whose first token can take minutes
        at long context. In place of that box's llama.cpp since 2026-11-21 — so the row
        that was `llama-services3` (a Vulkan llama-server that no longer runs, at a name
        that now 502s) stays retired rather than repointed.'';
    };

    # The mirror of the hub's `services4` card, at the byte-identical address the hub
    # guard can check — **and deliberately absent from `agentOrder` above.** That list is
    # the quality ordering, and this box answers at ~3.8 tok/s from a 1.5625 bpw quant on
    # 12 AVX2-only threads with no GPU to offload a layer to; nothing a person asks a bot
    # should land on it while a 3060 and a 1080 Ti are answering. It is here so the two
    # tables cannot drift about the address, which is the file header's stated invariant.
    "llama-services4" = {
      name = "llama.cpp (services4, no GPU — CPU-only, slowest)";
      shortName = "services4 (CPU only)";
      baseUrl = "https://qwen4.int.leighhack.org/v1";
      note = ''
        `machines/services4/llm-qwen4.nix`, door row `qwen4.int.leighhack.org`
        (`strataBearer`, like the other inference names). Not in `agentOrder`: no usable
        GPU (`--n-gpu-layers 0`), so a 3.8B-active MoE of ~56B total params decodes on
        AVX2-only Haswell-E at ~3.8 tok/s — the row exists so the hub's address and this
        one cannot drift, not to serve a chat turn.'';
    };

    "strata-zen3" = {
      name = "Strata (zen3, R9700 — off-network, faster, bigger context)";
      shortName = "zen3 (off-network)";
      baseUrl = "https://llm.ai.chrisdell.info/v1";
      note = ''
        Not this flake's box; reachable over the WAN only, which several of these
        machines have no route to (the WAN backup gives no inbound, and services3's
        uplink is a USB dongle). Declared so pi can still be pointed at it from a
        box that can, and excluded from `agentOrder` so a hackspace bot never waits
        on a link that is not there.'';
      agent = false;
    };
  };
in {
  inherit agentOrder endpoints;

  # The `--endpoints` spec `slack-agent` reads, in `agentOrder`, as
  # `url|shortName,url|shortName`.  Built here so the order and the labels cannot
  # disagree with the table, and so the deployed config is one store path someone
  # can `cat`.
  toAgentSpec = builtins.concatStringsSep "," (
    map (id: "${endpoints.${id}.baseUrl}|${endpoints.${id}.shortName}")
    (builtins.filter (id: endpoints.${id}.agent or true) agentOrder)
  );
}
