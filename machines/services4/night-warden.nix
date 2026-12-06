# MODULE — NixOS module; in a machine's module list, never read as data.
#
# `services.night-warden`: run `crates/night-warden` on this box — the flake's network tables as a
# rule table, asked of the live network once a night, with the findings, the actions the table
# allowed, and the narrative a model wrote about them, on a page.
#
# ## Why this box
#
# `services4` (10.3.1.23, `common/hosts.nix`): 12 Haswell-E threads, 24 GiB, 414 GiB of NVMe, no GPU
# worth driving, and — as of `machines/services4/default.nix` — the fleet's measuring floor and the
# census. Every other box carries a role a nightly pass could disturb: `gw` answers DNS for the
# building and rule 22 refuses a build there, services1 is the door, `aibox` compiles for the fleet,
# `monster1` runs the print servers, and `services2`/`services3` hold the inference cards this pass
# would be dialling. A pass is ~15 reads and one model call and finishes in a second or two, which is
# nothing to a switched network and nothing to this box; what it is to this box is a job.
#
# `docs/services.md` owns which box does what; `crates/night-warden/README.md` owns what the pass does,
# in what order, and what a state word does not mean.
#
# ## The two units, and why they are separate
#
# `night-warden-pass` is a oneshot on a timer; `night-warden` is the page. Same crate, same state
# directory, almost nothing else shared — the shape `docs/llm-hub.md` records for `strata`/`llm-hub`,
# taken because the two fail differently:
#
#   * The pass is the only unit that dials. It carries `TimeoutStartSec` and **no `Restart=`**: a
#     oneshot that failed is a failed unit, and `journalctl -u night-warden-pass` is the record of it.
#     A restart loop on a nightly job hides the one night that mattered, and the pass's own
#     `self/passAgeS` rule exists to say "the timer did not run", which a restart loop would erase.
#   * The page is `Restart=always` because it is the thing a person opens *during* the incident, and it
#     opens no sockets: every panel is a file (`crates/night-warden/src/serve.rs`), so a pass in
#     progress or a pass that died cannot take it with it.
#
# ## The timer, and why it is `Persistent`
#
# `OnCalendar` at a fixed wall-clock time rather than `OnUnitActiveSec`: the pass is a *night*, not a
# sample. The census's probe uses `OnUnitActiveSec` with `Persistent = false` because a missed probe is
# one missing sample; a missed night is a hole in the baseline the next pass is compared against, so a
# timer that can catch up should catch up and say which day the measurement is about.
# `RandomizedDelaySec` is left at zero: the pass is nothing to a switched network, and a jitter that
# exists only to spread load is a fact about a fleet that does not have that load.
#
# The hour is 03:17 — deliberately not a round number, because a job at 03:00 is a job everybody
# assumes ran.
#
# ## What the pass may touch
#
# Both units are `ProtectSystem=strict`, `ProtectHome=true`, `CapabilityBoundingSet=""`,
# `IPAddressDeny=any`, and no `DynamicUser`: the account is named so that `/var/lib/night-warden` keeps
# its owner across a reboot (`machines/gw/conntrack-reader.nix` is this repo's record of what an
# assumed uid costs).
#
# `IPAddressAllow=` restates `localPrefixes`, the same list `common/census-rows.nix` gives the census and
# `machines/gw/network-status.nix` reads, so the kernel enforces what `crates/night-warden/src/ask.rs`
# already refuses to dial, and `common/check-warden-rules.nix` refuses a rule URL outside it at
# evaluation. Two answers to one question (rule 31's argument reversed): if the prefix list is wrong,
# both halves are wrong together, and only the eval-time guard on `common/vlans.nix` can say which.
#
# Loopback is granted to the page only, for the reason recorded in `machines/services4/census.nix`:
# `IPAddressAllow=` filters a unit's sockets in both directions, so a page that allows only the VLAN
# prefixes answers a remote scrape and not a `curl` from its own box. The pass keeps the narrower set,
# so nothing on a timer can reach the page — the pass must not be its own evidence.
#
# `RestrictAddressFamilies` is not narrower than INET+INET6+UNIX: the pass dials both families and the
# page listens on both. `MemoryDenyWriteExecute` is deliberately **not** set: the pass runs `curl` for
# the model call, and a flag that breaks a subprocess turns every `clock/*` and `llm/*` row red — a
# finding about the unit, not the network.
#
# ## The token, and why it is read at start-up
#
# The pass posts to verbs that already exist: `network-status`'s `POST /api/wake/<name>` and the status
# dashboard's `POST /api/restart/<unit>`. Both gate on `status_dashboard_lan_token`, so the pass uses the
# same credential as the rest of the network — one thing to rotate, and no second key added to
# `secrets/secrets.yaml`, which would dirty and restart every unit that embeds one (every key in that
# file is decrypted by its own `runCommand` over the whole file).
#
# It is granted to this account by **group**, not by a build-time `sopsSecretText`: the value is needed
# to *send* it, and what `sopsSecretText` returns is a world-readable store path on every box that
# builds. The crate reads it once at start-up and never prints it
# (`crates/night-warden/src/args.rs::read_token`). The group has exactly one member on purpose, which is
# `machines/gw/lease-reader.nix`'s reasoning: a group here is an answer to "who may see this".
#
# ## The rule table
#
# `common/night-warden-rules.nix` is the helper that translates the tables; this file only chooses the
# inputs and renders. Nothing here re-derives a MAC, an address, a vhost, a port or a tier: those are
# the tables' facts, and `common/check-warden-rules.nix` refuses the shapes that would make a verdict
# impossible at evaluation time, so a broken build is not an unreachable page.
#
# One store path whose contents are the tables: changing a reservation, a rule or a tier changes the
# path, so the timer's next pass rebuilds nothing and simply asks against new bytes. Every consumer
# reads it through `/etc/night-warden/rows.json` rather than the store path — the way every
# flake-rendered table on this network is consumed (`machines/gw/dns.nix` starts dnsmasq with
# `/etc/dnsmasq.d/…` files rendered the same way) — so `readlink -f /etc/night-warden/rows.json` is the
# provenance a verdict rests on, and the page's `source` column names the table a fact came from.
#
# The key names are `crates/night-warden/src/rules.rs::load`'s, not this file's, because the loader is
# the consumer: `order` and `bases` are flat, `roots` is emitted empty because the loader reads it and
# nothing in this crate uses it. `version` is `ROWS_VERSION`.
#
# The rendered file is 0444 and holds no secret: it names URLs, tiers, severities and the deny list. A
# person on the VLAN can see which endpoints the network serves; what this box must never print is the
# credential (rule 13), and it prints none.
{
  config,
  lib,
  pkgs,
  CRANE,
  ...
}: let
  cfg = config.services.night-warden;

  HOSTS = import ../../common/hosts.nix;
  RECORDS = import ../../common/dns-records.nix;
  VLANS = import ../../common/vlans.nix;
  INT = import ../../common/int-dns.nix;
  CONFIG = import ../../common/config.nix;
  ENDPOINTS = import ../../common/llm-endpoints.nix;
  PLANS = import ../../common/llm-plans.nix;
  HEALTH = import ../../common/health-thresholds.nix;

  # `sharedCrates` is transitive and hand-maintained (`docs/building-rust-code.md` owns the two traps).
  # This is every path dependency `crates/night-warden/Cargo.toml` names, and there are no external
  # crates, which is what keeps the workspace lock as census left it.
  nightWarden = CRANE.crate {
    pname = "night-warden";
    version = "0.1.0";
    member = "night-warden";
    sharedCrates = ["ctime" "http" "json" "llm" "mcp" "service" "web"];
  };

  rows = import ../../common/night-warden-rules.nix {
    hosts = HOSTS;
    records = RECORDS;
    vlans = VLANS;
    int = INT;
    config = CONFIG;
    endpoints = ENDPOINTS;
    plans = PLANS;
    health = HEALTH;
    hostname = config.networking.hostName;
  };

  rowsFile = pkgs.writeText "night-warden-rows.json" (builtins.toJSON {
    version = 1;
    inherit (rows) hostname zone networks hosts macs declaredModels severities tiers denyUnits budget wake rules actions;
    order = rows.llm.agentOrder;
    bases = rows.llm.bases;
    roots = {};
  });
  rowsPath = "/etc/night-warden/rows.json";

  stateDir = "/var/lib/night-warden";
  tokenPath = "/run/secrets/status_dashboard_lan_token";

  sharedServiceConfig = {
    User = "night-warden";
    Group = "night-warden";
    # `state.json` and `progress.json` land in the root, but the pass appends into `history/`,
    # `journal/` and `reports/` (`store::append_line`/`write_report` open with
    # `OpenOptions::create`, which creates the file but *not* its parent). `ProtectSystem=strict`
    # makes `/var/lib/night-warden` the only writable path, so systemd has to provision the three
    # subdirectories — with the unit's owner — or the first nightly pass fails on `ENOENT`.
    StateDirectory = "night-warden night-warden/history night-warden/journal night-warden/reports";
    ProtectSystem = "strict";
    ProtectHome = true;
    ProtectKernelTunables = true;
    ProtectKernelModules = true;
    ProtectControlGroups = true;
    PrivateTmp = true;
    PrivateDevices = true;
    NoNewPrivileges = true;
    CapabilityBoundingSet = "";
    RestrictAddressFamilies = ["AF_INET" "AF_INET6" "AF_UNIX"];
    RestrictSUIDSGID = true;
    LockPersonality = true;
    UMask = "0027";
    # The pass gets the prefixes only, so it cannot reach the page. The serving unit adds loopback,
    # below, for the reason in `machines/services4/census.nix`.
    IPAddressAllow = rows.networks;
  };

  # One argument per list item, joined the way `common/status-dashboard.nix` joins them: a multi-line
  # string in `''…''` carries its indentation inside an argv element, which is rule 10's failure mode
  # one layer down.
  #
  # `--allow-tiers` is passed only when it is not empty, because an empty flag means "the table's list"
  # and passing `--allow-tiers ""` would be the same answer by a different route — and the two read
  # differently on the page.
  commonArgs =
    [
      "--rows"
      rowsPath
      "--state"
      "${stateDir}/state.json"
      "--history"
      "${stateDir}/history"
      "--journal"
      "${stateDir}/journal"
      "--reports"
      "${stateDir}/reports"
      "--progress"
      "${stateDir}/progress.json"
      "--token-file"
      tokenPath
      "--max-days"
      (toString cfg.maxDays)
      "--max-llm-calls"
      (toString cfg.maxLlmCalls)
      "--max-tokens"
      (toString cfg.maxTokens)
      "--http-timeout"
      (toString cfg.httpTimeoutS)
      "--llm-timeout"
      (toString cfg.llmTimeoutS)
    ]
    ++ lib.optionals (cfg.allowTiers != []) ["--allow-tiers" (builtins.concatStringsSep "," cfg.allowTiers)]
    ++ lib.optionals cfg.dryRun ["--dry-run"];

  execLine = mode: builtins.concatStringsSep " " (["${cfg.package}/bin/night-warden"] ++ mode ++ commonArgs);
