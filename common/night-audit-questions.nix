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
#   * `agentOrder` / `bases` — `common/llm-endpoints.nix` verbatim. No model id appears here:
#     `docs/pi-agent-models.md`'s rule is that models are discovered, so the pass asks
#     `GET {base}/models` and records what it was told.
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
in {
  inherit severities cmps budget questions questionUrls pinPath pinCount;
  hostname = hostname;
  networks = TABLES.localPrefixes vlans;
  # `agentOrder` and the per-row `baseUrl`, verbatim from `common/llm-endpoints.nix`: the helper is
  # the only place both consumers read them, and no model id is spelled here (rule: models are
  # discovered at run time, `docs/pi-agent-models.md`).
  bases = map (id: endpoints.endpoints.${id}.baseUrl) endpoints.agentOrder;
  agentOrder = endpoints.agentOrder;
}
