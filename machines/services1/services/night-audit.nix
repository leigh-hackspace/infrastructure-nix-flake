# MODULE — NixOS module; in a machine's module list, never read as data.
#
# `services.night-audit`: run `crates/night-audit` on this box — the facts a query cannot answer,
# asked once a night, with the state word, the provenance and the narrative a model wrote about them
# on a page.
#
# ## Why this box
#
# `services1` (10.3.1.20, `common/hosts.nix`): the door and the scrape target. Prometheus and Grafana
# live here (`machines/services1/services/observability.nix`), the exporters run on every box, and the
# rows in `common/night-audit-questions.nix` are read through this box's own address from
# `common/hosts.nix` rather than through loopback — so the pass measures the box the way another box
# would measure it, and a page that answers a scrape from another box needs the same prefixes the pass
# is allowed to dial.
#
# `docs/services.md` owns which box does what; `crates/night-audit/README.md` owns what the pass does,
# in what order, and what a state word does not mean.
#
# ## The two units, and why they are separate
#
# Same shape as `machines/services4/night-warden.nix`, taken because the two fail differently:
#
#   * `night-audit-pass` is a oneshot on a timer. It is the only unit that dials. It carries
#     `TimeoutStartSec` and **no `Restart=`**: a oneshot that failed is a failed unit and
#     `journalctl -u night-audit-pass` is the record of it. A restart loop on a nightly job hides the
#     one night that mattered — and the table's `self/passAgeS` row exists to say "the timer did not
#     run", which a restart loop would erase.
#   * `night-audit` is the page, `Restart=always`, because it is the thing a person opens during the
#     incident and it opens no sockets: every panel is a file (`crates/night-audit/src/serve.rs`), so a
#     pass in progress or a pass that died cannot take it with it.
#
# ## The timer
#
# A fixed wall-clock time, `Persistent`, and deliberately not a round number: a job at 03:00 is a job
# everybody assumes ran. 03:19 is two minutes after the warden's 03:17 so the two passes do not
# overlap in `journalctl`, and `RandomizedDelaySec` is left at zero because the pass is a few reads and
# one model call — a jitter that exists only to spread load is a fact about a fleet that does not have
# that load. A missed night is a hole in the baseline the next pass is compared against, so a timer that
# can catch up should catch up and say which day the measurement is about.
#
# ## What the pass may touch
#
# `ProtectSystem=strict`, `ProtectHome=true`, `CapabilityBoundingSet=""`, `IPAddressDeny=any`, no
# `DynamicUser`: the account is named so `/var/lib/night-audit` keeps its owner across a reboot
# (`machines/gw/conntrack-reader.nix` is this repo's record of what an assumed uid costs, and rule 28 is
# why a root-owned file a service reads is its own module).
#
# `IPAddressAllow=` restates `localPrefixes` — the same list `common/census-rows.nix` gives the census
# and `machines/gw/network-status.nix` reads — so the kernel enforces what
# `crates/night-audit/src/evidence.rs` already refuses to dial, and `common/check-audit-questions.nix`
# refuses a row URL outside it at evaluation. Loopback is granted to the page only
# (`machines/services4/census.nix`): `IPAddressAllow=` filters a unit's sockets in both directions, so a
# page that allows only the VLAN prefixes answers a remote scrape and not a `curl` from its own box. The
# pass keeps the narrower set: nothing on a timer may reach the page, because the pass must not be its
# own evidence.
#
# `MemoryDenyWriteExecute` is deliberately **not** set: the pass runs `curl` for the model call, and a
# flag that breaks a subprocess turns every row red — a finding about the unit, not the network.
#
# ## There is no action half, and this file is where that is enforced
#
# No `POST` route, no tier, no deny list, no verb: the crate has no action table and the guard refuses a
# table that pretends to have one. A proposal a model wrote is recorded on the page whether or not
# anyone would have allowed it, because there is nothing to allow it in. A page that could act would be
# a second gate, and the only gate here is the one the flake wrote.
#
# ## The token
#
# Granted by **group**, not by a build-time `sopsSecretText`: the value is needed to *send* it, and what
# `sopsSecretText` returns is a world-readable store path on every box that builds. The crate reads it
# once at start-up and never prints it (rule 13). It is `status_dashboard_lan_token`, the same
# credential as the rest of the network — one thing to rotate, and no second key added to
# `secrets/secrets.yaml`, where every key is decrypted by its own `runCommand` over the whole file and
# adding one dirties and restarts every unit that embeds it. The group has exactly one member on
# purpose (`machines/gw/lease-reader.nix`): a group here is an answer to "who may see this".
#
# ## The rendered document
#
# `common/night-audit-questions.nix` is the helper that translates the tables; this file only chooses
# the inputs and renders. Nothing here re-derives an address, a port, a threshold, a severity or a pin
# count: the pin row's expectation is the pin table's own size, and `common/check-audit-questions.nix`
# refuses the row that spells a number instead.
#
# One store path whose contents are the tables: changing a row changes the path, so the timer's next
# pass rebuilds nothing and asks against new bytes. The box reads it through
# `/etc/night-audit/config.json` rather than the store path — the way every flake-rendered table here is
# consumed — so `readlink -f /etc/night-audit/config.json` is the provenance a verdict rests on, and the
# page's `source` column names the row a fact came from.
#
# The rendered file is 0444 and holds no secret: it names rows, URLs, thresholds and severities. A person
# on the VLAN can see which facts the network is asked about nightly; what this box must never print is
# the credential, and it prints none.
{
  config,
  lib,
  pkgs,
  CRANE,
  ...
}: let
  cfg = config.services.night-audit;

  HOSTS = import ../../../common/hosts.nix;
  VLANS = import ../../../common/vlans.nix;
  ENDPOINTS = import ../../../common/llm-endpoints.nix;
  SSH_KEYS = import ../../../common/ssh-known-hosts.nix;

  # Every path dependency `crates/night-audit/Cargo.toml` names, and there are no external crates.
  # `sharedCrates` is transitive and hand-maintained (`docs/building-rust-code.md` owns the two traps):
  # this list is the crate's dependency graph, not a guess at it.
  nightAudit = CRANE.crate {
    pname = "night-audit";
    version = "0.1.0";
    member = "night-audit";
    sharedCrates = ["ctime" "http" "json" "llm" "prom" "service" "web"];
  };

  rows = import ../../../common/night-audit-questions.nix {
    hosts = HOSTS;
    vlans = VLANS;
    endpoints = ENDPOINTS;
    plans = import ../../../common/llm-plans.nix;
    sshKeys = SSH_KEYS;
    hostname = config.networking.hostName;
  };

  # The rendered document is a hand-listed field set, so a new helper field is invisible here until
  # it is named — which is how `model` reached the box as `""` on 2026-12-13 while `just audit-plan`
  # (which prints the helper's attrset, not this file) showed the key correctly. The pass then took
  # the empty-key branch and narrated nothing, and the change gate would have reported a narrative
  # that never happened as "nothing moved". `./../../common/check-audit-questions.nix` now asserts
  # the two surfaces agree, because the helper and the renderer are one fact in two places.
  questionsFile = pkgs.writeText "night-audit-config.json" (builtins.toJSON {
    version = 1;
    hostname = rows.hostname;
    agentOrder = rows.agentOrder;
    bases = rows.bases;
    model = rows.model;
    questions = rows.questions;
    budget = rows.budget;
  });
  questionsPath = "/etc/night-audit/config.json";

  stateDir = "/var/lib/night-audit";
  tokenPath = "/run/secrets/status_dashboard_lan_token";

  sharedServiceConfig = {
    User = "night-audit";
    Group = "night-audit";
    # `state.json` and `progress.json` land in the root, but the pass appends into `history/`,
    # `journal/` and `reports/` (`store::append_line` and `write_report` open with
    # `OpenOptions::create`, which creates the file but not its parent), and `ProtectSystem=strict`
    # makes the state directory the only writable path. So systemd has to provision the three
    # subdirectories with the unit's owner, or the first nightly pass fails on `ENOENT`.
    StateDirectory = "night-audit night-audit/history night-audit/journal night-audit/reports";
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
    # below, for the reason recorded in `machines/services4/census.nix`.
    IPAddressAllow = rows.networks;
  };

  # One argument per list item, joined the way `common/status-dashboard.nix` joins them: a multi-line
  # string in `''…''` carries its indentation inside an argv element, which is rule 10's failure mode one
  # layer down. The bounds the module declares are passed, not left to the crate's defaults, so the
  # ExecStart line and the document cannot disagree about what a pass is allowed to do.
  commonArgs =
    [
      "--config"
      questionsPath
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
    ++ lib.optionals cfg.noLlm ["--no-llm"];

  execLine = mode: builtins.concatStringsSep " " (["${cfg.package}/bin/night-audit"] ++ mode ++ commonArgs);
in {
  options.services.night-audit = {
    enable =
      lib.mkEnableOption ''
        night-audit: the facts a query cannot answer, asked of this box once a night, with the state word,
        the provenance and the narrative a model wrote about them, on a page
      ''
      // {
        # Enabled by the module's import, like `machines/services4/census.nix`: this box is the
        # investigator's host, so `default.nix` importing this module *is* the decision to run it. A module
        # in the import list with nothing setting the flag is inert, not off (rule 22).
        default = true;
      };

    bind = lib.mkOption {
      type = lib.types.str;
      default = "0.0.0.0";
      description = ''
        The page's bind address, the fleet's default. The point of the page is that a person on any VLAN
        can open it, and it states facts about *other* boxes as well as this one. There is no host
        firewall on these boxes (`common/base.nix` enables none; the router is the firewall), so this is
        the whole exposure statement. A `127.0.0.1` default would be a page that answers a health check
        and nothing else, and `crates/night-audit/src/args.rs` keeps the same default so the flag and the
        module cannot disagree.
      '';
    };

    port = lib.mkOption {
      type = lib.types.port;
      default = 8099;
      description = ''
        The page's port — the next free number in the band this network already uses (8086 network-status,
        8087 census, 8088 status dashboard, 8089 monitor, 8091 the router's API, 8092 `cups-web`, 8093 the
        inference engine, 8094 the warden's page, 8095-8097 the apps). A port written here is a port that
        can drift from the module that chose it, which is why the rows' URLs are spelled from
        `common/hosts.nix` and this number is the only one here.
      '';
    };

    onCalendar = lib.mkOption {
      type = lib.types.str;
      default = "*-*-* 03:19:00";
      description = ''
        The nightly pass. A fixed wall-clock time rather than `OnUnitActiveSec`, because a pass is a night
        and not a sample; `Persistent` is on, so a box that was down at 03:19 runs the pass when it comes
        back, and the journal names the day the measurement is about.
      '';
    };

    noLlm = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        The deterministic half only: gather, judge, record, and say nothing a model invented. Not a
        bypass of the change gate — it *is* the gate's other half, and the page labels the summary
        `no model` so a reader can tell which claim they are reading. Useful on a box whose route order
        points at a card this pass would be dialling.
      '';
    };

    maxDays = lib.mkOption {
      type = lib.types.int;
      default = 14;
      description = ''
        Whole day files kept before pruning. The baseline is the median of these, so 14 is the window a
        single bad night cannot move; pruning is by the name's UTC date — never a partial day, never a
        file it cannot parse as one.
      '';
    };

    maxLlmCalls = lib.mkOption {
      type = lib.types.int;
      default = 1;
      description = ''
        Model calls per pass, and the number `say::should_call` checks *before* dialling. One, so the pass
        is "gather once, then say what the evidence says" rather than "ask until the model is happy". A
        cap that is never read is a cap that exists only in the document, which is why the crate reads it.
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
        Per read. `common_http`'s own default is 2 s and every exporter here answers in milliseconds on
        the LAN; 3 is headroom for the bodies (174-258 KB), not for a slow answer, so a read that takes
        this long is already the finding.
      '';
    };

    llmTimeoutS = lib.mkOption {
      type = lib.types.int;
      default = 15;
      description = "The model call's bound, measured for a CPU card (`docs/llm-hub.md`).";
    };

    package = lib.mkOption {
      type = lib.types.package;
      default = nightAudit;
      description = "The `night-audit` package to run (`CRANE.crate` over `crates/night-audit`).";
    };
  };

  config = lib.mkIf cfg.enable {
    environment.etc."night-audit/config.json".source = questionsFile;
    environment.systemPackages = [cfg.package];

    # A machine-local override of the *group*, not of the secret: the same credential the rest of the
    # network uses, granted to exactly one group on purpose.
    sops.secrets.status_dashboard_lan_token.group = "night-audit";

    users.users.night-audit = {
      isSystemUser = true;
      group = "night-audit";
    };
    users.groups.night-audit = {};

    systemd.services.night-audit-pass = {
      description = "night-audit — one nightly pass: read the evidence, judge it against the nights before tonight, narrate, record";
      after = ["network-online.target"];
      wants = ["network-online.target"];
      # Rule 10: read the rendered unit. `curl` is the only tool this crate runs, and only for the model
      # call through `common_llm`; the evidence half is `common_http` in-process. The TLS trust store
      # comes from the system, not from this list. No `ssh`: the pin row reads the rendered file
      # (`file:///etc/ssh/ssh_known_hosts`), it does not `ssh-keyscan`, and nothing here can write to
      # another box.
      path = [pkgs.curl];
      serviceConfig =
        sharedServiceConfig
        // {
          Type = "oneshot";
          ExecStart = execLine ["--pass"];
          # Rule 11: a hung `curl` should be the answer rather than a timeout. Every read is bounded by
          # `--http-timeout`/`--llm-timeout`, so a pass that outlives this ignored its own bounds, and it is
          # killed rather than stacking behind the next night.
          #
          # No `Restart=`: a failed oneshot is the record. And no `startAt`: a store-path change is picked
          # up by the next firing, which is the whole point of a file whose path *is* the tables.
          TimeoutStartSec = 300;
        };
    };

    systemd.timers.night-audit-pass = {
      description = "night-audit nightly pass";
      wantedBy = ["timers.target"];
      timerConfig = {
        # 120 s after boot, past the warden's 90 s: the first pass lands after the box has a route, a
        # resolv.conf and a chance to have answered at all.
        OnBootSec = "120s";
        OnCalendar = cfg.onCalendar;
        Persistent = true;
      };
    };

    systemd.services.night-audit = {
      description = "night-audit page, JSON APIs and /health — what the pass saw, what it said, and which night it said it about";
      wants = ["night-audit-pass.timer"];
      after = ["night-audit-pass.timer"];
      partOf = ["night-audit-pass.timer"];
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
          # `/health` is not scraped yet: `machines/services1/services/observability.nix` has no row for
          # `:8099`, and a health endpoint nothing scrapes is the same as no health endpoint. Add the scrape
          # row when the first pass has produced numbers worth scraping — this file does not pretend the row
          # exists.
          IPAddressAllow = rows.networks ++ ["127.0.0.0/8" "::1/128"];
        };
    };
  };
}
