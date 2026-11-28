# llm-hub: the inference inventory, on `llm.int.leighhack.org` (source in
# `../../../crates/llm-hub`; the reasoning and the measured receipts in
# `../../../docs/llm-hub.md`).
#
# One page that answers "what models do we have, and what is the largest context each
# one takes?" — with **every number asked, not written down**. The flake supplies only
# where to ask (`common/llm-hub-endpoints.nix`: an id, a display name, one line of
# provenance, a URL). The model ids, context windows and modalities come out of each
# engine's own `/v1/models` and `/props`, through the same reader `pi-agent-sync` uses
# (`crates/common-rs/llm`) — AGENTS.md rule 2 for the parser, rule 31 for the facts. A
# hand-copied list of models existed here once, under pi's name, and every class of it
# had already drifted (`docs/pi-agent-models.md`); this module is that mistake made
# structurally impossible for a second consumer of the same answers.
#
# ## Two units, because the two jobs fail differently
#
# * `llm-hub-probe.service` (+ `.timer`) asks every endpoint every
#   `infra.llmHub.probeInterval` (5 min), writes `/var/lib/llm-hub/state.json`
#   atomically, prints one line, and **exits 0 with dead endpoints**. A non-zero exit
#   from a timer is a failed unit whose only effect is to bury the sentence naming which
#   engine is down.
# * `llm-hub.service` answers `GET /` (the page) and `GET /state` (the same facts as
#   JSON), and reads that file per request. No shared memory between the two, so
#   nothing to desynchronise — and a probe pass wedged on a dead engine cannot take the
#   page with it, which is the moment someone is most likely to be looking at it.
#
# The page therefore never re-asks on demand: it renders the last pass and *says how old
# every part of it is*. That is the difference between a status page and a hand-written
# config — the numbers are current as of a stated instant, and the instant is on the
# page (`askedUnix`, `keptSinceUnix` in the state file; "asked 4 min", "models below are
# from 20 min" on the HTML).
#
# ## The static account, and why not `DynamicUser`
#
# Both units run as `llm-hub`, one system account, because they share one file: the
# prober writes `/var/lib/llm-hub/state.json` and the server reads it. Two
# `DynamicUser` units are two uids, so either the page reads nothing or the directory's
# ownership flaps between starts — and a page that reads nothing renders "no model
# reported", which is exactly the false statement this crate goes out of its way not to
# make. The rule is the one `machines/gw/network-status.nix` and `./conntrack-reader.nix`
# split between them: a `DynamicUser` is fine when a unit owns its own files; a shared
# path needs a named account.
#
# ## Nothing here listens beyond loopback, and holds no credential
#
# The bind is checked in two places: an assertion below (a wrong bind is a build
# failure, not a unit that exits 2 on start), and the binary's own refusal, which
# `is_loopback()` decides by parsing an address rather than matching a prefix
# (`crates/common-rs/service`, so `127.example.com` is refused). The reason is not
# tidiness: the engines are reached *via* the front door, which injects the shared
# `strata_api_key` (`common/nginx/front-door.nix`'s `strataBearer`), so a hub answering
# the LAN would be an open, unmetered proxy to whatever that key can read. The origin
# vhost on `gw` is the only thing that reaches this socket, and the `*.int` ACL plus
# `CONFIG.ROUTER_ONLY` are what gate it.
#
# ## The guard, and what a green eval does not prove
#
# `common/check-llm-hub-endpoints.nix` asserts here, in `just check-eval`, and as a
# flake check: every row's name is in `common/int-dns.nix`, served by
# `common/front-door.nix`, and injected with the engine key; no duplicate ids or URLs.
# What it cannot see is the thing the page exists to show — that an engine answers at
# all, or with what context window. `just llm-hub-status` answers that against the box.
{
  pkgs,
  lib,
  config,
  CRANE,
  INFRA,
  ...
}: let
  cfg = config.infra.llmHub;
  mkOriginVhost = import ../../../common/nginx/origin-vhost.nix {inherit lib;};
  HUB = import ../../../common/llm-hub-endpoints.nix;

  # The two paths the units must agree on, stated once: a prober writing where the
  # server is not reading is a page that says "no probe yet" forever, which is
  # indistinguishable from a fresh box.
  endpointsFile = "/etc/llm-hub/endpoints.json";
  stateFile = "/var/lib/llm-hub/state.json";

  # `bind` and `port` rather than one address string, because the server's flag pair and
  # the vhost's `proxyPass` both need the parts, and splitting a literal here is how two
  # callers end up with two different ports.
  loopbackBinds = ["127.0.0.1" "localhost" "::1"];

  # Both units read the same two paths, stated once: a prober writing where the server is
  # not reading is a page that says "no probe yet" forever, which is indistinguishable
  # from a fresh box.
  commonFlags = [
    "--endpoints"
    endpointsFile
    "--state"
    stateFile
  ];

  # The asking flags, on the unit that asks. They are not in `commonFlags` because a flag
  # the server parses and never uses is a line the next person has to reason about.
  probeFlags =
    commonFlags
    ++ [
      # Named absolutely, not via `path = [ pkgs.curl ]`: a unit's PATH is minimal, and a
      # `curl` that fails to start is reported by the reader as an endpoint that refused —
      # the one mistake this page must not be able to make about a healthy engine.
      "--curl"
      "${pkgs.curl}/bin/curl"
      "--timeout"
      (toString cfg.timeout)
    ];

  # `proxyPass` for a bind that may be IPv6: nginx wants `[::1]:8197`, and an unbracketed
  # `::1:8197` is a different address and a port that is not the one the hub bound.
  upstream = let
    host =
      if lib.strings.stringLength cfg.bind > 0 && lib.hasInfix ":" cfg.bind
      then "[${cfg.bind}]"
      else cfg.bind;
  in "http://${host}:${toString cfg.port}";
