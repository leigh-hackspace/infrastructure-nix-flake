# MODULE — the door entry system: the backend + frontend units, and the feed the door latch follows.
#
# One WebSocket is the whole path from "the space closed" to the lock engaging: this backend subscribes
# to Home Assistant's `state_changed` and acts on a single entity, `input_boolean.hackspace_open`,
# pushing a latch state to whichever door devices are connected. Measured 2026-12-01, that socket had
# been "connected" for 9.7 days while carrying almost nothing, and 12 of the 17 opens and closes in
# Home Assistant's own history over that window never reached the latch — Slack's Open/Closed notice,
# the WLED and the fabrication floodlights all kept firing, because those are Home Assistant's own
# automations, which is why only the door looked broken and why it took a week to notice. The numbers,
# the client map and what was changed are in `docs/home-assistant-on-services1-2026-11-16.md`, "The
# door's feed"; the app is `github:leigh-hackspace/door-entry-system` (`management-system/`), whose
# README carries the same receipt and whose tests are the failure modes.
#
# Two things follow for what lives *here*:
#
#   - `DE_HOME_ASSISTANT_WS_URL` is **loopback**, not `ha.int.leighhack.org`. The backend and Home
#     Assistant are the same box; naming the public front door put two nginx hops and the router's
#     conntrack between the space closing and the latch moving, and a long-lived internal socket is a
#     different class of name from a page (AGENTS rule 24). Home Assistant runs on the host network
#     here, so `127.0.0.1:8123` is the app — `machines/services1/services/home-assistant.nix`.
#
#   - The backend answers `GET /healthz` on `DE_BACKEND_PORT` with what the feed and the device list
#     believe, and 503 when the door is not following Home Assistant or no door device is connected.
#     `common/monitoring-endpoints.nix` asks it every minute, because from outside there is no
#     difference between "nobody opened the space today" and "nothing can hear anything".
{
  pkgs,
  specialArgs,
  INFRA,
  ...
}: let
  CONFIG = import ../../../common/config.nix;
in {
  nixpkgs.overlays = [
    (final: prev: {
      door-entry-management-system =
        specialArgs.door-entry-management-system.packages.${pkgs.stdenv.hostPlatform.system}.default;
      # door-entry-bluetooth-web-app =
      #   specialArgs.door-entry-bluetooth-web-app.packages.${pkgs.stdenv.hostPlatform.system}.default;
    })
  ];

  # journalctl -u door-entry-management-system-backend -f
  systemd.services.door-entry-management-system-backend = INFRA.mkNeverGiveUp {
    description = "Door Entry Management System Backend";
    requires = [
      "network.target"
      "postgresql.service"
    ];

    # Ensure the service is started at boot
    wantedBy = ["multi-user.target"];

    environment = {
      DE_MODE = "production";
      DE_BACKEND_PORT = "8472";
      DE_FRONTEND_PORT = "8473";
      DE_AUTHENTIK_HOST = "${CONFIG.AUTHENTIK_DOMAIN}";
      DE_AUTHENTIK_CLIENT_ID = "clzfOASFMcArxJ2t4zl9fLRAHypykiHQNcHLHcYK";
      # Loopback on purpose: see the header. `ha.int.leighhack.org` answers too, but only by
      # hairpinning the thing that unlocks the door through `gw`'s nginx.
      DE_HOME_ASSISTANT_WS_URL = "ws://127.0.0.1:8123/api/websocket";
      DE_SLACK_CHANNEL = "doors";
    };

    # Executable from your flake, running with systemd
    serviceConfig = {
      ExecStart = "${pkgs.door-entry-management-system}/bin/door-entry-management-system-backend";
      EnvironmentFile = CONFIG.ENV_FILE;
    };
  };

  # journalctl -u door-entry-management-system-frontend -f
  systemd.services.door-entry-management-system-frontend = INFRA.mkNeverGiveUp {
    description = "Door Entry Management System Frontend";
    requires = ["door-entry-management-system-backend.service"];

    # Ensure the service is started at boot
    wantedBy = ["multi-user.target"];

    # Executable from your flake, running with systemd
    serviceConfig = {
      ExecStart = "${pkgs.door-entry-management-system}/bin/door-entry-management-system-frontend";
      WorkingDirectory = "${pkgs.door-entry-management-system}/lib/frontend";
      EnvironmentFile = pkgs.writeText "door-entry-management-system-frontend-env" ''
        DE_FRONTEND_PORT=8473
      '';
    };
  };

  # # sudo journalctl -u door-entry-bluetooth-web-app -f
  # #
  # # Needs its own flake input, which flake.nix deliberately does not carry as a
  # # commented-out line (a `# url =` inside `inputs` reads like a pin and is dead by
  # # definition): add
  # #   door-entry-bluetooth-web-app = { url = "github:leigh-hackspace/door-entry-system?dir=bluetooth-web-app"; inputs.nixpkgs.follows = "nixpkgs"; };
  # # with the others, and the `pkgs.door-entry-bluetooth-web-app` below resolves through
  # # the overlay next to its sibling at the top of this file.
  # systemd.services.door-entry-bluetooth-web-app = {
  #   description = "Door Entry Management System Frontend";
  #   requires = [ "network.target" ];

  #   # Ensure the service is started at boot
  #   wantedBy = [ "multi-user.target" ];

  #   # Executable from your flake, running with systemd
  #   serviceConfig = {
  #     ExecStart = "${pkgs.door-entry-bluetooth-web-app}/bin/door-entry-bluetooth-web-app";
  #     Restart = "always";
  #     RestartSec = 5;
  #     WorkingDirectory = "${pkgs.door-entry-bluetooth-web-app}/lib/frontend";
  #     EnvironmentFile = pkgs.writeText "door-entry-bluetooth-web-app-env" ''
  #       BLE_FRONTEND_PORT=8474
  #     '';
  #   };
  # };

  services.nginx.virtualHosts = {
    "api-doors.int.leighhack.org" = {
      serverAliases = ["api-doors.leighhack.org"];
      extraConfig = CONFIG.ROUTER_ONLY;
      locations."/" = {
        proxyPass = "http://127.0.0.1:8472";
        recommendedProxySettings = true;
      };
    };

    "doors.int.leighhack.org" = {
      serverAliases = ["doors.leighhack.org"];
      extraConfig = CONFIG.ROUTER_ONLY;
      locations."/" = {
        proxyPass = "http://127.0.0.1:8473";
        recommendedProxySettings = true;
      };
    };

    # "app.int.leighhack.org" = {
    #   serverAliases = [ "app.leighhack.org" ];
    #   useACMEHost = "leighhack.org";
    #   forceSSL = true;
    #   locations."/" = {
    #     proxyPass = "http://127.0.0.1:8474";
    #     recommendedProxySettings = true;
    #     # extraConfig = CONFIG.LOCAL_NETWORK;
    #   };
    # };
  };
}
