# HELPER — a function modules call; not a module (defines no options) and not a table
# (it decides nothing about the network, it *translates*).
#
# The rows the nightly audit asks, turned into the one JSON document `crates/night-audit` reads.
#
# Why a file rather than a `let` inside `machines/services1/services/night-audit.nix`: two consumers
# must agree on it byte for byte — the module that renders it into a store path, and
# `./check-audit-questions.nix`, which refuses a row that cannot support a verdict. Same reason
# `./census-rows.nix` and `./night-warden-rules.nix` exist.
#
# ## What this table is, and what it is not
#
# It is the investigation half. There is no action table: a row can only say what it read, and the
# state word is the whole of its authority. `crates/night-warden` has an action table and tiers
# because it can act; this crate has none, so a row that reads like a command is not a row.
#
# Every row here is a fact a query alone cannot answer — that is the reason the crate exists next to
# the warden. A `/metrics` page, a pinned file and the crate's own state file are facts a running
# process holds, and an evaluation cannot ask them (rule 31), so they are asked on a timer and the
# answer carries where it came from.
#
# ## Which table owns each half of a row
#
#   * `url` — spelled out of `common/hosts.nix` for a socket, and out of the module that renders the
#     file for a `file` row. A port written here is a port that can drift from the module that chose
#     it (`common/exporters.nix` is 9100/9558/9633), which is why the guard checks the *host* against
#     `localPrefixes` rather than trusting these numbers.
#   * `threshold` — read from `common/health-thresholds.nix` where that table already has the number.
#     A threshold spelled twice drifts the moment somebody retunes one of them (rule 2). The rows that
#     cannot read it say so in their `note`, so a retune is a change to one row and not to a habit.
#   * `labels` — the label the series is keyed by. Matching is a subset test in
#     `crates/common-rs/prom`, so a row that names `device` still reads the series when the exporter
#     arrives with labels the row did not name.
#   * `agentOrder` / `bases` — one row, `llm-hub`, whose `baseUrl` is `common/llm-endpoints.nix`
#     verbatim. The pass dials the hub rather than walking the per-engine `agentOrder`, because a
#     harness that picks the model for the task needs one address to name it at; see `model`.
#   * `model` — a qualified `<box>/<pack>` **menu key** from `common/llm-plans.nix`, never a model
#     id: the guard proves the pack is in that box's own pack file, and the engine still owns what
#     it reports on `/v1/models` (`docs/pi-agent-models.md`).
#   * `severities` / `cmps` / `budget` — the pass's bounds, decided here because a bound the crate
#     invented is a bound nobody decided, and `crates/night-audit/src/config.rs` refuses a row outside
#     them at load.
#   * `networks` — `localPrefixes`, the one list that says what counts as inside the network: the
#     pass's blast radius, which the module's `IPAddressDeny=any` turns into an errno.
#
# ## What is deliberately not in the table yet
#
# A row for the door's auth failures (`nginx-sso`, `anubis`, sshd), which is what "look for hacking
# attempts" would need. It is not here because the counters do not exist yet: the door exposes no
# per-credential failure series, so the row would answer `quiet` forever — the shape
# `./check-warden-rules.nix` refuses. The exporter row is the first half of that work
# (`common/exporters.nix`), and the guard refuses the row until the exporter exists.
{
  hosts,
  vlans,
  endpoints,
  plans,
  sshKeys,
  hostname,
}: let
  # The same derivation the census and the router's own dnsmasq/nftables files use
  # (`machines/gw/lib/network-tables.nix`), so the blast radius the guard checks is the one the
  # router writes, not a second list this file made up.
  TABLES = import ../machines/gw/lib/network-tables.nix;
  severities = ["info" "note" "warn" "error" "critical"];
  cmps = ["lt" "eq" "gt"];

  budget = {
    maxLlmCalls = 1;
    maxTokens = 3000;
    promptVersion = "night-audit/1";
    llmTimeoutS = 15;
    httpTimeoutS = 3;
  };

  nodeUrl = "http://${hosts.${hostname}}:9100/metrics";
  smartUrl = "http://${hosts.${hostname}}:9633/metrics";

  # The pin file is a fact only a timer can check: the pin table says how many keys a box must have
  # pinned, and the file on the box is the box's answer. The expectation is the table's own size —
  # not a number this file guessed — and the guard refuses the row if the two disagree.
  pinPath = "/etc/ssh/ssh_known_hosts";
  pinCount = builtins.length (builtins.attrNames sshKeys);

  questions = [
    {
      id = "self/passAgeS";
      scheme = "self";
      url = "";
      metric = "";
      labels = {};
      severity = "warn";
      gate = false;
      cmp = "lt";
      threshold = 90000;
      note = "the agent's first fact: a pass that has not run is not a pass that found nothing. 25 h, so one missed night is reported once and then read as normal.";
    }
    {
      id = "disk/spare";
      scheme = "http";
      url = smartUrl;
      metric = "smartctl_device_available_spare";
      labels = {};
      severity = "warn";
      gate = true;
      cmp = "gt";
      threshold = 10;
      note = "the drive's own number through its own exporter. The sign of a dying disk is the series going quiet, not the value: a build cannot ask and an eval must not (rule 31).";
    }
    {
      id = "disk/temp";
      scheme = "http";
      url = smartUrl;
      metric = "smartctl_device_temperature";
      labels = {};
      severity = "note";
      gate = true;
      cmp = "lt";
      threshold = 45;
      note = "45 is this table's decision, not `common/health-thresholds.nix`'s — that table has load and memory, not a drive. Named as the source so a retune is one row.";
    }
    {
      id = "prom/load1";
      scheme = "http";
      url = nodeUrl;
      metric = "node_load1";
      labels = {};
      severity = "info";
      gate = true;
      cmp = "lt";
      threshold = 8;
      note = "`loadFactor` (2) times this box's 4 threads, the factor read from `common/health-thresholds.nix`; the consequence for *this* box is 8, which is why the row is per box.";
    }
    {
      id = "ssh/pinnedKeys";
      scheme = "file";
      url = "file://${pinPath}";
      metric = "";
      labels = {};
      severity = "error";
      gate = false;
      cmp = "eq";
      threshold = pinCount;
      note = "the rendered file against the table that renders it: a box whose pin file has fewer lines than the table has entries has lost a key, and a job's ssh dies at a `Host key verification failed` that reads as an outage (rules 25 and 32).";
    }
  ];

  questionUrls = map (q: q.url) questions;

  # The model, as a **menu key** — `services2/qwen3.8-flash-next-q2_0`, the 180B at 2-bit on the
  # RTX 3060: services2's CUDA/sm_86 engine answers it at 262,144 context (`https://llm.int…/v1/models`
  # → 200 unkeyed on the LAN; its public twin `llm.leighhack.org` answers 401 without the key, so the
  # `*.int` row is the only one this pass can dial at all), while the *same pack id* on services3 is a
  # different box, a Pascal card and 24.0 tok/s. So the box half is the whole of the choice, and it is
  # the reason this is not a model id:
  # `common/llm-plans.nix`'s header says “**Never a model id** … The one exception is `pack` … it
  # is the *join key* the box's own pack file uses”, and `common/check-llm-plans.nix` refuses a
  # row whose pack is not in that file — the assertion `machines/gw/llm-hub.nix` already carries
  # as its own module assertion. Naming the row is therefore a guarded decision, not the
  # hand-copied id `docs/pi-agent-models.md` records as deleted; the id itself stays the engine's
  # to state, and the hub translates the key into a card switch before it forwards.
  #
  # **Moved 2026-12-10** from `services2/qwen4-35b-a3b-balanced`, which was one of the six rows
  # taken off the menu that day (`common/llm-plans.nix`'s "What the menu carries today"): this key
  # is asserted against `plans.order` below, so a parked row is an evaluation failure rather than a
  # 03:19 404 — which is exactly the trap the check exists for, and the reason the key had to move
  # with the table rather than stay describing the box's old quality row.
  #
  # Bound in the `let` (not the result attrset) so the `assert` below can name it — a sibling
  # attribute is not in scope inside its own attrset — and the key is checked against `plans.order`
  # rather than trusted: a rename in `common/llm-plans.nix` fails the evaluation here, not the
  # 03:19 pass, where the change gate would report a narrative that never happened as "nothing
  # moved".
  modelKey = "services2/qwen3.8-flash-next-q2_0";

  hubId = "llm-hub";