in {
  options.infra.llmHub = {
    enable =
      lib.mkEnableOption ''
        the inference inventory page (llm.int.leighhack.org), asked from the engines'';

    package = lib.mkOption {
      type = lib.types.package;
      default = CRANE.crate {
        pname = "llm-hub";
        version = "0.1.0";
        member = "llm-hub";
        # Transitive, and only the Nix build checks it (AGENTS.md's `crane` note):
        # `llm` for the shared reader, and `json` because that reader reads JSON.
        sharedCrates = ["json" "llm" "service" "web"];
      };
      defaultText = lib.literalExpression "CRANE.crate { pname = \"llm-hub\"; ... }";
      description = "The inventory page and prober (`crates/llm-hub`).";
    };

    bind = lib.mkOption {
      type = lib.types.str;
      default = "127.0.0.1";
      # No `apply` here, and the reason is a trap walked into on 2026-11-28:
      # `lib.asserts.assertOneOf` is `name -> val -> xs` and evaluates to **its own
      # message string** on success, so using it as an `apply` silently replaces the
      # address with a sentence — which then interpolates into the vhost's `proxyPass`
      # and fails the flake check with `cannot coerce a function to a string`, five
      # files away from the line that did it. Checked in two places instead: the module
      # assertion below (a build failure, not a unit exiting 2 on start) and the
      # binary's own `is_loopback()` gate.
      description = ''
        The serve bind, loopback only. See the module header for why the front door is
        the only intended caller, and the comment above for why the check is an
        assertion rather than an `apply`.
      '';
    };

    port = lib.mkOption {
      type = lib.types.port;
      default = 8197;
      description = ''
        The serve port. 8197 because 8191–8195 are the bot, the voice gateway, the agent
        answer socket and the wake listener on this box, and 8196 is
        `otbr-agent`'s REST port (`./thread-router.nix`) — parked, but a port is cheap
        and a collision at the moment Thread is switched on is not.
      '';
    };

    probeInterval = lib.mkOption {
      type = lib.types.str;
      default = "5min";
      example = "60s";
      description = ''
        How often the engines are asked. The page's ages are measured against this, so
        shortening it buys freshness at the price of a busier journal and more load on
        the engines — a probe is two GETs per endpoint and one `/v1/models`, which is
        not free on an engine mid-generation.
      '';
    };

    timeout = lib.mkOption {
      type = lib.types.int;
      default = 15;
      # Rejected at eval rather than at run time, and with the *reason* in the throw: the
      # point of the bound is that a timeout long enough to outlast a model load is a
      # probe pass that hangs, and a probe pass that hangs holds nothing but its own time.
      apply = v:
        if v > 0 && v < 300
        then v
        else builtins.throw "infra.llmHub.timeout = ${toString v} is outside 1..299 seconds";
      description = ''
        Per-request timeout, in seconds, for each of the two GETs. It is generous
        because a Strata engine that is loading a model answers slowly rather than not
        at all, and a card that reads "no answer" during a restart is the fault this
        crate is designed not to have; it is finite because a hung front door must not
        occupy a probe pass forever.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        # The table guard, as a module assertion so that *deploying this box* cannot
        # pass with `just check-eval` skipped — the three-entry-point shape
        # `common/radio-tables.nix` and `./zigbee2mqtt.nix` use, for the same reason.
        # The comparison is with the checker's own sentinel, `"ok\n"`: the throw
        # already names the offending row, and the module system would turn a returned
        # string into a type error and hide it (the seam `flake.nix`'s `asCheck` uses too).
        assertion = (import ../../../common/check-llm-hub-endpoints.nix) == "ok\n";
        message = "common/llm-hub-endpoints.nix disagrees with common/int-dns.nix or common/front-door.nix; the throw names the row.";
      }
      {
        assertion = lib.elem cfg.bind loopbackBinds;
        message = "infra.llmHub.bind = ${lib.show cfg.bind} is not a loopback address; see the module header for why this hub must not answer the LAN.";
      }
      {
        # The vhost below is only a vhost if nginx runs. Without it the hub listens on
        # loopback and the door's `llm.int` row proxies to a box with no listener, which
        # reads as a dead service rather than as a missing module.
        # (`machines/services1/int-dns.nix` asserts the other half of the name — that
        # every `origin` row in `common/front-door.nix` has a vhost here, rule 24.)
        assertion = config.services.nginx.enable or false;
        message = "infra.llmHub.enable needs services.nginx.enable: the llm.int.leighhack.org row in common/front-door.nix is an origin row, and an origin is a vhost on this box.";
      }
    ];

    # A shared system account, one for both units (module header). No login, no shell:
    # it exists to own one file.
    users.groups.llm-hub = {};
    users.users.llm-hub = {
      isSystemUser = true;
      group = "llm-hub";
      description = "llm-hub inference inventory (llm.int.leighhack.org)";
    };

    # The endpoints the hub asks, rendered from `common/llm-hub-endpoints.nix` — so the
    # file on the box is a store path someone can `cat`, and no model id is anywhere in
    # it (rule 31). Not a secret: it is four lines of addresses and names, and the door
    # row that injects the key is a different file.
    environment.etc."llm-hub/endpoints.json".source =
      pkgs.writeText "llm-hub-endpoints.json" HUB.toJSON;

    systemd.services.llm-hub-probe = {
      description = "Ask the inference endpoints what they are running (llm-hub)";
      after = ["network-online.target"];
      wants = ["network-online.target"];
      # Not `mkNeverGiveUp`: this is a oneshot on a timer. `Restart = always` would spin
      # the probe against the network's own failure (`slack-agent-digest`'s unit carries
      # the same argument for a job that posts somewhere public).
      serviceConfig = {
        Type = "oneshot";
        User = "llm-hub";
        Group = "llm-hub";
        # Creates and owns /var/lib/llm-hub; the server unit names the same
        # `StateDirectory` so a start order in which the server wins does not fail on a
        # missing path.
        StateDirectory = "llm-hub";
        ExecStart = lib.concatStringsSep " " (
          ["${cfg.package}/bin/llm-hub" "--probe"] ++ probeFlags
        );
        ProtectSystem = "strict";
        ProtectHome = true;
        PrivateTmp = true;
        PrivateDevices = true;
        NoNewPrivileges = true;
        # The page must be able to read what this writes, so the file is world-readable
        # and the directory is not private — which is safe *because* the state holds no
        # credential: no key, no token, and the URLs are the same ones
        # `common/llm-endpoints.nix` publishes to every agent on the LAN.
        UMask = "0022";
        LimitCORE = 0;
      };
    };

    systemd.timers.llm-hub-probe = {
      description = "Ask the inference endpoints what they are running";
      wantedBy = ["timers.target"];
      timerConfig = {
        # Not `Persistent`: an hour-old answer after a reboot is still worth showing, and
        # catching up a backlog of missed passes would hammer three engines at boot for a
        # page nobody is reading yet. The first pass runs 30 s after boot instead.
        OnBootSec = "30s";
        OnUnitActiveSec = cfg.probeInterval;
        AccuracySec = "1min";
      };
    };

    systemd.services.llm-hub = INFRA.mkNeverGiveUp {
      description = "Inference inventory page (llm.int.leighhack.org)";
      wantedBy = ["multi-user.target"];
      after = ["network-online.target"];
      wants = ["network-online.target"];
      serviceConfig = {
        Type = "simple";
        User = "llm-hub";
        Group = "llm-hub";
        StateDirectory = "llm-hub";
        ExecStart = lib.concatStringsSep " " (
          [
            "${cfg.package}/bin/llm-hub"
            "--serve"
            "--bind"
            cfg.bind
            "--port"
            (toString cfg.port)
          ]
          ++ [
            "--endpoints"
            endpointsFile
            "--state"
            stateFile
          ]
        );
        ProtectSystem = "strict";
        ProtectHome = true;
        PrivateTmp = true;
        PrivateDevices = true;
        NoNewPrivileges = true;
        RestrictAddressFamilies = ["AF_INET" "AF_INET6" "AF_UNIX"];
        # Read-only: the prober writes, this unit answers. A page that could rewrite its
        # own snapshot is a page that could lie about being stale.
        ProtectProc = "invisible";
        LimitCORE = 0;
      };
    };

    services.nginx.virtualHosts."llm.int.leighhack.org" = mkOriginVhost {
      proxyPass = upstream;
    };
  };
}
