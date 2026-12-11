# The packs aibox can put on its Radeon 660M (gfx1030), as one fact with two readers.
#
# DATA — plain attrset, imported by `./llm-node.nix` (which renders it into the
# `/etc/llm-node/packs.json` the controller reads, and names the unit the boot pack is
# provided by) and by `common/check-llm-plans.nix` (which compares it with the router's
# menu, and by `./offload.nix`, whose resume watchdog has to know which pack the unit
# provides so it does not resurrect it under a pack the controller owns). It is not a
# module and defines no options.
#
# The shape is services2's (`machines/services2/llm-node-packs.nix` owns the argument for
# why the argv arrays are not written here): the menu and the box each state one half of
# the same fact, the guard compares them at build time, and the command lines stay on the
# box because they contain paths, a key file and flags this box measured.
#
# ## Why this box is switchable now
#
# Qwen4-35B-A3B Ultra (strata-q4-lite, all 10,240 experts in GTT, ~26 GiB) and
# Qwen3.8-Flash-Next IQ2_XS (the main engine, ~33 GiB of expert arena in RAM plus ~9-18
# GiB of GTT) each want the whole card and most of the 59 GiB of RAM; neither fits beside
# the other with anything else running, and the box has an OOM history from exactly that
# kind of co-residency (2026-11-21: 354 s of driver-induced pauses, two OOM kills,
# ./STRATA.md). "Offer both" therefore means "move the card", which is what
# `crates/llm-node` does and `./llm-node.nix` wires up. Measured 2026-12-05: the IQ2_XS
# pack loads on the current engine in 23 s to a healthy endpoint and answers
# (`FLASH-COMPAT-OK`), at ~50 GiB of RAM — the pack survived every bump since 2026-10-05
# and this one too.
{
  # Menu order is the order a person reads the page in; the join is by id, never by order.
  # The boot pack first: it is what pi, the Slack bot and a cold box find loaded.
  order = [
    "qwen4-35b-a3b-ultra"
    "qwen3.8-flash-next-iq2xs"
  ];

  packs = {
    # The engine the box boots with, so that pi and the Slack bot — which dial
    # `strata-aibox.int.leighhack.org` directly and have no idea any of this exists — find a
    # model loaded. `./strata.nix` owns its flags; the pack is provided by the unit, not
    # by a child process, so a broken controller cannot take the box's default model down.
    # `default = true` is what `./offload.nix`'s watchdog compares the controller's state
    # against: when the state names any other pack, the card is the controller's and the
    # watchdog must not restart this unit under it.
    "qwen4-35b-a3b-ultra" = {
      title = "Qwen4-35B-A3B Ultra";
      default = true;
      # ~10 s measured to loaded (./STRATA.md, 2026-12-05); the menu's polling bound is
      # generous because a load that fails slow reads worse than a poll that waits.
      loadMs = 15000;
      log = "/var/lib/strata/strata.log";
    };

    # The 125B this box served until 2026-12-05, kept as the menu's second row rather than
    # deleted with the config that served it: `STRATA_HIP_PROMPT_F16=1` gives it ~2.2x the
    # prefill of anything q4lite can do on this card (82.5 tok/s cold, ./STRATA.md's
    # "Prefill 2.2x" section), and that number is the reason to keep the row at all. The
    # controller owns it as a child process: no unit, no `Restart = always`, and the card
    # is freed first from both directions (`stopUnits` names the unit pack above).
    "qwen3.8-flash-next-iq2xs" = {
      title = "Qwen3.8-Flash-Next (IQ2_XS, 125B)";
      # 23 s measured to a healthy endpoint on 2026-12-05 (the pack survived the bump);
      # the first start after an engine bump pays the GEMM-library warm on top
      # (./STRATA.md: ~13 s at 0.1.59.1), so the menu's bound carries a margin.
      loadMs = 45000;
      log = "/var/lib/llm-node/qwen38-flash.log";
    };
  };
}