in {
  options.services.night-warden = {
    enable =
      lib.mkEnableOption ''
        night-warden: the flake's network tables as a rule table, asked of the live network once a
        night, with the findings, the actions the table allowed and the narrative a model wrote about
        them, on a page
      ''
      // {
        # Enabled by the module's import, like `machines/services4/census.nix` and
        # `machines/services4/status.nix`: this box is the agent's host, so `default.nix` importing
        # this module *is* the decision to run it. A module in the import list with nothing setting
        # the flag is inert, not off (AGENTS rule 22) — the units render only under `cfg.enable`, so
        # an unset default leaves `night-warden.service` `not-found` on a box the flake says hosts it.
        default = true;
      };

    bind = lib.mkOption {
      type = lib.types.str;
      default = "0.0.0.0";
      description = ''
        The page's bind address. `0.0.0.0` is the fleet's default (`common/status-dashboard.nix`,
        `machines/services4/status.nix`): the point of the page is that a person on any VLAN can open
        it, and it states facts about *other* boxes. There is no host firewall on these boxes
        (`common/base.nix` enables none; the router is the firewall), so this is the whole exposure
        statement. A `127.0.0.1` default would be a page that answers a health check and nothing
        else, and `crates/night-warden/src/args.rs` keeps the same default so the flag and the module
        cannot disagree.
      '';
    };

    port = lib.mkOption {
      type = lib.types.port;
      default = 8094;
      description = ''
        The page's port — the next free number in the band this network already uses: 8086
        network-status, 8087 census, 8088 status dashboard, 8089 monitor, 8091 the router's lease and
        server API, 8092 `cups-web`, 8093 this box's inference engine, 8095-8097 the apps. A port
        written here is a port that can drift from the module that chose it, which is why the rule
        table's URLs are spelled from `common/hosts.nix` and this number is the only one here.
      '';
    };

    onCalendar = lib.mkOption {
      type = lib.types.str;
      default = "*-*-* 03:17:00";
      description = ''
        The nightly pass. A fixed wall-clock time rather than `OnUnitActiveSec`, because the pass is a
        night and not a sample; `Persistent` is on, so a box that was down at 03:17 runs the pass when
        it comes back, and the journal names the day the measurement is about.
      '';
    };

    allowTiers = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = ["observe"];
      description = ''
        Tiers this run may use. It **narrows** the table's list and cannot widen it
        (`crates/night-warden/src/args.rs::allowed_tiers`), so a tier named here that the table never
        declared narrows to nothing — which is an answer, not an error. Starting at `observe` alone is
        the decision: the pass reports, verifies and records, and reaches nothing, until a tier is
        added on purpose. `wake` and `restart` are the tiers that can change a box, and every row
        naming one still has to clear the deny list, the caps and the verification read.
      '';
    };

    dryRun = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        Record every action, perform none. Not a bypass: a dry run still refuses what the table or the
        tier refuses, which is what makes `--dry-run` the same answer as `just warden-plan` and a run.
      '';
    };

    maxDays = lib.mkOption {
      type = lib.types.int;
      default = 14;
      description = ''
        Whole day files kept before pruning. The baseline is the median of these, so 14 is the window a
        single bad night cannot move (`crates/night-warden/src/drift.rs`); pruning is by the name's UTC
        date — never a partial day, never a file it cannot parse as one.
      '';
    };

    maxLlmCalls = lib.mkOption {
      type = lib.types.int;
      default = 1;
      description = ''
        Model calls per pass. One, so the second round is bounded: ask once, then do what the table
        allows. A loop that runs until a model is happy is an outage with a nice interface.
      '';
    };

    maxTokens = lib.mkOption {
      type = lib.types.int;
      default = 3000;
      description = "The request's `max_tokens`, and the number the prompt tells the model it has.";
    };

    httpTimeoutS = lib.mkOption {
      type = lib.types.int;
      default = 3;
      description = ''
        Per read. `common_http`'s own default is 2 s and every source here answers in milliseconds on
        the LAN; 3 is headroom for the exporter bodies (174-258 KB), not for a slow answer, so a read
        that takes this long is already the finding.
      '';
    };

    llmTimeoutS = lib.mkOption {
      type = lib.types.int;
      default = 15;
      description = "The model call's bound, measured for a CPU card (`docs/llm-hub.md`).";
    };

    package = lib.mkOption {
      type = lib.types.package;
      default = nightWarden;
      description = "The `night-warden` package to run (`CRANE.crate` over `crates/night-warden`).";
    };
  };

  config = lib.mkIf cfg.enable {
    environment.etc."night-warden/rows.json".source = rowsFile;
    environment.systemPackages = [cfg.package];

    # The credential is granted by group. `common/sops.nix` declares `status_dashboard_lan_token` for
    # the whole fleet, so nothing is added to `secrets.yaml` here. This is a machine-local override of
    # the group, not of the secret.
    #
    # It is not `sopsSecretText`: that returns a store path, and a token in a store path is a token on
    # a world-readable path on every box that builds it. The pass needs the value to send it, not to
    # bake it into its own unit.
    sops.secrets.status_dashboard_lan_token.group = "night-warden";

    users.users.night-warden = {
      isSystemUser = true;
      group = "night-warden";
    };
    users.groups.night-warden = {};

    systemd.services.night-warden-pass = {
      description = "night-warden — one nightly pass: ask, judge, act where the table allows, verify, record";
      after = ["network-online.target"];
      wants = ["network-online.target"];
      # Rule 10: read the rendered unit. A `PATH` a service sees is not a login shell's, and `curl` is
      # the only tool this crate runs — through `common_llm::post`, whose flag set lives in
      # `crates/common-rs/llm`. The TLS trust store comes from the system, not from this list.
      #
      # No `ssh` here even though there is an `ssh` rule family: `ask.rs` reads the rendered pin file
      # (`file:///etc/ssh/ssh_known_hosts`), it does not `ssh-keyscan`. Nothing here runs a command that
      # could write to another box.
      path = [pkgs.curl];
      serviceConfig =
        sharedServiceConfig
        // {
          Type = "oneshot";
          ExecStart = execLine ["--pass"];
          # Rule 11: a hung `curl` should be the answer rather than a timeout. Every read in `ask.rs` is
          # bounded by `--http-timeout`/`--llm-timeout`, so a pass that outlives this ignored its own
          # bounds, and it is killed rather than stacking behind the next night.
          #
          # No `Restart=`: a failed oneshot is the record. `systemd-analyze verify` reads a restart loop
          # on a oneshot as a unit trying to hide something, and on a nightly job it would hide exactly the
          # night a person wants to read.
          #
          # No `startAt` and no `restartTriggers`: a store-path change is picked up by the next firing,
          # which is the whole point of a file whose path *is* the tables.
          TimeoutStartSec = 300;
        };
    };

    systemd.timers.night-warden-pass = {
      description = "night-warden nightly pass";
      wantedBy = ["timers.target"];
      timerConfig = {
        # 90 s after boot, so the first pass lands after the box has a route and a resolv.conf, and
        # after the router has had a chance to answer at all.
        #
        # `AccuracySec` is left at systemd's default on purpose: a nightly pass is not a sample, and a
        # timer that fires precisely is a timer that cannot coalesce with the others on the box.
        OnBootSec = "90s";
        OnCalendar = cfg.onCalendar;
        Persistent = true;
      };
    };

    systemd.services.night-warden = {
      description = "night-warden page, JSON APIs and /metrics — what the pass is doing, did and suggested";
      wants = ["night-warden-pass.timer"];
      after = ["night-warden-pass.timer"];
      partOf = ["night-warden-pass.timer"];
      wantedBy = ["multi-user.target"];
      serviceConfig =
        sharedServiceConfig
        // {
          Type = "simple";
          ExecStart = execLine ["--serve" "--bind" cfg.bind "--port" (toString cfg.port)];
          Restart = "always";
          RestartSec = 5;
          # Loopback for the page only, for the reason recorded in `machines/services4/census.nix`.
          #
          # `/metrics` is scraped by services1's Prometheus
          # (`machines/services1/services/observability.nix` carries the scrape rows), which dials from
          # another box — from a permitted prefix — so this unit is guarded the same way the census's
          # page is. Add the scrape row when the first pass runs; a metrics endpoint nothing scrapes is
          # the same as no metrics endpoint, and this file does not pretend otherwise.
          IPAddressAllow = rows.networks ++ ["127.0.0.0/8" "::1/128"];
        };
    };
  };
}
