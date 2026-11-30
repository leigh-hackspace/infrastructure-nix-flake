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
  order = [
    "qwen3.8-flash-next-coder-iq1m"
    "inkling-2-mini"
  ];

  packs = {
    # The engine the box boots with, so that pi and the Slack bot — which dial
    # `strata.int.leighhack.org` directly and have no idea any of this exists — find a model
    # loaded. `machines/services2/strata.nix` owns its flags; 55 s is that module's measured
    # time to `ready:`.
    "qwen3.8-flash-next-coder-iq1m" = {
      title = "Qwen3.8-Flash-Next Coder (IQ1_M)";
      # Default pack of the box: `llm-node-warm.service` ensures exactly this at boot.
      default = true;
      loadMs = 55000;
      log = "/var/lib/llm-node/qwen-coder.log";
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
