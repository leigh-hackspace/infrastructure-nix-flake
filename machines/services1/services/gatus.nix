# Gatus — the endpoint checks and the Slack alerting, on services1.
#
# This used to be the reason services2 exists as more than spare hardware: the
# thing that decides whether a box is down must not run on that box.  When gatus
# lived on services1 it could not report services1 as down — the process answering
# the question was the subject of it — and a services1 failure took the alerting
# with it, including the checks for everything else on the LAN.
#
# That reason stopped holding on 2026-10-17: services2 has 30 GB of RAM and strata's
# Coder engine runs at ~28 GiB RSS against it, so gatus living there is what takes
# the monitor down under memory pressure (machines/services2/README.md carries the
# OOM record).  It moved to services1, which has the
# headroom and already serves the status page's vhost.
#
# What is lost is the one check that used to be worth having: gatus now runs on the
# box it watches, so a dead services1 goes down with its own monitor and reports
# nothing, and the "Services1" ping below is a self-check that only catches a hung
# nginx or a dead listener, not a dead box.  What is kept is everything that
# measures the *other* boxes — services2 (whose own status dashboard is the thing
# that survives strata thrashing), aibox, the switches, the printers, the cameras —
# and the Slack alerting, which goes out over the network rather than through
# services1's nginx.
#
# The status page itself is served by this box now (./monitoring.nix, one file up
# at services/monitoring.nix), which is also where the ACME cert and nginx-sso live,
# so the vhost proxies to a loopback bind rather than across the LAN.
#
#   https://gatus.int.leighhack.org   (LAN/tailnet only, like kuma was)
#
# The endpoint list is data in common/monitoring-endpoints.nix; the drift guard
# that goes with it lives in ./monitoring.nix, where the vhosts are.
#
# ## How to measure a condition without touching the running instance
#
# Every claim in that file's grammar section was made with the box's own binary and
# a *copy* of its own config, which is the only harness that can answer "what does
# gatus think of this condition" — `nix eval` cannot see gatus, and the running
# instance cannot be edited to find out.  It also has to be run with alerting
# stripped, or the experiment pages the channel:
#
#   C=$(systemctl show gatus.service -p Environment --value | tr ' ' '\n' \
#        | sed -n 's/^GATUS_CONFIG_PATH=//p')
#   sed -e '/^alerting:/,/^endpoints:/d' -e 's/^  webhook-url.*//' "$C" > /tmp/q.yaml
#   # …plus delete every endpoint's `alerts:` list, which validates only against a
#   # configured provider, and move `web.port` off 8999 so the two can coexist.
#   GATUS_CONFIG_PATH=/tmp/q.yaml timeout 30 $(systemctl show gatus.service -p ExecStart --value | awk '{print $1}')
#
# Read the per-endpoint `success=` lines.  A copy that reports the same verdicts as
# the live instance on the rows you did not touch is the proof the harness works,
# and it is not a formality here: this one was believed too early twice, once after
# its own config-stripping had made the file unparseable (`panic: error parsing
# config`, which reads as "no endpoints are down" if only the last line is read) and
# once when a bug in the log reader made 42 logged verdicts look like none at all.
{
  config,
  lib,
  INFRA,
  ...
}: let
  ENDPOINTS = import ../../../common/monitoring-endpoints.nix {inherit lib;};
in {
  services.gatus = {
    enable = true;
    settings = {
      web.port = 8999;
      alerting.slack.webhook-url = lib.strings.trim (
        builtins.readFile (config.sopsSecretText "slack_url")
      );

      endpoints = ENDPOINTS.list;
    };
  };

  # The house "never give up" policy (common/systemd.nix). gatus's own module sets
  # Restart=on-failure with systemd's default start rate limit, which is the wrong
  # shape for the thing that is supposed to notice a box being down: a crash loop
  # would leave it permanently stopped and silent.
  systemd.services.gatus = INFRA.mkNeverGiveUpOverride;
}
