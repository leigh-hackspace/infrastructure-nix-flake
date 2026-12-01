# DATA — plain attrset read by `import` from anywhere in the tree; it is not a module and defines no options.
#
# Every inference endpoint the fleet's `pi` installs may dial, and what `pi-agent-sync`
# is allowed to assume about each one. Rendered by `common/pi-agent.nix` into a
# `pkgs.writeText` store path, which the unit hands straight to `--config` (there is no
# `/etc/pi-agent`), read by `crates/pi-agent-sync`, which turns it into
# `~/.pi/agent/models.json` on every box. `docs/pi-agent-models.md` owns the mechanism;
# this file is the table.
#
# ## What belongs here, and what must never be written here
#
# **Not here:** a model id, a context window, or an output limit. Those are properties
# of a *running engine* and this file's whole purpose is to stop asserting them — every
# hand-written copy that preceded it had already gone stale (aibox reports `n_ctx`
# 262144 against the 131072 its own `pi-models.json` claimed; zen3 reports 393216
# against 262144; and zen3's model has since changed quant, so its old id answers
# nothing at all). Measured 2026-11-14, receipts in `docs/pi-agent-models.md`.
#
# **Never here:** a credential. `apiKey` is a placeholder whose only job is to make pi
# list the model, because nothing that authenticates to these endpoints is held by a
# client: every Strata engine — services2's, aibox's and services3's, which replaced
# that box's llama.cpp on 2026-11-21 — is behind a `strataBearer` row on
# `common/front-door.nix`, which injects `strata_api_key` at the door, so no client
# holds the key. This is not tidiness — the pre-flake `models.json` dialled
# `10.3.1.21:8080`
# and `10.3.1.32:8080` directly and so **carried the real `strata_api_key`**, in
# `~/.pi/agent/models.json`, on four boxes (found 2026-11-14; rotation is the open item
# in `docs/follow-ups.md`). Every row here is therefore a front-door name or an
# out-of-band host, and the file it renders is 0444 on purpose.
#
# **Here, and only here:** what no probe can tell you — which API dialect to speak,
# which compat claims are *verified* rather than advertised, what the thinking levels
# map onto, and how much of a context window to hand an output limit.
#
# Which endpoints exist, what they are called and where they are is *not* stated
# here: it comes from ./llm-endpoints.nix, so the fleet's two consumers of the
# inference boxes (pi, and the Slack agent's harness) cannot disagree about an
# address. What is stated here is only what no probe can tell you about a running
# engine and only pi cares about.
let
  LlmEndpoints = import ./llm-endpoints.nix;
  endpoint = id: LlmEndpoints.endpoints.${id};
