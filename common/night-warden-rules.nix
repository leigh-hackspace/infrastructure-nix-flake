# HELPER — a function modules call; not a module (defines no options) and not a table
# (it decides nothing about the network, it *translates*).
#
# The flake's DATA tables turned into the one JSON document `crates/night-warden` reads: the rule
# table the nightly pass asks, and the action table the pass is allowed to use.
#
# ## Why a file rather than a `let` inside `machines/services4/night-warden.nix`
#
# Two consumers must agree on it byte for byte: the module that renders it into a store path, and
# `./check-warden-rules.nix`, which refuses a document that cannot support a verdict. That is the
# same reason `./census-rows.nix` exists, and the same reason
# `../machines/gw/lib/network-tables.nix` exists for dnsmasq and nftables. The rule set is
# *derived* here rather than written out per consumer.
#
# ## What each half of the document is, and which table owns it
#
#   * `hosts`, `macs`, `wake` — the **declared** side. `macs` is every MAC in
#     `common/dns-records.nix`. `wake` is `records.<name>.wake`, the physical NIC's address, and
#     **never `macs[0]`**: `docs/ups-and-fleet-shutdown.md` §8's amendment is that a reservation's
#     MAC is not a wake MAC, because a VLAN child's address wakes nothing. A row with no `wake` is
#     not a wake row, and the pass says "no wake MAC in `common/dns-records.nix`" rather than
#     guessing.
#   * `networks` — `localPrefixes`, the same list `./census-rows.nix` gives the census and the same
#     one `machines/gw/network-status.nix` reads. It is the pass's blast radius: every rule URL is
#     inside it, and the module's `IPAddressDeny=any` is what turns that from a convention into an
#     errno. `./check-warden-rules.nix` refuses a rule URL whose host is outside it.
#   * `severities`, `tiers`, `denyUnits`, `budget` — the pass's own bounds, decided here because a
#     bound the crate invented is a bound nobody decided. `crates/night-warden/src/rules.rs::load`
#     refuses a row outside them, and the guard refuses the shapes that would make a verdict
#     impossible.
#   * `order`, `bases` — `common/llm-endpoints.nix`'s `agentOrder` and its per-row `baseUrl`,
#     verbatim. **No model id appears in this file.** `docs/pi-agent-models.md`'s rule is that
#     models and context windows are discovered, so the pass asks `GET {base}/models` and records the
#     model it was told. `declaredModels` is the join key `common/llm-plans.nix` declares for this
#     box — a pack name, which is what that table is keyed by — and an `llm/*` rule is emitted only
#     for a box with a row. The guard refuses the other case: a rule whose source yields nothing for
#     this box can only ever answer `ok`, and an agent that can only answer `ok` about a fact is the
#     failure mode this crate exists to catch.
#   * `rules`, `actions` — the design, one fact per row. Each rule names the table that owns the
#     fact, the URL the fact is read from, and the verb it may use. `action = "observe"` is the
#     default; any other value must resolve to an action row, because a rule cannot grant itself a
#     verb.
#   * `ruleUrls` and `urlHosts` — every URL in the table and its host, so the guard can check the
#     host against `common/int-dns.nix` and `common/hosts.nix` rather than against a second list
#     this file made up. The third class of `*.int` name (AGENTS.md rule 24) is the one a name-only
#     comparison misses: a socket name is an `answeredBy` row and never a door row.
{
  hosts,
  records,
  vlans,
  int,
  config,
  endpoints,
  plans,
  health,
  hostname,
}: let
  TABLES = import ../machines/gw/lib/network-tables.nix;

  # The pass's bounds, decided here because a bound the crate invented is a bound nobody decided.
  # `loadFactor` and `memAvailMinPct` are *read* from `common/health-thresholds.nix`, not re-spelled:
  # the page and the alert board must answer the same question with the same number, and a threshold
  # written twice drifts the moment somebody retunes one of them (rule 2).
  severities = ["info" "note" "warn" "error" "critical"];
  tiers = ["observe" "nudge" "wake" "restart" "escalate"];

  # Units the pass may never restart, whatever the action table says: the ones where a restart is not
  # a nudge but an outage with a nice interface. `machines/gw/lease-reader.nix` is this repo's record
  # of what restarting the thing that owns a file does to the page that reads it.
  denyUnits = [
    "dnsmasq.service" # the router answers DNS for the building; a timer cannot decide 3 s of silence is worth it
    "systemd-networkd.service" # restarting the network restarts the route the pass is dialling on
    "ssh.socket" # rules 25 and 32: the hop has two halves, and a restart loses the identity half
    "night-warden.service" # a job that can restart itself is a job that can loop
    "sops-age-key.service" # the key is not a service to bounce, and a unit that cannot start is not a restart away from starting
  ];

  budget = {
    maxLlmCalls = 1;
    maxTokens = 3000;
    promptVersion = "night-warden/1";
    cooldownS = 86400;
    dailyActions = 3;
    maxDays = 14;
    maxActionsPerPass = 2;
  };

  # Every URL is spelled out of a table, never from memory: `hosts.router` and `hosts.<box>` are the
  # two addresses a pass can reach, and the ports belong to the module that owns the service
  # (`machines/gw/network-status.nix` is 8091, `common/exporters.nix` is 9100/9558/9633,
  # `machines/services4/status.nix` is 8088). A port written here is a port that can drift from the
  # module that chose it, which is why the guard checks the *host* and not this file's numbers.
  leaseUrl = "http://${hosts.router}:8091/api/leases";
  serverUrl = "http://${hosts.router}:8091/api/servers";
  nodeUrl = "http://${hosts.${hostname}}:9100/metrics";
  systemdUrl = "http://${hosts.${hostname}}:9558/metrics";
  smartUrl = "http://${hosts.${hostname}}:9633/metrics";
  hubUrl = "https://llm.int.leighhack.org/v1/models";

  # The rule list, minus any rule this box's tables cannot answer. The filter is what makes the
  # `llm/undeclared` row's own `note` true: it is emitted **only** for a box with a plan row, so a
  # box whose menu row was parked on 2026-12-10 (`common/llm-plans.nix`) does not grow a rule that
  # could only ever answer `ok` — which is exactly what `./check-warden-rules.nix`'s `emptySource`
  # check refuses. Before 2026-12-10 the note described an intention and the list was unconditional;
  # services4 losing its row is the first state where the two could disagree.
  rules = builtins.filter (r: r.id != "llm/undeclared" || declaredModels != []) [
    {
      id = "self/passAgeS";
      family = "self";
      subject = hostname;
      source = "this crate's own state file";
      url = "";
      metric = "passAgeS";
      severity = "warn";
      action = "observe";
      gate = false;
      cmp = "lt";
      threshold = "90000";
      note = "the agent's first fact: a pass that has not run is not a pass that found nothing. 25 h, so one missed night is reported once and then read as normal.";
    }
    {
      id = "self/budget";
      family = "self";
      subject = hostname;
      source = "this file's `budget`";
      url = "";
      metric = "llmCalls";
      severity = "note";
      action = "observe";
      gate = false;
      cmp = "lt";
      threshold = "2";
      note = "one call per pass, because the second round is bounded by the same budget as the first.";
    }
    {
      id = "self/actions";
      family = "self";
      subject = hostname;
      source = "this file's `budget`";
      url = "";
      metric = "actions";
      severity = "note";
      action = "observe";
      gate = true;
      cmp = "lt";
      threshold = "3";
      note = "the daily cap is counted against the journal, not against this pass, so two actions yesterday and one tonight is over the cap tonight.";
    }
    {
      id = "clock/hub";
      family = "clock";
      subject = hostname;
      source = "common/llm-endpoints.nix";
      url = hubUrl;
      metric = "latencyMs";
      severity = "warn";
      action = "observe";
      gate = true;
      cmp = "lt";
      threshold = "400";
      note = "the same URL twice; the median of the nights that made it normal is what says whether tonight is what this box is. 400 ms is where a cold load reaches, and the baseline rather than this threshold is what the page shows.";
    }
    {
      id = "dns/services4";
      family = "dns";
      subject = hostname;
      source = "common/hosts.nix";
      url = "";
      metric = "answersFor";
      severity = "warn";
      action = "observe";
      gate = true;
      cmp = "eq";
      threshold = "0";
      note = "the resolver is asked, not the table: what `common/hosts.nix` declares and what the running router answers tonight are two facts, and the two disagreeing is the finding.";
    }
    {
      id = "leases/unpinnedMac";
      family = "leases";
      subject = hostname;
      source = "common/dns-records.nix";
      url = leaseUrl;
      metric = "unpinnedMac";
      severity = "warn";
      action = "observe";
      gate = true;
      cmp = "eq";
      threshold = "0";
      note = "a lease whose MAC the table never declared is reported as itself. A device that took a dynamic lease is not an error; a device the table *names* and that answers on another MAC is.";
    }
    {
      id = "leases/poolPct";
      family = "leases";
      subject = hostname;
      source = "common/dns-records.nix";
      url = leaseUrl;
      metric = "poolPct";
      severity = "info";
      action = "observe";
      gate = true;
      cmp = "lt";
      threshold = "85";
      note = "the fullest pool, reported every night: a pool at 90% is not an incident and is the fact a person wants before it becomes one.";
    }
    {
      id = "ssh/pin";
      family = "ssh";
      subject = hostname;
      source = "common/ssh-known-hosts.nix";
      url = "file:///etc/ssh/ssh_known_hosts";
      metric = "unpinned";
      severity = "error";
      action = "observe";
      gate = false;
      cmp = "eq";
      threshold = "0";
      note = "the one file every ssh on the network reads (rule 25). A host the table declares and the file does not pin is a host whose key will be accepted from anywhere.";
    }
    {
      id = "units/failed";
      family = "units";
      subject = hostname;
      source = "common/exporters.nix";
      url = systemdUrl;
      metric = "node_systemd_unit_state";
      severity = "warn";
      action = "observe";
      gate = true;
      cmp = "eq";
      threshold = "0";
      note = "the systemd exporter's own answer, not a list this file made up. A unit that failed once and is running now still counts, which is why the row is a count and not a verdict.";
    }
    {
      id = "prom/load1";
      family = "prom";
      subject = hostname;
      source = "common/health-thresholds.nix";
      url = nodeUrl;
      metric = "node_load1";
      severity = "info";
      action = "observe";
      gate = true;
      cmp = "lt";
      threshold = "24";
      note = "`loadFactor` (2) times this box's 12 threads, measured at adoption in `machines/services4/README.md`. The exporter's `mode=\"idle\"` lines are the fact the factor applies to; this number is the factor's consequence for *this* box, which is why the row is per box.";
    }
    {
      id = "prom/spare";
      family = "prom";
      subject = hostname;
      source = "common/health-thresholds.nix";
      url = smartUrl;
      metric = "smartctl_device_available_spare";
      severity = "warn";
      action = "observe";
      gate = true;
      cmp = "gt";
      threshold = "10";
      note = "the drive's own number through its own exporter — the fact a build cannot ask and an eval must not (rule 31), and the reason this crate is a timer rather than a check.";
    }
    {
      id = "power/services1";
      family = "power";
      subject = "services1";
      source = "common/hosts.nix";
      url = serverUrl;
      metric = "verdict";
      severity = "warn";
      action = "wake/services1";
      gate = true;
      cmp = "eq";
      threshold = "answered";
      note = "the router's Servers tab word, kept because it is the state a nightly agent is about. `quiet` is the finding; the verb is taken only because the row below names it and the tier is allowed for this run.";
    }
    {
      id = "wake/services1";
      family = "wake";
      subject = "services1";
      source = "common/dns-records.nix";
      url = serverUrl;
      metric = "wakeDeclared";
      severity = "note";
      action = "observe";
      gate = true;
      cmp = "eq";
      threshold = "0";
      note = "the NIC half: a declared wake MAC and a box that has said nothing for 300 s are the same fact read twice, and the second read is what a build cannot do.";
    }
    {
      id = "llm/undeclared";
      family = "llm";
      subject = hostname;
      source = "common/llm-plans.nix";
      url = hubUrl;
      metric = "modelUndeclared";
      severity = "note";
      action = "observe";
      gate = true;
      cmp = "eq";
      threshold = "0";
      note = "the served list against the pack names the plan declares for this box. Emitted only for a box with a plan row: the guard refuses a rule with nothing to compare against, because it could only ever answer `ok`.";
    }
  ];

  actions = [
    {
      id = "wake/services1";
      tier = "wake";
      target = "services1";
      url = "http://${hosts.router}:8091/api/wake/services1";
      unit = "";
      reason = "the row has a wake MAC in common/dns-records.nix and the wake tier is allowed for this run";
    }
    {
      id = "restart/qwen4";
      tier = "restart";
      target = hostname;
      url = "http://${hosts.${hostname}}:8088/api/restart/qwen4.service";
      unit = "qwen4.service";
      reason = "the status dashboard's own verb, on the box that runs it, gated by the same token and the same deny list";
    }
    {
      id = "escalate/hub";
      tier = "escalate";
      target = hostname;
      url = "";
      unit = "";
      reason = "no verb at all: an escalate row is the record that a person is needed, and it is the only tier that cannot reach anything";
    }
  ];

  ruleUrls = builtins.map (r: r.url) rules;

  macs = builtins.listToAttrs (builtins.concatMap (name:
    builtins.map (m: {
      name = m;
      value = name;
    })
    records.${name}.macs) (builtins.attrNames records));

  declaredModels = builtins.filter (r: r.box == hostname) (builtins.map (key: plans.combos.${key}) (builtins.attrNames plans.combos));

  # A URL's host as the guard can check it: an address in `common/hosts.nix`, an `answeredBy` name in
  # `common/int-dns.nix`, or `file` for a fact in a file this box's own module renders. Nothing else
  # may appear, and the guard refuses the alternative rather than trusting this file.
  urlHost = url:
    if url == ""
    then ""
    else if builtins.match "file://.*" url != null
    then "file"
    else let
      rest = builtins.match "https?://([^/]+)" url;
    in
      if rest == null
      then ""
      else builtins.head (builtins.match "([^:]+)" (builtins.head rest));

  urlHosts = builtins.map urlHost ruleUrls;

  # The wake rows: the physical NIC only, from `records.<name>.wake`. A row with no `wake` is not a
  # wake row. `dest` is the broadcast address of the network the box sits on, which is what
  # `crates/network-status/src/wake.rs` sends to — not an address this file chooses.
  wake = builtins.filter (r: r.wake or "" != "") (builtins.map (name: {
    inherit name;
    mac = records.${name}.wake;
    dest = "broadcast";
    declaredBy = "common/dns-records.nix";
  }) (builtins.attrNames records));
in {
  inherit hostname severities tiers denyUnits budget rules actions wake ruleUrls urlHosts declaredModels;
  zone = config.LOCAL_DOMAIN;
  networks = TABLES.localPrefixes vlans;
  hosts = hosts;
  macs = macs;
  int = int;
  llm = {
    inherit (endpoints) agentOrder;
    bases = builtins.listToAttrs (builtins.map (id: {
        name = id;
        value = endpoints.endpoints.${id}.baseUrl;
      })
      endpoints.agentOrder);
  };
  health = health;
}
