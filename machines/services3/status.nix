# The box's own status dashboard, opened to the LAN.
#
# This is what closes the Servers tab's gap for this box: `crates/network-status/src/servers.rs`
# dials `http://10.3.1.22:8088/api/status` for the `services3` row, and until now that
# dial found nothing on 8088 at all — this box ran **no** dashboard, so the row could only
# say `seen` (traffic crossed it) beside a refusal, and §8's whole point is that a refusal
# carries no weight.  `docs/ups-and-fleet-shutdown.md` §8 has the measurement this came from
# (the router dialled five servers and got two answers: `services2` and `aibox`, which are
# the two machines that set `bind = "0.0.0.0"`).
#
# LAN-only on purpose, and deliberately **no vhost**: `services2` (which already opened it)
# and `services1`/`aibox` (which serve it through the door at `<machine>-status.int`) are the
# precedent; this box gains the address half without the name half, because a `*.int` name is
# two rows — `common/int-dns.nix` and `common/front-door.nix` (AGENTS.md rule 14, and rule 24
# guards that pair) — and naming this box's dashboard is a decision about the door, not about
# this box.  Until that pair says otherwise, the dashboard is reached by address, which is
# exactly how `servers.rs` reaches it.
#
# `bind = "0.0.0.0"` is the whole switch: `common/status-dashboard.nix` binds loopback unless
# a machine opens it, and that default is why three of the five Servers rows refused.  What
# opening costs here is what it costs on the other boxes — the unit table, the failed units and
# the NAS-reachability card are LAN-readable rather than mine alone, and the restart endpoint
# is reachable from the LAN with the token below — and nothing else on this box: the engine
# (`./strata.nix`) answers only through the door's vhost, which has its own gate.
{
  config,
  lib,
  ...
}: let
  # The LAN restart token, the same one `services1/services/status.nix` injects into its
  # vhost and `machines/aibox/status-dashboard.nix` hands to its unit: the value the
  # dashboard's `POST /restart` must match, and `common/sops.nix` says why a
  # world-readable store path is acceptable for it (a LAN-only convenience credential, not
  # a real secret).  Here there is no vhost to inject the header into, so the token has to
  # be typed by whoever restarts something from this box — which is the honest state until
  # the `services3-status.int` name pair above is decided.
  lanToken = builtins.readFile (config.sopsSecretText "status_dashboard_lan_token");
in {
  # The dashboard itself is the shared module; this file only decides this box's half of
  # it (bind, title, mounts, token), as `services1/services/status.nix` and
  # `aibox/status-dashboard.nix` do.
  imports = [../../common/status-dashboard.nix];

  services.status-dashboard = {
    enable = true;
    title = "services3";

    # This box opens its dashboard to the network rather than to itself alone:
    # `servers.rs` dials the address, and a loopback dashboard is dark to every other box
    # (`services2/status.nix` is the precedent — the other machine that says so in its own
    # config).
    bind = "0.0.0.0";

    restartToken = lanToken;

    # The card asks `findmnt` about these paths, so they have to be this box's.  services3
    # mounts no NAS share at all — `common/nas.nix` is not in its import list and the box
    # has no `/mnt` in its mount table, measured here on 2026-12-01 — so the honest list is
    # its storage root, not the `common/status-dashboard.nix` fallback (which is services1's
    # three NAS mounts, and would print "not mounted" three times for paths this box was
    # never configured to have).  The NAS *reachability* half of the card is a real fact
    # about this box either way: pinging 10.3.1.6 answers whether this box can still see the
    # appliance, which is what a power cut takes out.
    mounts = ["/nix/store"];
  };
}
