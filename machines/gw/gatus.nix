# MODULE — NixOS module; in this machine's module list, never read as data.
#
# Gatus — the network's endpoint checks and the Slack alerting that goes out when
# one of them stops answering.  The list is data in `common/monitoring-endpoints.nix`;
# this file is the runner, the drift guard over it, and the place where the decision
# to run it *on the router* is written down.
#
# ## Why the router, and what that costs
#
# This module has lived on three boxes, and each move had a reason that the next
# one retired:
#
#   * **services2** — "the thing that decides whether a box is down must not be that
#     box".  That stopped holding on 2026-10-17 when strata's Coder engine took
#     services2's 30 GB at ~28 GiB RSS and the monitor was what got OOM'd under it
#     (`machines/services2/README.md`).
#   * **services1** — the headroom, and the box whose nginx served the status page.
#     The cost was stated at the time and never fixed: every check that used to watch
#     services1 now ran on services1 (`docs/follow-ups.md`, "Nothing measures services1
#     from outside itself"), so a dead services1 went down with its own monitor.
#   * **gw** — since 2026-12-15.  `common/int-dns.nix`'s `frontDoor` is this box, so
#     every `*.int` name on the board is answered here, and a monitor sitting behind
#     the door cannot see the door: when this box is down, nothing on the board is
#     reachable by anyone, let alone by a checker on services1.  The network already
#     accepts one router (AGENTS.md: nothing in this flake can tell a second `gw` from
#     the first; `docs/router-ha.md` is the study that concluded against redundancy),
#     so putting the checker on the single point of failure costs nothing that was not
#     already paid.
#
# Three consequences follow, and they are the reason this header exists:
#
#   1. **services1 is measured from outside for the first time.** The ICMP and TCP
#      rows (`10.3.1.20:1883`, `:8443`, `:8101`, `:8472`) are dials of an address, not
#      hairpins through the door, so they say something about that box alone.  This is
#      the fix for the follow-up above; the ping of services1 joins the machine pings.
#      (The TCP half only became true on 2026-12-15: the TCP rows' sole condition was a
#      tautology that refused connections pass, so those two rows could never page — the
#      measurement is in the grammar block of `common/monitoring-endpoints.nix`.)
#   2. **the HTTP half of the board is now a mirror of the door.**  An `https://*.int`
#      row is this nginx proxying onward, so a door failure turns every one of them
#      red at once — which is the honest reading (nothing is reachable) but means the
#      board can no longer tell "the app is down" from "the front door is down".  The
#      rows that dial an address directly are the ones that still speak about an
#      origin by itself.
#   3. **the box cannot check itself.**  A ping of 10.3.1.1 from the box that runs the
#      ping is always green, so the `Router` row is gone rather than kept as a check
#      that can never fail — the same argument that removed services1's self-ping in
#      2026-10-17.  What this box's own health is checked by is its units and the two
#      watch timers here (`./ra-watch.nix`, `./lease-reader.nix`), which page on Slack
#      directly.
#
# Deploy order matters: **`gw` first, then `services1`**.  The other order is a few
# minutes with no monitor at all.
#
# ## The webhook is not in the config file
#
# On services1 the Slack URL was read into the settings with `config.sopsSecretText`,
# which puts the credential in a store path on every box that evaluates this flake —
# this box included: a `gatus.yaml` with the URL in it has been sitting in the router's
# store since a `nix flake check` evaluated services1's config.  Gatus expands
# environment variables in its yaml at load time (`config/config.go`'s `os.ExpandEnv`,
# which is why the README says a literal `$` has to be written `$$`), so the URL can
# arrive at start instead of being baked in: `sops.templates` renders
# `SLACK_URL=…` into a runtime file from the same secret `./ra-watch.nix` already reads
# at runtime, and systemd hands it to the unit as an `EnvironmentFile`.
#
# If that file is ever missing or the key is dropped from `secrets/secrets.yaml`, gatus
# does not degrade quietly: the slack provider's own `Validate()` returns
# `webhook-url not set`, the process exits, and the never-give-up override keeps
# restarting it, so the failure shows up as a red unit rather than as an alert that
# never arrives.  Read the rendered unit back after a switch here (AGENTS.md rule 10):
#
#   systemctl show gatus.service -p ExecStart -p EnvironmentFile --value
#   curl -s -o /dev/null -w '%{http_code}\n' https://gatus.int.leighhack.org   # 200
#   systemctl show gatus.service -p Environment --value                         # GATUS_LOG_LEVEL=warn
#
# The unit runs at `GATUS_LOG_LEVEL=warn` for the reason in "Why the board's verdicts are not
# in the journal" below, so `journalctl -u gatus` shows only what went wrong with the checker
# itself.  The verdicts are the page and the Slack messages; the `success=` lines are still
# readable by running the binary directly, which is what the harness below does.
#
# ## The Slack message: only two fields are ours
#
# The provider's prose is hard-coded in gatus (`alerting/provider/slack/slack.go`,
# v5.38.0, unchanged on master): "An alert for *<name>* has been triggered/resolved
# …", the ✅/❌ condition list, the colour. A caller controls exactly two fields — the
# attachment **title**, per group via `alerting.slack.overrides`, and the alert
# **description**, appended after the sentence as a blockquote. So the description in
# `common/monitoring-endpoints.nix` names the dial itself (`GET https://…`,
# `ping cam9.int.leighhack.org`, `tcp 10.3.1.20:1883`) instead of the word "down",
# and every group on the board gets its own title here. The drift guard below refuses a
# group with no title (pages under the generic header, untriageable) and a title with
# no group (dead config — yaml.v3 ignores keys, and gatus's `Validate` only rejects
# *duplicate* overrides).
#
# Measured on this box with the harness above, `webhook-url` pointed at
# `http://127.0.0.1:9999` instead of Slack and `nc -l 127.0.0.1 9999` capturing the
# POST: one endpoint `tcp://127.0.0.1:9998`, `group: Cameras`, `failure-threshold: 1`,
# `interval: 1s` — the only way to read the message text without paging the channel.
#
# ## The bind
#
# `web.address` is `127.0.0.1` and `openFirewall` stays false: the only way to the
# status page is this box's own nginx (`gatus.int.leighhack.org` in
# `common/front-door.nix`), the same shape as the `nginx-sso` gate at
# `127.0.0.1:8082`.  Port 8999 is unchanged so the endpoint row, the docs and every
# bookmark keep working.
#
# ## Before changing a condition: the harness
#
# Every claim in `common/monitoring-endpoints.nix`'s grammar section was made with this
# box's own binary and a *copy* of its own config — the only harness that can answer
# "what does gatus think of this condition", because `nix eval` cannot see gatus and
# the running instance cannot be edited to find out.  It has to be run with alerting
# stripped, or the experiment pages the channel:
#
#   C=$(systemctl show gatus.service -p Environment --value | tr ' ' '\n' \
#        | sed -n 's/^GATUS_CONFIG_PATH=//p')
#   sed -e '/^alerting:/,/^endpoints:/d' -e 's/^  webhook-url.*//' "$C" > /tmp/q.yaml
#   # …plus delete every endpoint's `alerts:` list, which validates only against a
#   # configured provider, and move `web.port` off 8999 so the two can coexist.
#   GATUS_CONFIG_PATH=/tmp/q.yaml timeout 30 $(systemctl show gatus.service -p ExecStart --value | awk '{print $1}')
#
# ## Why the board's verdicts are not in the journal
#
# Gatus writes one INFO line per endpoint per check.  Forty-three endpoints checked every 60 s
# is 61,920 lines a day: measured on this box on 2026-12-20, 131,712 journal lines in 24 h,
# 65,275 of them `gatus[`.  Stopping gatus for ten minutes cut this drive's writes by 22 %,
# which is why the level is not left at INFO.  `docs/ssd-write-endurance.md` carries the write
# measurement, the SMART reading under it, and what the number does not mean.
#
# What WARN keeps: the Slack alert (the alert is sent by the process, not by its logger), the
# board page, the failed-unit signal, and every gatus error or warning — the provider's own
# `call to ... alert returned status code %d` is a WARN and stays.  That is measured, not
# assumed: on 2026-12-20 a copy of the live config with `webhook-url` pointed at a local
# listener and `failure-threshold: 1` posted 6 alert bodies at `GATUS_LOG_LEVEL=warn`.
# Re-run it with `socat -u TCP-LISTEN:9999,reuseaddr,fork SYSTEM:'cat >> /tmp/post.txt'` and
# the binary at `$(systemctl show gatus.service -p ExecStart --value | awk '{print $1}')`.
#
# What it drops is the per-check verdict line, which no runbook needs: the same fact is on the
# page, and the harness below reads it at INFO from a copy of the config, without the unit.
#
# Read the per-endpoint `success=` lines.  A copy that reports the same verdicts as the
# live instance on the rows you did not touch is the proof the harness works, and it is
# not a formality: this one was believed too early twice, once after its own
# config-stripping made the file unparseable (`panic: error parsing config`, which reads
# as "no endpoints are down" if only the last line is read) and once when a bug in the
# log reader made 42 logged verdicts look like none at all.
{
  config,
  lib,
  INFRA,
  ...
}: let
  ENDPOINTS = import ../../common/monitoring-endpoints.nix {
    inherit lib;
  };
  intVhostNames = import ../../common/nginx/int-vhost-names.nix {
    inherit lib;
  };

  # Slack attachment title per board group. The prose of the message is fixed by the
  # provider (see the header); this is the only field that can say *which part* of the
  # network is talking, before the reader opens the row.
  #
  # There is no `Fabrication` title, because there is no `Fabrication` row: the guard below
  # refuses a title for a group no row uses, and the three print-server rows that used to
  # make this group exist dialled names the network never had (`common/monitoring-endpoints.nix`,
  # the Fabrication section, says why they were deleted rather than retargeted).
  groupTitles = {
    Infrastructure = ":construction: Infrastructure";
    Inference = ":brain: Inference";
    Cameras = ":camera: Cameras";
    "Network Switches" = ":twisted_rightwards_arrows: Network Switches";
  };
  # Every group the board actually uses, sorted for comparison.
  boardGroups = lib.sort (a: b: a < b) (
    lib.unique (map (e: e.group or "") (builtins.filter (e: (e.group or "") != "") ENDPOINTS.list))
  );

  # The drift guard, which used to sit on services1 because that is where the checks
  # ran.  It travels with the runner: every https `*.int` endpoint in the table is a
  # name this nginx serves (the door answers the whole of `common/int-dns.nix`, which
  # ./int-dns.nix asserts), so the comparison is local and can be read off one file.
  served = intVhostNames config.services.nginx.virtualHosts;
  dialled = lib.unique (
    builtins.filter (
      h:
        h != null && lib.hasSuffix ".int.leighhack.org" h
    )
    (map (e: ENDPOINTS.httpsHost (e.url or "")) ENDPOINTS.list)
  );
  unbacked = builtins.filter (h: !builtins.elem h served) dialled;
