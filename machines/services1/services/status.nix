{
  config,
  lib,
  ...
}: let
  CONFIG = import ../../../common/config.nix;
  mkOriginVhost = import ../../../common/nginx/origin-vhost.nix {inherit lib;};

  # LAN restart token, shared with aibox via the sops secret
  # status_dashboard_lan_token.
  lanToken = builtins.readFile (config.sopsSecretText "status_dashboard_lan_token");

  # Injected into the LAN-only *.int vhosts so the dashboard's restart
  # endpoint works without SSO sign-in (the vhosts are already
  # ACL-restricted to the local network). Must match
  # services.status-dashboard.restartToken on this machine and on aibox.
  lanTokenHeader = token: ''
    proxy_set_header X-Status-Token ${token};
  '';
in {
  # Runs the shared dashboard (common/status-dashboard.nix) on **the LAN**, probing
  # services1's NAS mounts.
  imports = [../../../common/status-dashboard.nix];

  services.status-dashboard = {
    enable = true;
    title = "services1";

    # The point of this line is that it is **not** the default.  `common/status-dashboard.nix`
    # binds loopback unless a machine opens itself, and that default is why three of the five
    # Servers rows in `crates/network-status/src/servers.rs` refused: measured from the router
    # on 2026-11-29, `services2` and `aibox` answered `GET :8088/api/status` and `services1`
    # refused, because this box's dashboard — the one already served to the whole network
    # through the vhost below at `services1-status.int`, which the door answers with a
    # byte-for-byte copy of `http://127.0.0.1:8088/api/status` — was reachable only from this
    # box.  Opening the bind costs nothing the vhost had not already cost: the same page, the
    # same unit table, by address rather than by name.  `services2/status.nix` is the
    # precedent, and `docs/ups-and-fleet-shutdown.md` §8 owns the measurement.
    bind = "0.0.0.0";

    restartToken = lanToken;
  };

  services.nginx.virtualHosts = {
    # --- services1's own dashboard --------------------------------------

    # LAN-only name (ACL at the door), restart allowed via the LAN token below.
    # There used to be a `status.leighhack.org` public twin here, gated by the door's
    # SSO: it was deleted on 2026-11-16 because the name was never added to the
    # DigitalOcean zone, so nothing could reach it (`docs/follow-ups.md`, and the rule
    # that public names are hand-made and outside every gate in
    # `docs/network-upgrade-runbook.md`). `services2-status.int` and `aibox-status.int`
    # are the same dashboard on the other boxes; the door serves all three.
    "services1-status.int.leighhack.org" = mkOriginVhost {
      proxyPass = "http://127.0.0.1:8088";
      extraConfig = lanTokenHeader lanToken;
    };
  };
}
