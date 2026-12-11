# The inference router and inventory, on `gw`: `llm.int.leighhack.org`.
#
# Source in `../../crates/llm-hub`; the design, the measured receipts and the reason a card
# is keyed by endpoint rather than by model are in `../../docs/llm-hub.md`. This module used
# to live at `machines/services1/services/llm-hub.nix` and published the page through an
# **origin** vhost; it lives here now because the thing it does is route, and the box that
# routes inference traffic should be the box that routes everything else. The move turned its
# front-door row from `origin` into a direct row to this box's own loopback socket, and
# `machines/services1/int-dns.nix` is the guard that refuses a stale origin row behind it
# (rule 24: a vhost move is a guard move).
#
# ## Three jobs, two units, one process per failure mode
#
# * `llm-hub-probe.service` (+ `.timer`, 5 min) asks every engine `/v1/models` and `/props`
#   and writes `/var/lib/llm-hub/state.json` atomically. It exits 0 with dead endpoints on
#   purpose — the sentence naming the dead engine is the output, and a failed timer buries it.
# * `llm-hub.service` answers `GET /` (the page), `GET /state` (the same facts as JSON), and —
#   because `--route` is passed — the menu under **both** names a model-management client asks
#   (`GET /v1/models` and `GET /models`, one shape, `crates/llm-hub/src/plan.rs`'s `items`),
#   `POST /v1/chat/completions`, `POST /models/load` (the same switch on its own: the same queue,
#   the same controller, the same readiness wait), `GET /health`, and a refusal of `GET /props`
#   that says why. It
#   reads the state file per request and shares no memory with the prober, so a probe pass
#   wedged on a dead engine cannot take the page or the router with it.
#
# The router makes no decisions: it resolves a name only when the name has exactly one
# answer, queues `infra.llmHub.queueDepth` requests per box and refuses past that, and never
# mentions a second box in an error. `common/llm-plans.nix`'s header owns that argument, and
# `crates/llm-hub/src/route.rs` is where the refusal lives.
#
# ## Loopback only, and why the router dials nginx instead of the engines
#
# The bind is refused unless it is loopback (`common_service::is_loopback` parses an address
# rather than matching a prefix), for the reason every `--no-auth` in this fleet has: the
# door's `*.int` ACL plus `CONFIG.ROUTER_ONLY` are the only gate, and this socket proxies
# completions.
#
# `--door-addr` pins the front door's own address with `curl --resolve`, and the reason is
# not tidiness. The router runs on the box that *answers* `*.int`, so an ordinary request
# would be nginx proxying to itself through its own resolver — one edit of
# `common/int-dns.nix` away from a loop, and unanswerable from the error text. The pin is
# also what keeps the engine key out of this unit: the door's rows for `strata-services2.int`,
# `strata-aibox.int` and `strata-services3.int` inject `strataBearer`, so the router holds no LLM
# credential of its own, and `common/check-llm-plans.nix` refuses a plan row whose door row
# does not. Dialling `10.3.1.21:8080` directly would have been one less hop and a key in a
# unit on the router — the sentence `docs/llm-hub.md` §3 refuses to allow.
#
# ## The key, and the one-time step the units cannot do for themselves
#
# Switching a model means telling a GPU box to switch, and the identity used is the router's
# own (`common/llm-hub-identity.nix`) — **not** the fleet's hop key, for the reason rule 33
# gives. The private half is off-flake at `/var/private/llm-hub/id_ed25519`, because a private
# key in a store path is a private key on every box that builds this flake.
#
# The account that reads it is created by this very switch, so the switch cannot chown it
# itself. **Once, after the first deploy of this module:**
#
#     sudo chown root:llm-hub /var/private/llm-hub/id_ed25519
#     sudo chmod 0640        /var/private/llm-hub/id_ed25519
#
# Until then the page and `/state` work and every completion that needs a switch fails with
# the router's own words about ssh, which is the correct failure: no request is silently
# served by the wrong machine. Re-check with `just llm-hub-status` and by asking the menu:
# `curl -s https://llm.int.leighhack.org/v1/models`.
{
  config,
  lib,
  pkgs,
  CRANE,
  ...
}: let
  cfg = config.infra.llmHub;
  HUB = import ../../common/llm-hub-endpoints.nix;
  PLANS = import ../../common/llm-plans.nix;
  ID = import ../../common/llm-hub-identity.nix;
  HOSTS = import ../../common/hosts.nix;

  endpointsFile = "/etc/llm-hub/endpoints.json";
  plansFile = "/etc/llm-hub/plans.json";
  stateFile = "/var/lib/llm-hub/state.json";
  loopbackBinds = ["127.0.0.1" "localhost" "::1"];

  commonFlags = ["--endpoints" endpointsFile "--state" stateFile];

  probeFlags =
    commonFlags
    ++ [
      # Absolute, not via `path = [ pkgs.curl ]`: a unit's PATH is minimal, and a `curl` that
      # fails to start is reported by the reader as an endpoint that refused — the one mistake
      # this page must never make about a healthy engine.
      "--curl"
      "${pkgs.curl}/bin/curl"
      "--timeout"
      (toString cfg.timeout)
    ];

  # The routing flags, on the unit that answers requests. Every tool is named absolutely for
  # the same reason as `curl` above: under a hardened unit a missing binary must read as "the
  # router cannot reach that box", never as "that box is down".
  routeFlags = [
    "--route"
    "--plans"
    plansFile
    "--ssh"
    "${pkgs.openssh}/bin/ssh"
    "--key"
    cfg.sshKey
    "--node-user"
    ID.nodeUser
    "--door-addr"
    cfg.doorAddr
    "--queue-depth"
    (toString cfg.queueDepth)
    "--completion-timeout"
    (toString cfg.completionTimeout)
  ];

  # `proxyPass` for a bind that may be IPv6: nginx wants `[::1]:8197`.
  upstream = "http://${
    if lib.strings.stringLength cfg.bind > 0 && lib.hasInfix ":" cfg.bind
    then "[${cfg.bind}]"
    else cfg.bind
  }:${toString cfg.port}";