in {
  assertions = [
    {
      assertion = unbacked == [];
      message = ''
        gatus: these https *.int.leighhack.org endpoints in common/monitoring-endpoints.nix
        are served by no vhost on the front door: ${builtins.toJSON unbacked}

        The app behind one of them was renamed or removed and its gatus row left behind,
        so the board is alerting on a name nothing answers.  Remove or retarget the row in
        common/monitoring-endpoints.nix (and if the name itself is gone, take it out of
        common/int-dns.nix and common/front-door.nix in the same commit — rule 14).
      '';
    }
    {
      assertion = boardGroups == lib.sort (a: b: a < b) (lib.attrNames groupTitles);
      message = ''
        gatus: the Slack attachment titles and the board's groups have drifted.

        Groups on the board: ${builtins.toJSON boardGroups}; titles cover ${builtins.toJSON (lib.attrNames groupTitles)}.
        A new group in common/monitoring-endpoints.nix needs a title in `groupTitles` here,
        and a title for a group no row uses is dead config.
      '';
    }
  ];

  # `SLACK_URL` for the unit's EnvironmentFile; see the section above on why the
  # webhook is not written into the generated config.
  sops.templates."gatus-slack-env".content = ''
    SLACK_URL=${config.sops.placeholder.slack_url}
  '';

  services.gatus = {
    enable = true;
    environmentFile = config.sops.templates."gatus-slack-env".path;
    settings = {
      # The default in-memory store forgets triggered alerts on restart.
      # SQLite keeps them, so an already-down endpoint will not page again.
      storage = {
        type = "sqlite";
        path = "/var/lib/gatus/gatus.db";
      };

      web.address = "127.0.0.1";
      web.port = 8999;
      alerting.slack = {
        # Literal: `$SLACK_URL` is expanded by gatus from the unit's environment at load
        # time, never by Nix (a `$` only interpolates in Nix when it is followed by `{`).
        webhook-url = "$SLACK_URL";
        # Rows with no group keep the provider's own header; every group on the board
        # overrides it via the guard above.
        title = ":helmet_with_white_cross: Gatus";
        overrides =
          map (group: {
            inherit group;
            title = groupTitles.${group};
          })
          boardGroups;
      };

      endpoints = ENDPOINTS.list;
    };
  };

  systemd.services.gatus =
    {
      # The endpoint list is half names, and every one of them is answered by the
      # dnsmasq on this box.  Starting the checker before the resolver means the first
      # minute of every boot is a page for a network that is fine.
      after = [
        "dnsmasq.service"
      ];
      # See "Why the board's verdicts are not in the journal" above: the per-check INFO line
      # is half of this router's journal.
      environment.GATUS_LOG_LEVEL = "warn";
    }
    // INFRA.mkNeverGiveUpOverride;
}