in {
  # The provider id is the key, and it is load-bearing in two places: pi's
  # `settings.json` `defaultProvider` names it, and `pi-agent-sync` replaces a provider
  # *by id*, so renaming one is a user-visible change and not a cosmetic one. It is also why
  # the rows below are allowed to shrink at all: `pi-agent-sync`'s
  # `prune_undeclared_providers` drops a provider the *last run* can be proved to have written
  # (its status file's `written` ∪ `keptStale`) and that this table no longer declares, so a
  # retired row cannot leave a stale model list on every box. A provider that proof does not
  # reach — hand-written, or one written before the proof existed — stays, which is the same
  # guarantee `merge_packages` gives for a person's `settings.json`.
  #
  ## One row for the three in-network engines (2026-12-01)
  #
  # The per-box rows are gone: `llm-hub` answers all three cards from one URL, and its menu
  # carries the facts each row used to have to state — the id (`<box>/<pack>`, so pi's picker
  # can still name the card a request lands on), the window (`data[].meta.n_ctx`, per row, and
  # the pair that makes this table exist: the same Coder pack reports 262,144 on one card and
  # 131,072 on another), and the modalities. What is declared below is therefore only pi's own
  # dialect claims. Measured 2026-12-01 through the door, receipts in `docs/llm-hub.md` §8.
  #
  # Three consequences of the merge, each one deliberate:
  #
  #  * **One endpoint, one failure domain.** A hub that is down takes pi's menu with it, where
  #    a door row that still proxies to a live engine used to keep its own provider. The engines
  #    are still reachable — `common/llm-endpoints.nix` keeps the per-engine rows, and
  #    `slack-agent` still walks them — it is pi's answer that changes, and the visible symptom
  #    is `keptStale` with the previous menu, not an empty one.
  #  * **A divisor, not an output limit.** `maxTokensDivisor` is per provider and the window is
  #    per row, so this provider now answers three windows with one policy. A quarter, not the
  #    module's eighth: the eighth of 131,072 is 16384, which is not enough for pi's context
  #    compression to summarise a long session in one reply — the caller that needs the ceiling
  #    most — and every row here used to get 32768 (two of them from the eighth of 262,144, the
  #    third from `strata-services3`'s own quarter). A quarter reproduces all three numbers and
  #    keeps `maxTokensMax`'s 32768 as the ceiling, so a later window bump still cannot promise
  #    an output nobody waits for. `docs/pi-agent-models.md` owns the policy; see also the
  #    walk-back that a `max-context` change costs an absolute number.
  #  * **One `compat` block for every row pi may dial, with provenance per engine.** The block
  #    below is measured against services2's engine and against aibox's, *inherited* for
  #    services3 (same binary, same pack, the Pascal card being the one variable no arm of
  #    services2's tuning ever ran), and **never measured at all for the Inkling pack**, which
  #    has never been driven from pi — a different engine binary on services2's own box. One
  #    block for four rows is the un-measured claim this file's header warns about; `docs/follow-ups.md`
  #    owns the item that either measures Inkling from pi or splits the row. Widening it because
  #    the router answers OpenAI-style requests is not the same thing as having driven it: pi's
  #    own guidance (and this file's rule) is to describe verified differences only.
  #
  # Thinking is *not* declared here, and does not need to be: `/props` is refused on this socket
  # (one `/props` body is one loaded model's settings), so the answer moved onto the row —
  # `crates/llm-hub/src/plan.rs` carries the card's measured `/props chat_template <think>` with
  # its source, `common-rs/llm::models_from` reads it, and a row nothing reported still has no
  # `reasoning` field, which is pi's "not reasoning" default rather than a claim.
  "llm-hub" = {
    name = (endpoint "llm-hub").name;
    baseUrl = (endpoint "llm-hub").baseUrl;
    note = ''
      `crates/llm-hub` on `gw` — not an engine. It answers the menu of `common/llm-plans.nix`
      (three cards, four rows today) and switches the card a qualified id names before it
      forwards, through the door's own row for that card, so no key lives here: the door row for
      `llm.int.leighhack.org` is `direct` (upstream is this hub's loopback socket), and the
      engine rows keep injecting `strata_api_key` on the `via` name the hub dials. Ask
      `just llm-hub-status` / `just llm-hub-probe` for what it saw, and
      `docs/llm-hub.md` §8 for the receipt.'';
    maxTokensDivisor = 4;
    compat = {
      supportsStore = false;
      supportsDeveloperRole = false;
      supportsReasoningEffort = false;
      supportsUsageInStreaming = true;
      supportsStrictMode = false;
      maxTokensField = "max_tokens";
      thinkingFormat = "qwen-chat-template";
    };
    thinkingLevelMap = {
      off = "off";
      minimal = null;
      low = "low";
      medium = "medium";
      high = "high";
      xhigh = null;
      max = null;
    };
  };

  "strata-zen3" = {
    name = (endpoint "strata-zen3").name;
    baseUrl = (endpoint "strata-zen3").baseUrl;
    note = ''
      Not this flake's box: a Strata engine on `zen3-nixos`, reachable over the WAN.
      It is in this table because the point is that one declaration covers every
      machine, and because it has been the fallback that makes a big-context session
      possible at all (measured in `machines/aibox/STRATA.md`: ~51 tok/s decode,
      ~1184 tok/s prefill against aibox's). Expect it to be unreachable from a box that
      has no route (the WAN backup gives no inbound and services3's uplink is a USB
      dongle), which is a `keeping the previous model list` line in the status, not an
      error. '';
    compat = {
      supportsStore = false;
      supportsDeveloperRole = false;
      supportsReasoningEffort = false;
      supportsUsageInStreaming = true;
      supportsStrictMode = false;
      maxTokensField = "max_tokens";
      thinkingFormat = "qwen-chat-template";
    };
    thinkingLevelMap = {
      off = "off";
      minimal = null;
      low = "low";
      medium = "medium";
      high = "high";
      xhigh = null;
      max = null;
    };
  };
}