in {
  options.infra.llmHub = {
    enable =
      lib.mkEnableOption ''
        the inference router and inventory (llm.int.leighhack.org)'';

    package = lib.mkOption {
      type = lib.types.package;
      default = CRANE.crate {
        pname = "llm-hub";
        version = "0.1.0";
        member = "llm-hub";
        # Transitive, and only the Nix build checks it: `llm` for the shared reader, `json`
        # because that reader reads JSON, `web` for the server, `service` for argv and the
        # loopback gate.
        sharedCrates = ["json" "llm" "service" "web"];
      };
      defaultText = lib.literalExpression "CRANE.crate { pname = \"llm-hub\"; ... }";
      description = "The inventory page, the prober and the completion router (crates/llm-hub).";
    };

    bind = lib.mkOption {
      type = lib.types.str;
      default = "127.0.0.1";
      description = ''
        The serve bind, loopback only. No `apply`, and the reason is a trap walked into on
        2026-11-28: `lib.asserts.assertOneOf` evaluates to its own message string, so using
        it as an `apply` silently replaces the address with a sentence that then interpolates
        into `proxyPass`. Checked by the assertion below and by the binary.
      '';
    };

    port = lib.mkOption {
      type = lib.types.port;
      default = 8197;
      description = "The serve port. Keep in step with the llm.int row in common/front-door.nix.";
    };

    probeInterval = lib.mkOption {
      type = lib.types.str;
      default = "5min";
      description = ''
        How often the engines are asked. The page's ages and every context window on the menu
        are measured against this, so shortening it buys freshness at the cost of load on an
        engine mid-generation.
      '';
    };

    timeout = lib.mkOption {
      type = lib.types.int;
      default = 15;
      apply = v:
        if v > 0 && v < 300
        then v
        else builtins.throw "infra.llmHub.timeout = ${toString v} is outside 1..299 seconds";
      description = "Per-request timeout for each probe GET, in seconds.";
    };

    doorAddr = lib.mkOption {
      type = lib.types.str;
      default = HOSTS.router;
      apply = v:
        if v != ""
        then v
        else builtins.throw "infra.llmHub.doorAddr must be an address: the router pins it with --resolve and must never resolve its own name";
      description = ''
        The front door's own address, pinned for `curl --resolve`. On this box that is the
        address nginx listens on, which is the point: the request goes out through the door
        (so the door injects the engine key) and cannot come back around through DNS.
      '';
    };

    sshKey = lib.mkOption {
      type = lib.types.str;
      default = ID.privateKeyPath;
      description = ''
        The router's private key, off-flake. See the module header for the one-time
        `chown`/`chmod` the account that reads it needs.
      '';
    };

    queueDepth = lib.mkOption {
      type = lib.types.int;
      default = 10;
      apply = v:
        if v > 0 && v <= 100
        then v
        else builtins.throw "infra.llmHub.queueDepth = ${toString v} is outside 1..100";
      description = ''
        Requests per box that may wait on a model switch before the next is refused. A depth
        is a *capacity*, not a preference: switching a card takes ~55 s on services2, so the
        queue exists to absorb a burst that follows one human's choice, not to hide a slow
        engine from another one. Per box, because the box is what the human chose — a global
        depth would let one loading card starve the others, which is a decision about who gets
        served.
      '';
    };

    completionTimeout = lib.mkOption {
      type = lib.types.int;
      default = 3600;
      description = ''
        Seconds a forwarded completion may run. Generous on purpose and matched to the door's
        own `timeouts = "3600s"` on the engine rows: the engine decides an answer is slow, and
        a router that cut it off would report a network failure for a model that was working —
        the same lie `voice.int`'s row exists to avoid.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = (import ../../common/check-llm-plans.nix) == "ok\n";
        message = "common/llm-plans.nix disagrees with the machine, door or DNS tables, or with a box's own pack file; the throw names the row.";
      }
      {
        assertion = (import ../../common/check-llm-hub-endpoints.nix) == "ok\n";
        message = "common/llm-hub-endpoints.nix disagrees with common/int-dns.nix or common/front-door.nix; the throw names the row.";
      }
      {
        assertion = lib.elem cfg.bind loopbackBinds;
        message = "infra.llmHub.bind = ${lib.show cfg.bind} is not a loopback address; this socket proxies completions and its only caller is the front door.";
      }
      {
        # The menu's rows are dialled through the door, so a router with routing enabled and
        # no door is a router that would report every box as down.
        assertion = config.services.nginx.enable or false;
        message = "infra.llmHub.enable needs services.nginx.enable: --route dials the front door's own address to reach the engines, and on this box that means nginx.";
      }
    ];

    users.groups.llm-hub = {};
    users.users.llm-hub = {
      isSystemUser = true;
      group = "llm-hub";
      description = "llm-hub inference router (llm.int.leighhack.org)";
    };

    environment.etc = {
      # Two generated files, neither of which contains a model id, a context window or a key:
      # the addresses to ask, and the `<box>/<pack>` menu to offer (rule 31).
      "llm-hub/endpoints.json".source = pkgs.writeText "llm-hub-endpoints.json" HUB.toJSON;
      "llm-hub/plans.json".source = pkgs.writeText "llm-hub-plans.json" PLANS.toJSON;
    };

    systemd.services.llm-hub-probe = {
      description = "Ask the inference endpoints what they are running (llm-hub)";
      after = ["network-online.target"];
      wants = ["network-online.target"];
      serviceConfig = {
        Type = "oneshot";
        User = "llm-hub";
        Group = "llm-hub";
        StateDirectory = "llm-hub";
        ExecStart = lib.concatStringsSep " " ([
            "${cfg.package}/bin/llm-hub"
            "--probe"
          ]
          ++ probeFlags);
        ProtectSystem = "strict";
        ProtectHome = true;
        PrivateTmp = true;
        PrivateDevices = true;
        NoNewPrivileges = true;
        UMask = "0022";
        LimitCORE = 0;
      };
    };

    systemd.timers.llm-hub-probe = {
      description = "Periodic inference endpoint probe (llm-hub)";
      wantedBy = ["timers.target"];
      timerConfig = {
        OnBootSec = "30s";
        OnUnitActiveSec = cfg.probeInterval;
        RandomizedDelaySec = "30s";
      };
    };

    systemd.services.llm-hub = let
      # The state file must be readable by the server, which runs as the same account.
      serveFlags = commonFlags ++ routeFlags;
    in {
      description = "The inference router and inventory page (llm.int.leighhack.org)";
      after = [
        "network-online.target"
        "llm-hub-probe.service"
      ];
      wants = ["network-online.target"];
      wantedBy = ["multi-user.target"];
      serviceConfig = {
        User = "llm-hub";
        Group = "llm-hub";
        StateDirectory = "llm-hub";
        ExecStart = lib.concatStringsSep " " ([
            "${cfg.package}/bin/llm-hub"
            "--serve"
            "--bind"
            cfg.bind
            "--port"
            (toString cfg.port)
            "--curl"
            "${pkgs.curl}/bin/curl"
          ]
          ++ serveFlags);
        Restart = "always";
        RestartSec = "5s";
        ProtectSystem = "strict";
        # Not `ProtectHome = true`: harmless either way here, but `ssh` reads
        # `~/.ssh/config`-shaped state and the one file that matters
        # (`/etc/ssh/ssh_known_hosts`, rule 25's pin) is outside it regardless.
        PrivateTmp = true;
        PrivateDevices = true;
        NoNewPrivileges = true;
        LimitCORE = 0;
      };
    };
  };
}