in {
  inherit severities cmps budget questions questionUrls pinPath pinCount;
  hostname = hostname;
  networks = TABLES.localPrefixes vlans;

  # One endpoint, and it is the hub: `common/llm-endpoints.nix`'s `llm-hub` row is `crates/llm-hub`
  # on `gw`, whose menu rows *are* the engines, so one OpenAI-shaped URL reaches every in-network
  # card. This is a deliberate departure from `agentOrder` — the pass no longer walks a failover
  # list, it dials one address — and the `agent = false` flag on that row is the argument against
  # it, written for `slack-agent`: the hub refuses a **bare** name that two boxes answer (“a 404
  # naming both”, `docs/llm-hub.md` §8), which matters to a consumer whose whole design is taking
  # the first answer. The pass is not such a consumer any more: it sends the *qualified* id below,
  # which `crates/llm-hub/src/plan.rs` calls “the only form this endpoint accepts as unambiguous”,
  # so nothing is chosen for it and the row's objection does not apply. A second base would be a
  # failover arm with no ordering decision behind it, so the list has exactly one entry and
  # `./check-audit-questions.nix` refuses more.
  # One endpoint, and it is the hub: `common/llm-endpoints.nix`'s `llm-hub` row is `crates/llm-hub`
  # on `gw`, whose menu rows *are* the engines, so one OpenAI-shaped URL reaches every in-network
  # card. This is a deliberate departure from `agentOrder` — the pass no longer walks a failover
  # list, it dials one address — and the `agent = false` flag on that row is the argument against
  # it, written for `slack-agent`: the hub refuses a **bare** name that two boxes answer (“a 404
  # naming both”, `docs/llm-hub.md` §8), which matters to a consumer whose whole design is taking
  # the first answer. The pass is not such a consumer any more: it sends the *qualified* id below,
  # which `crates/llm-hub/src/plan.rs` calls “the only form this endpoint accepts as unambiguous”,
  # so nothing is chosen for it and the row's objection does not apply. A second base would be a
  # failover arm with no ordering decision behind it, so the list has exactly one entry and
  # `./check-audit-questions.nix` refuses more.
  model = assert builtins.elem modelKey plans.order; modelKey;

  bases = [endpoints.endpoints.${hubId}.baseUrl];
  agentOrder = [hubId];
}
