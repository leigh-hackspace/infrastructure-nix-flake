# HELPER — function of {lib} returning the gatus endpoint tables; the data itself lives in the `let` below.
# The gatus endpoint list — the hand-maintained half of "is this thing up".
#
# Kept as plain data (no `config` dependency) so the two readers of it stay
# independent: gatus (machines/services1/services/gatus.nix) imports the list and
# the drift guard (machines/services1/services/monitoring.nix) reads the vhost
# side.  It used to matter *why* it could not be read off the box being checked —
# gatus ran on services2 and the vhosts were on services1 — and since 2026-10-17
# they are the same box, but the list stays hand-maintained data for the reason
# below, not that one: generating it from `services.nginx.virtualHosts` is
# deliberately *not* done (repo audit §3.7): it mixes nginx-served apps with ICMP/TCP
# targets that are dnsmasq hosts rather than vhosts (cameras, switches, the printers,
# the NAS), it watches public names too, and every entry carries its own group and
# status condition.  Auto-generating would invent checks for things that are not
# meant to be watched and quietly change what alerts fire.
#
# The drift guard: every https `*.int.leighhack.org` endpoint here must be a name
# services1's nginx serves, or a renamed/removed app leaves gatus alerting on a
# name that no longer exists, forever.
#
# Generating this list from `services.nginx.virtualHosts` is deliberately *not*
# done (repo audit §3.7): it mixes nginx-served apps with ICMP/TCP targets that
# are dnsmasq hosts rather than vhosts (cameras, switches, the printers, the NAS),
# it watches public names too, and every entry carries its own group and status
# condition.  Auto-generating would invent checks for things that are not meant to
# be watched and quietly change what alerts fire.
#
#   endpoints = import common/monitoring-endpoints.nix { inherit lib; };
#   endpoints.hosts   # https hosts checked, for the drift guard
#   endpoints.list    # the gatus `endpoints` setting
{lib}: let
  HOSTS = import ./hosts.nix;

  # Host of an https URL; null for http://, icmp://, tcp:// and friends.  Only
  # https is checked: those are the names `gw`'s front door answers.  The
  # http:// *.int endpoints (3d-*, woodwork) are dnsmasq hosts on the hackspace
  # LAN, not vhosts here.
  httpsHost = url: let
    m = builtins.match "https://([^/:]+).*" url;
  in
    if m == null
    then null
    else builtins.head m;

  # Standard Slack alert, attached to every endpoint.
  #
  # The two knobs that decide when a message goes out are failure-threshold
  # (consecutive failed checks needed to fire) and success-threshold (consecutive
  # successes needed to mark the incident resolved, which send-on-resolved then
  # announces). gatus defaults them to 3 and 2; they are spelled out here so the
  # debounce is explicit rather than inherited.
  #
  # There is no per-alert `condition` and no `snooze` in gatus 5.36.0 (see
  # alerting/alert/alert.go) — yaml.v3 ignores unknown keys, so the
  # `condition: ALERT_COUNT == 2` this file used to carry was silently dead config
  # and the effective threshold was the default 3. Debouncing means the thresholds.
  slackAlert = {
    type = "slack";
    description = "down";
    failure-threshold = 3;
    success-threshold = 2;
    send-on-resolved = true;
  };

  # Same alert, debounced for sources that flap: the WiFi cameras. Measured over a
  # week of gatus's own check log on the previous config, Cam 1 - Rack fired 14
  # times and Cam 9 - Social Space 7, and nearly all of it was single-check blips
  # (225 of Cam 1's 276 failure runs were 1 check long, 34 were 2). At
  # failure-threshold 5 a blip never fires while a camera genuinely off for 5
  # minutes still does, and success-threshold 3 stops the "resolved" message for a
  # momentary bounce back that never reached anyone in the first place.
  #
  # `Cam 1 - Rack` appears above only as history: its row was deleted 2026-11-23
  # (see the comment in the Cameras group), so the rows this debounce actually
  # serves today are cam5, cam9, main_space, workshop and woodwork.
  flappingSlackAlert =
    slackAlert
    // {
      failure-threshold = 5;
      success-threshold = 3;
    };

  # Same alert, debounced for an endpoint whose *startup* is the outage window.
  #
  # The three inference engines answer 502 / connection-refused while they load, and that is
  # normal: `strata.service` on services2 measured **55 s** from systemd start to `ready:` on
  # 2026-11-15 (12:39:08 → 12:40:03), and its own banner warns "1-3 MINUTES" for the part
  # that migrates ~30 GB of experts into RAM on a cold page cache — during which the box may
  # look unresponsive by design. A check at the default failure-threshold 3 therefore pages
  # on a routine engine restart, which is exactly the alert that teaches you to ignore
  # inference alerts. At 5 failing points (~5 min at this interval) a cold start never fires
  # and an engine that is actually dead still does inside six minutes. Same reasoning as
  # `flappingSlackAlert` above, different cause: there the blip was radio, here it is load.
  slowStartSlackAlert =
    slackAlert
    // {
      failure-threshold = 5;
      success-threshold = 3;
    };

  # HTTP check. `status` is the list of status-code conditions (default: any
  # 2xx), and it is a *list* because the only way to AND two conditions in
  # gatus is to write two list entries — never `&&` inside one string, which is
  # measured below to be silently always-true.  `insecure` skips TLS
  # verification (kuma "ignore TLS").
  mkHttp = {
    name,
    url,
    status ? [
      "[STATUS] >= 200"
      "[STATUS] < 300"
    ],
    group ? null,
    alert ? slackAlert,
    insecure ? false,
    # Extra checks on the response, appended after `status` and before the
    # response-time ceiling.  Added for the lease table, which is the one endpoint
    # where a **200 is not enough**: `/api/leases` answers 200 with
    # `"stale":"all-expired"` when dnsmasq's file has been replaced under it and
    # nobody is writing the path any more (`docs/router-and-dns.md`, 2026-10-28).
    extraConditions ? [],
  }:
    (lib.optionalAttrs (group != null) {inherit group;})
    // {
      inherit name url;
      method = "GET";
      interval = "60s";
      timeout = "10s";
      conditions =
        status
        ++ extraConditions
        ++ ["[RESPONSE_TIME] < 5000"];
      alerts = [alert];
    }
    // (lib.optionalAttrs insecure {
      client."insecure-skip-verify" = true;
    });

  # ICMP (ping) check. `url` is the host (name or IP) to ping; `max` is the
  # response-time ceiling in ms (LAN defaults to 1000, internet is looser).
  # The icmp:// scheme is required for gatus to treat it as a ping.
  mkPing = {
    name,
    url,
    group ? null,
    alert ? slackAlert,
    max ? "1000",
  }:
    (lib.optionalAttrs (group != null) {inherit group;})
    // {
      inherit name;
      url = "icmp://${url}";
      icmp = {};
      interval = "60s";
      timeout = "10s";
      conditions = ["[RESPONSE_TIME] < ${max}"];
      alerts = [alert];
    };

  # TCP port check. `url` is host:port (the tcp:// scheme is required for gatus to
  # recognise the endpoint as a TCP check).
  mkTcp = {
    name,
    url,
    group ? null,
    alert ? slackAlert,
  }:
    (lib.optionalAttrs (group != null) {inherit group;})
    // {
      inherit name;
      url = "tcp://${url}";
      tcp = {};
      interval = "60s";
      timeout = "10s";
      conditions = ["[RESPONSE_TIME] < 1000"];
      alerts = [alert];
    };

  # --- the grammar gatus accepts, asserted here rather than hoped for ----------
  #
  # Every condition the three helpers above emit has to be a string gatus's own parser
  # accepts, and nothing in this repo can see that parser: a condition gatus dislikes is not
  # a warning, it is gatus exiting 2 at activation, which fails the whole `switch` on the one
  # box whose job is to say when something is broken.  Two activations were lost to it today,
  # with every eval gate green in between, so the vocabulary below is a measurement.
  #
  # MEASURED 2026-11-28 on services1, gatus 5.38.0, the box's own binary and its own
  # generated config, one condition swapped per run:
  #
  #   B=/nix/store/…-gatus-5.38.0/bin/gatus          # `systemctl show gatus.service -p
  #                                                   ExecStart --value` gives it
  #   C=$(systemctl show gatus.service -p Environment --value | tr ' ' '\n' \
  #        | sed -n 's/^GATUS_CONFIG_PATH=//p')       # the config file, from the unit
  #   sed "s|'<the live condition>'|'<candidate>'|" "$C" > /tmp/q.yaml
  #   GATUS_CONFIG_PATH=/tmp/q.yaml timeout 4 "$B" 2>&1 | grep -m1 "invalid condition"
  #
  # accepted: ==  !=  >  <  >=  <=        keys `[BODY]` and `{BODY}` both parse, and
  #           `pat(*"stale":null*)` as a value (the lease row, running for weeks)
  # refused:  =~  !~  ~                   `invalid condition format: does not match
  #           '<VALUE> <COMPARATOR> <VALUE>'`
  #
  # **The first probe said the opposite, and was wrong for a full deploy.** It passed
  # `--config /tmp/x.yaml`, which this binary has no such flag for — the unit sets
  # `GATUS_CONFIG_PATH` — so the binary read something else and every candidate came back
  # "no complaint". The tell was that the probe could not reproduce the failure already in
  # the journal. A probe that cannot fail is not a measurement, and the sentence belongs
  # here because the trap is generic: verify the harness on the known-bad case before
  # believing it on the unknown one.
  #
  # MEASURED 2026-12-03 on services1, same binary, against a target that answers
  # **403**, one endpoint per condition (a probe that cannot fail is not a
  # measurement, so the control row is `== 403`, which came back true):
  #
  #   `[STATUS] == 403`                       true    control
  #   `[STATUS] >= 200` + `[STATUS] < 300`    false   two entries AND correctly
  #   `[STATUS] < 1000`                       true    numbers compare *numerically*
  #   `[STATUS] >= 200 && [STATUS] < 300`     **true**  must be false
  #   `[STATUS] == 200 || [STATUS] == 403`    **false** must be true
  #
  # So **a condition holding `&&` or `||` is neither refused nor evaluated**: gatus
  # validates it, compares the value as a *string* against the whole tail of the
  # string, and moves on.  `>= 200 && …` is therefore true for every status whose
  # first digit sorts after `2` — 403, 502, everything — and this repo's own default
  # `"[STATUS] >= 200 && [STATUS] < 300"` was that row for its whole life, which is
  # why a switch-gui outage of 5 h 30 min (2026-12-03, `https://switch.int…/healthz`
  # answering **502** while gatus logged `success=true`) produced no message: the
  # door's own access log has gatus's request and its 502, and gatus's log has
  # `success=true` one second later.  Every "down" gatus had ever reported on an
  # HTTP row was a connection failure or a timeout, never a status code.
  #
  # Two consequences, both enforced below rather than trusted: AND-ing is done by
  # writing separate entries (the row above proves it works), and the grammar check
  # now demands *exactly* three tokens, so a compound condition cannot be written
  # at all.  `machines/services1/services/gatus.nix`'s header has the one-off
  # harness this was measured with.
  #
  # So the rule is that vocabulary, spelled without a regex on purpose: exactly
  # three space-separated tokens, the first a key in `[ ]` or `{ }`, the second one
  # of the six comparators above, a non-empty third, and no backslash anywhere in the string — a
  # backslash is the signature of the other fault today, `''"[BODY] =~ \"cards\""''`, which
  # Nix renders to the YAML scalar `"[BODY] =~ \"cards\""`: a condition that *begins with a
  # quote character*. `builtins.match` is not used because this pinned Nix refuses `\]` as
  # an invalid regular expression (measured the same day while writing this), and a guard
  # whose own syntax is the surprise is a bad trade.
  #
  # WHAT IT DOES NOT PROVE: that the *value* means anything to gatus, that the endpoint's URL
  # answers, or that `cards` is the substring worth pinning. It is a grammar check over the
  # vocabulary above, and the run-time facts stay in gatus's own log.
  comparators = ["==" "!=" ">=" "<=" ">" "<"];
  goodCondition = c: let
    parts = lib.strings.splitString " " c;
    key = builtins.head parts;
    bracketed =
      (lib.strings.hasPrefix "[" key && lib.strings.hasSuffix "]" key)
      || (lib.strings.hasPrefix "{" key && lib.strings.hasSuffix "}" key);
  in
    builtins.length parts
    == 3
    && bracketed
    && builtins.elem (builtins.elemAt parts 1) comparators
    && builtins.elemAt parts 2 != ""
    && !lib.strings.hasInfix "\\" c;
  conditionProblems = builtins.concatMap (e: map (c: "${e.name}: `${c}`") (bad e)) list;
  bad = e: builtins.filter (c: !goodCondition c) e.conditions;

  list = [
    # --- Infrastructure ----------------------------------------------
    # The machines themselves.  gatus now runs on services1, so the check that is
    # worth having is the *other* box: services2, whose RAM is strata's and whose
    # own status dashboard is what survives the engine thrashing (see
    # machines/services1/services/gatus.nix for the trade-off).  A ping of the box
    # gatus lives on can only ever catch a hung nginx, never a dead box, so the
    # Services1 entry that used to be here is gone rather than kept as a check
    # that can never fail.
    (mkPing {
      name = "Services2";
      url = HOSTS.services2;
      group = "Infrastructure";
    })
    (mkPing {
      name = "Aibox";
      url = HOSTS.aibox;
      group = "Infrastructure";
    })
    (mkPing {
      name = "Router";
      url = HOSTS.router;
      group = "Infrastructure";
    })

    # The router's DHCP lease table, because the page can be broken while every name
    # on the board is green: `network-status` answers 503 on `/api/leases` with the
    # file's own errno when it cannot read `/var/lib/dnsmasq/dnsmasq.leases`, and that
    # is a **permission on one file**, invisible to a check of the vhost or of the
    # process.  Measured 2026-11-21: a `systemctl restart dnsmasq` chowned the file
    # `root:root`, the re-grant's inotify trigger was missed, and the page was 503
    # for 3 h 30 min — the box's own `lease-reader-watch` was red the whole time and
    # nothing told anyone, because Prometheus's `ServiceFailed` rule has no receiver
    # (`machines/services1/services/observability.nix`).  So this row is the receiver
    # for that one fault, over the channel that already exists.
    #
    # failure-threshold 6 (~6 min at 60 s) on purpose: `machines/gw/lease-reader.nix`
    # now re-grants the group from its own 5-minute check, so a single lost event
    # heals by itself and must not page — what pages is a channel still broken after
    # that, which is the case nobody can fix without being told.
    #
    # The second condition is the other half, and the reason this is not just an HTTP
    # check: a **200 with a dead writer** is the 2026-10-28 shape (the file replaced
    # under dnsmasq's open descriptor, every row lapsed, the page plausible). `stale`
    # is `network-status`'s own verdict on that (`crates/network-status/src/leases.rs`
    # is its only definition) and `null` is the healthy value; `pat()` is gatus's
    # pattern function (`[BODY] == pat(*…*)`, `config/endpoint`'s `pat(` prefix).
    (mkHttp {
      name = "Router lease table (network-info)";
      url = "http://${HOSTS.router}:8091/api/leases";
      group = "Infrastructure";
      extraConditions = [
        ''[BODY] == pat(*"stale":null*)''
      ];
      alert =
        slackAlert
        // {
          failure-threshold = 6;
          success-threshold = 2;
        };
    })
    (mkPing {
      name = "NAS2";
      url = HOSTS.nas;
      group = "Infrastructure";
    })

    # --- Inference --------------------------------------------------
    # Three engines, three boxes, three GPU backends — and until 2026-11-15 none of them
    # had a check here, which is why two of them went down during a whole-network upgrade
    # and nothing said so. Both failures had **zero failed units**: activation restarted
    # the engine into new NVIDIA user-space while the old kernel module was still loaded,
    # so the unit neither crashed nor reported — it just could not reach the card, and the
    # endpoint 502'd until a reboot (measured 2026-11-15, on the whole-network upgrade; the
    # unit-level guard is `common/gpu-driver-match.nix`). The lesson is that for an inference box the *endpoint*
    # is the only thing that can tell you the engine is serving: a unit state, a port
    # listening, or a healthy generation all fail to distinguish "loading" from "cannot see
    # the GPU". `/health` on each, not `/`: llama.cpp's UI is gzipped into the binary and
    # `/` answers oddly to a client that sends no `Accept-Encoding: gzip`
    # (`machines/services3/README.md`).
    #
    # `ai.int.leighhack.org` / `ai.leighhack.org` are deliberately **absent**. They proxy to
    # `aibox`'s llama.cpp fork, and `machines/aibox/strata.nix` clears that unit's
    # `wantedBy` because its ~33 GB of GTT and strata's arena cannot be resident at once —
    # so those two names answer 502 as the designed steady state while strata owns the box.
    # A check that is red by design is worse than no check: it trains everyone to ignore the
    # board. Adding them means first giving the check a stated expectation; that is open in
    # `docs/follow-ups.md`.
    (mkHttp {
      name = "Strata (services2, CUDA)";
      url = "https://strata-services2.int.leighhack.org/health";
      group = "Inference";
      alert = slowStartSlackAlert;
    })
    (mkHttp {
      name = "Strata (aibox, HIP)";
      url = "https://strata-aibox.int.leighhack.org/health";
      group = "Inference";
      alert = slowStartSlackAlert;
    })
    (mkHttp {
      name = "Strata (services3, CUDA sm_61)";
      url = "https://strata-services3.int.leighhack.org/health";
      group = "Inference";
      alert = slowStartSlackAlert;
    })
    # Whisper is on the voice path, so its absence from the board was the gap that
    # mattered: `voice-assistant` dials `aibox:8082` for every utterance and had no check,
    # so "the assistant stopped understanding me" was a journal read rather than a red
    # row.  `/health` is a cheap static answer, and the model is already loaded at start.
    (mkHttp {
      name = "Whisper (aibox, CPU)";
      url = "https://whisper.int.leighhack.org/health";
      group = "Inference";
    })
    # The voice gateway's own `/health` is one JSON line and answers even with the bot's
    # ask socket down — which is the useful distinction: **deaf** (whisper unreachable,
    # this row red via the Whisper row above) and **mute** (the agent socket down, this row
    # green and `errors` climbing in `/status.json`) are different incidents with different
    # fixes, and a check that conflates them tells you neither.
    (mkHttp {
      name = "Voice assistant (services1)";
      url = "https://voice.int.leighhack.org/health";
    })
    # The inference inventory's **feed**, not its page: `/state` is the same facts as JSON
    # and is what a machine reads, so this is the row that catches the failure a green page
    # hides — a hub that renders a stale snapshot happily forever because its prober died.
    # It answers **503 until the first pass completes** (`crates/llm-hub/src/main.rs`), so
    # the expected green means "a probe has run since boot", and the 5-min timer's own
    # accuracy plus a 60 s check interval leaves a fresh boot a couple of minutes of red.
    # `extraConditions` pins the shape, because a state file whose `cards` array vanished
    # would still be a 200 and an empty page would look like a fleet that runs nothing. The
    # spelling is the measured one: `pat()` with `==`, quoted like the lease row's value, and
    # no `=~` — gatus has no such comparator. See the grammar block above `list` for the
    # measurement, the two activations this cost, and the probe that got it wrong first.
    (mkHttp {
      name = "LLM router (gw, /state)";
      url = "https://llm.int.leighhack.org/state";
      group = "Inference";
      extraConditions = [''[BODY] == pat(*"cards"*)''];
    })

    # --- Top-level ---------------------------------------------------
    (mkHttp {
      name = "Leigh Hackspace Website";
      url = "https://leighhack.org";
    })
    (mkPing {
      name = "Google DNS";
      url = "8.8.8.8";
      max = "3000";
    })
    (mkHttp {
      name = "Authentik";
      url = "https://id.leighhack.org";
    })
    # kuma accepted 200 or a 302 login-redirect here. gatus follows
    # redirects by default (reports the final status), so a 302 ->
    # /login lands on 200 and this condition is correct. (gatus's
    # condition DSL has no ||, so we can't express "200 or 302" directly.)
    (mkHttp {
      name = "Home Assistant";
      url = "https://ha.int.leighhack.org";
      status = ["[STATUS] == 200"];
    })

    # The door's feed, not the door's web page.  `doors.int` being green says nothing about whether
    # the latch will move when the space closes: measured 2026-12-01, the backend's single WebSocket to
    # Home Assistant had been open and silent for 9.7 days, the app and the site were healthy, Slack
    # still announced every Open and Close, and 12 of the 17 opens and closes in Home Assistant's own
    # history never reached the door (`docs/home-assistant-on-services1-2026-11-16.md`, "The door's
    # feed").  `/healthz` is the backend's own verdict on the two things that have to be true — the
    # subscription is confirmed and answering, and at least one door device is connected to be told —
    # and it answers 503 when either is not, which is the only signal that distinguishes "nobody opened
    # the space today" from "nothing can hear anything".
    #
    # Debounced to ~4 minutes because a Home Assistant restart legitimately takes the feed down for a
    # minute (the backend reaps within 70 s of silence and reconnects in 5), and paging for that would
    # be the alert that teaches everyone to ignore the door one.
    (mkHttp {
      # Plain ASCII on purpose: gatus derives the endpoint's *key* from this name, and it is the only
      # one of the 42 whose name is not — `→` survives in the dashboard but has to be percent-encoded in
      # every API path and filter that wants to say which endpoint it is talking about.
      name = "Door entry feed (Home Assistant to latch)";
      url = "http://${HOSTS.services1}:8472/healthz";
      group = "Infrastructure";
      status = ["[STATUS] == 200"];
      extraConditions = [
        ''[BODY] == pat(*"status":"ok"*)''
      ];
      alert =
        slackAlert
        // {
          failure-threshold = 4;
          success-threshold = 2;
        };
    })
    (mkTcp {
      name = "NAS2 (SSH)";
      url = "${HOSTS.nas}:22";
    })
    (mkHttp {
      name = "Monster Web UI";
      url = "https://monster.int.leighhack.org";
    })
    (mkHttp {
      name = "Zigbee2MQTT";
      url = "https://zigbee2mqtt.int.leighhack.org/";
    })
    (mkHttp {
      name = "User Tweaker";
      url = "https://user-tweaker.leighhack.org/metrics";
      status = ["[STATUS] == 200"];
    })
    (mkHttp {
      name = "Access API";
      url = "https://access-api.int.leighhack.org/health";
    })
    (mkHttp {
      name = "Hackspace API";
      url = "https://api.leighhack.org/health";
      status = ["[STATUS] == 200"];
    })
    (mkHttp {
      # services1's own dashboard, on its LAN name. It used to be
      # `https://status.leighhack.org`, a check that had never once been green: the
      # vhost existed on the origin and the door, the DigitalOcean record never did,
      # so gatus dialled a name that is NXDOMAIN for every resolver on the internet
      # (`docs/follow-ups.md` had it as "red since the day it was written", and the
      # two vhosts and this URL were deleted together on 2026-11-16).
      name = "Status Dashboard";
      url = "https://services1-status.int.leighhack.org";
    })
    (mkHttp {
      name = "Gatus";
      url = "https://gatus.int.leighhack.org";
    })
    (mkHttp {
      name = "Prometheus";
      url = "https://prometheus.int.leighhack.org";
    })
    (mkHttp {
      name = "Grafana";
      url = "https://grafana.int.leighhack.org";
    })
    (mkHttp {
      name = "Door Entry Management System";
      url = "https://doors.leighhack.org";
    })
    # The public filestore name, checked from inside the building out through the
    # WAN and back in — which is the whole point of it existing.  A public vhost with
    # no DNS record passes every gate in this repo (`docs/follow-ups.md`, closed
    # 2026-11-16 after two `status.*` names sat NXDOMAIN for months, and
    # `docs/network-upgrade-runbook.md` has the lesson); the one thing that finds one
    # is something dialling the name, so the name gets dialled.  Red here means the
    # record, the certificate, the door, the origin or the app is down, in that order
    # of likelihood — and a 200 on `/` is only the SPA, not a logged-in session.
    (mkHttp {
      name = "Filestore (public)";
      url = "https://filestore.leighhack.org";
    })
    # kuma "ignore TLS" was set on this one.
    (mkHttp {
      name = "Unifi Controller";
      url = "https://${HOSTS.services1}:8443";
      insecure = true;
    })

    # --- Fabrication -----------------------------------------------
    (mkHttp {
      name = "3D-1";
      url = "http://3d-1.int.leighhack.org";
      group = "Fabrication";
    })
    (mkHttp {
      name = "3D-2";
      url = "http://3d-2.int.leighhack.org";
      group = "Fabrication";
    })
    (mkHttp {
      name = "3D-3";
      url = "http://3d-3.int.leighhack.org";
      group = "Fabrication";
    })

    # --- Cameras ---------------------------------------------------
    # Frigate is a service on services1, so it keeps the standard alert;
    # everything below is a camera on WiFi and uses the debounced one.
    (mkHttp {
      name = "Frigate";
      url = "https://frigate.int.leighhack.org";
      group = "Cameras";
    })
    # `cam1` (the rack corridor) is **not monitored**, on purpose, since 2026-11-23.
    # The request was "stop alerting on it", and the check log backed it: over the
    # seven days to 2026-11-23, 3662 of its 10913 checks failed — 33 % — in 28 runs
    # of 5+ consecutive failures (each one a Slack *down* plus a *resolved*) sitting
    # between runs of 386, 683, 709 and 710 consecutive failures, i.e. days offline.
    # A page that is correct every time and ignored because of how often it fires is
    # no signal, and this one was standing in for nothing: what cam1 is *for* is its
    # picture, and `rack_corridor`'s state is visible in Frigate and as HA's
    # `camera.rack_corridor` entity, which is where anyone who cares would look.
    # Only the ICMP page went away — the MAC-pinned reservation in
    # `common/dns-records.nix`, the `cam1.int` name and frigate's `ffmpeg:` feed are
    # untouched, because it is still a device on VLAN 226.  It is not *fixed*, and
    # its faults (including the anonymous RTSP) are still open: `cameras/README.md`
    # fault 13 and `docs/follow-ups.md` §Cameras.  Re-add an `mkPing` row here if the
    # device is repaired or replaced with something worth watching.
    (mkPing {
      name = "Cam 9 - Social Space";
      url = "cam9.int.leighhack.org";
      group = "Cameras";
      alert = flappingSlackAlert;
    })
    (mkPing {
      name = "Main Space";
      url = "main_space.int.leighhack.org";
      group = "Cameras";
      alert = flappingSlackAlert;
    })
    (mkPing {
      name = "Cam 5 - Pi Room";
      url = "cam5.int.leighhack.org";
      group = "Cameras";
      alert = flappingSlackAlert;
    })
    # cam8 had no row until 2026-12-05: it shares cam5's multi-day off-air
    # history (docs/follow-ups.md) and nothing was watching it.
    (mkPing {
      name = "Cam 8 - Main Space";
      url = "cam8.int.leighhack.org";
      group = "Cameras";
      alert = flappingSlackAlert;
    })
    (mkPing {
      name = "Workshop";
      url = "workshop.int.leighhack.org";
      group = "Cameras";
      alert = flappingSlackAlert;
    })
    (mkHttp {
      name = "Woodwork";
      url = "http://woodwork.int.leighhack.org";
      group = "Cameras";
      alert = flappingSlackAlert;
    })

    # --- Network Switches ------------------------------------------
    # The ProCurve core switch's GUI (switch-gui).  Checked on `/healthz`, not
    # `/`: an unauthenticated request to the app is a 302 into authentik, which
    # the default "any 2xx" condition would read as down.  `/healthz` is the
    # one route that is public by design.
    (mkHttp {
      name = "Core Switch GUI";
      url = "https://switch.int.leighhack.org/healthz";
      group = "Network Switches";
    })
    (mkPing {
      name = "Switch1";
      url = HOSTS.switch1;
      group = "Network Switches";
    })
    (mkPing {
      name = "Switch2";
      url = HOSTS.switch2;
      group = "Network Switches";
    })
    (mkPing {
      name = "Switch3";
      url = HOSTS.switch3;
      group = "Network Switches";
    })
  ];
in
  # The gate itself: a condition gatus would refuse is refused here, at *eval*, on every box
  # that reads this table (services1's gatus module and its monitoring module both import it,
  # and so does `nix flake check`), instead of at activation on the one box whose job is to
  # say when something is broken.
  assert conditionProblems == []; {
    inherit httpsHost;
    inherit list;
    # The grammar above, exported so a caller can print the problems instead of taking the
    # throw, and so the predicate can be tested against a string directly.
    inherit bad;
    inherit comparators;
    inherit conditionProblems;
    inherit goodCondition;
  }
