# The box's own status dashboard, opened to the LAN.
#
# Same reason services3 gave for opening its own (`machines/services3/status.nix` is the
# nearest precedent and has the longer argument): `crates/network-status/src/servers.rs`
# dials `http://<address>:8088/api/status` for every row the router is handed, and
# `common/status-dashboard.nix` binds `:8088` to loopback unless a machine opens it — so a
# box that leaves the default prints a refusal in the Servers tab, and a refusal carries no
# verdict (`docs/ups-and-fleet-shutdown.md` §8).  This box is being added to that target
# list in the same change, so it opens the port in the same change.
#
# LAN-only and deliberately **unnamed**: a `*.int` name is two rows, `common/int-dns.nix`
# and `common/front-door.nix` (AGENTS.md rule 14), and rule 24's guards pair them, so naming
# this dashboard is a decision about the door rather than about this box.  It is reached by
# address, which is exactly how `servers.rs` reaches it.
{config, ...}: let
  # The LAN restart token, the same value `services1/services/status.nix` injects as an
  # nginx header on the boxes that have a vhost and `machines/services3/status.nix` hands to
  # its unit.  `common/sops.nix` says why a world-readable store path is acceptable for it
  # (a LAN-only convenience credential, not a real secret).  With no vhost here there is
  # nothing to inject the header, so a restart from this dashboard is typed with the token —
  # the honest state until the name pair above is decided.
  lanToken = builtins.readFile (config.sopsSecretText "status_dashboard_lan_token");
in {
  # The dashboard is the shared module; this file decides only this box's half of it.
  imports = [../../common/status-dashboard.nix];

  services.status-dashboard = {
    enable = true;
    title = "services4";
    bind = "0.0.0.0";
    restartToken = lanToken;

    # The card asks `findmnt` about these paths, so they have to be this box's.  This box
    # declares no `infra.nas.exports`, which makes `common/nas.nix` inert (its whole config
    # block is `mkIf (cfg.exports != [])`) and leaves it with no `/mnt` in its mount table —
    # so the honest list is its storage root, as on services3, rather than the module's
    # default of services1's three NAS mounts, which would print "not mounted" three times
    # for paths this box was never configured to have.  The NAS *reachability* half of the
    # card still answers something real: whether this box can see 10.3.1.6 is what a power
    # cut takes out first.
    mounts = ["/nix/store"];
  };
}
