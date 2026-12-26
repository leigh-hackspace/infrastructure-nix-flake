{
  imports = [
    # PARKED modules — the ones commented out below — now say so on **their own first
    # line**, in the shape AGENTS.md rule 23 fixes:
    #
    #   # PARKED — <date> (<commit>) — <the doc that owns it> — re-verify with: <cmd>
    #
    # so `grep -rl '^# PARKED' machines/` *is* the list of parked things (it was not:
    # the reason lived in a comment beside the import, which is how a parked module
    # becomes a secret).  The lines below name the file and nothing more, because a
    # parked module is never evaluated — `nix flake check` does not cover it, `just
    # check` does not cover it, and the import list is not where its state of repair
    # should be recorded.  Uncomment, then run `just check`, and expect to fix it.
    #
    # Nothing here is parked as of 2026-11-18: `gitlab.nix` (+ its serializer and
    # checker), `affine.nix` and `samba.nix` were deleted rather than left
    # unevaluated, and the network does not run them — `git log --diff-filter=D --
    # machines/services1/services/` recovers any of them, with their parking
    # headers, if it ever does.
    # authentik — the IdP, since the 2026-10-28 cutover off the 10.3.1.36 appliance.
    # `staged` in that file decides whether it claims the network; read
    # docs/authentik-container-migration.md before changing either.
    ./authentik.nix
    ./backup.nix
    # The VLAN 226 cameras' syslog sink: their RAM log ring dies with the
    # reboot that ends an outage, so the thingino units ship their logs here.
    # Read its header before touching the camera side.
    ./cam-syslog.nix
    # The Slack camera feed, split out of Home Assistant on 2026-12-13: the trigger is still MQTT,
    # the picture comes from Frigate's own API and the post goes straight to Slack. Read its header
    # before touching the flags — the ordering against the broker and Frigate is the point.
    ./camera-feed.nix
    ./corvette-shadow.nix
    ./cockpit.nix
    ./door-entry-management-system.nix
    ./filestore.nix
    ./frigate.nix
    # Gatus is not here any more: the endpoint checks and the Slack alerting moved to the
    # front door (`machines/gw/gatus.nix`) on 2026-12-15, which is the first time any of
    # this box's services are checked by a process that is not on it.  The list itself is
    # data in common/monitoring-endpoints.nix.
    ./gocardless-dashboard.nix
    # Moved off `apps1` here on 2026-11-16; `10.3.1.30:8123` now forwards to it and
    # logs whoever still dials the old address. Read its header before touching the
    # flags — the absence of `--privileged`/`--device` is the Zigbee-safety decision.
    # The hackspace Space API (public `api.leighhack.org`), off `apps1` on 2026-11-16. Its
    # credential is runtime state at /var/lib/hackspace-api/env — read the header before
    # thinking about making that a sops `sopsSecretText`.
    ./hackspace-api.nix
    ./home-assistant.nix
    ./librespeed.nix
    ./matrix.nix
    ./mattermost.nix
    # The observability vhosts for Prometheus and Grafana, both of which run on this box
    # (./observability.nix), so these proxy to a loopback bind.  gatus's vhost went with
    # gatus.  The dashboards are ./monitoring-dashboards.nix, pulled in by
    # ./observability.nix rather than from this list.
    ./monitoring.nix
    ./mqtt.nix
    # The nightly investigator: the facts a query cannot answer, read from this box's exporters, the
    # pin file and its own state file. Eval-time guard: `common/check-audit-questions.nix`. It has no
    # action half, and `just audit-*` has no verbs.
    ./night-audit.nix
    # Prometheus + Grafana, moved off services2 on 2026-10-17 (see ./observability.nix
    # for why: services2's 30 GB is strata's).
    ./observability.nix
    ./outline.nix
    # The hackspace intercom: bare Asterisk, off the `mercury` Proxmox VM on 2026-11-16.
    # It answers 10.3.1.166 (a second address on vlan225, machines/services1/networking.nix,
    # which the router is told not to lease) because that IP is written into two Snom
    # handsets. Read its header before touching the dial plan.
    ./pbx.nix
    ./postgres.nix
    ./printer-monitoring.nix
    ./redis.nix
    # The hackspace Slack bot, in two units: the read-only MCP tool server and the
    # agent that talks to Slack. First deploy posts nothing (see
    # `infra.slackAgent.dryRun`); design and measurements in
    # ../../docs/slack-agent-2026-11-16.md.
    ./slack-agent.nix
    ./status.nix
    # The vhost for services2's Strata engine moved to the front door's table
    # (`common/front-door.nix`'s `strata-services2.int`/`strata.leighhack.org` rows) — the door
    # proxies directly to 10.3.1.21:8080 and injects the engine key on the LAN name.
    # ./strata-proxy.nix is deleted with it.
    # Ports and VLANs on the ProCurve core switch (10.3.1.2) over HTTPS.
    # Needs the switch_gui_env_file sops secret before it will start.
    ./switch-gui.nix
    # Trial of the new appliance, on offset ports, next to ./unifi.nix rather
    # than in its place.  Remove this line to take it back out.
    ./unifi-os-server.nix
    ./unifi.nix
    # The voice assistant: a loopback gateway (whisper + the bot's ask socket + piper)
    # with a browser page on whisper.int and a cam8 satellite whose speaker is off by
    # default.  Read its header before enabling — the two decisions in it (the camera
    # speaker, and which origins CORS answers) are not code questions.
    ./voice-assistant.nix
    ./zigbee2mqtt.nix

    # the other 802.15.4 network: a Thread border router next to the Zigbee coordinator it
    # must not share a dongle with (common/radio-dongles.nix is the table, and
    # common/radio-tables.nix refuses the half of it that would be a lie).
    ./thread-router.nix
    ./matter-server.nix
  ];
}
