# UniFi OS Server — the appliance Ubiquiti now recommends for self-hosted
# Network controllers, run as a privileged podman container.
#
# This is a *trial* install, deliberately run alongside the existing
# `unifi`/`unifi-db` containers (machines/services1/services/unifi.nix) rather
# than in their place: every host port is offset so both controllers can be up
# at once, and nothing here touches /srv/unifi or /srv/unifi-db.  Rollback is
# `nixos-rebuild switch` without this file imported.
#
# What the artifact actually is, why the ports are what they are, and the
# in-container quirks the drop-ins below work around: docs/unifi-os-server.md.
# The runtime contract (env vars, state subdirs, drop-ins) follows
# github.com/rcambrj/unifi-os-server (MIT), which is the reference NixOS
# packaging; the extraction here is our own because it needs two tools, not
# binwalk.
#
# The image is Ubiquiti's, unfree, and *older* than the controller it is meant
# to replace: it ships Network Application 10.5.67 and MongoDB 3.6, while
# services1 runs 10.6.106 on MongoDB 4.4.  Bumping it is a manual step inside
# the container (see the doc) — the .deb Ubiquiti publishes as "for UniFi OS"
# is the update payload, and that is the other file in unify.tmp.
{
  config,
  lib,
  pkgs,
  CRANE,
  ...
}: let
  mkOriginVhost = import ../../../common/nginx/origin-vhost.nix {inherit lib;};

  # Pin: the installer is a self-extracting ELF with the payload as a zip at
  # offset 4751312; `image.tar` is one member of it.  Both hashes below are
  # content hashes of Ubiquiti's bytes, so a silent vendor re-upload fails the
  # build rather than the migration.
  installerVersion = "5.1.42";
  imageVersion = "c9603dec9010";

  uosInstaller = pkgs.fetchurl {
    url = "https://fw-download.ubnt.com/data/unifi-os-server/5172-linux-x64-5.1.42-12e9e3cf-8f8b-4e54-928c-76b80a10c8a4.42-x64";
    sha256 = "sha256-9hEek5akLHQBb13emwH770hqb+ae/hN5Nebji3wi+U0=";
  };

  # The OCI archive, out of the installer.  bsdtar reads the zip through the
  # ELF prefix by finding the central directory, so this is a single member
  # extraction and needs no carving tool; it produces bytes identical to an
  # independent inflate of the same entry (sha256 b0a3e0a3fc2d…).
  uosImage = pkgs.stdenvNoCC.mkDerivation {
    pname = "unifi-os-server-image";
    version = installerVersion;
    src = uosInstaller;
    nativeBuildInputs = [pkgs.libarchive];
    dontUnpack = true;
    dontFixup = true;
    installPhase = ''
      runHook preInstall
      mkdir -p $out
      bsdtar -xf "$src" image.tar
      mv image.tar $out/image.tar
      runHook postInstall
    '';
    # The image name the archive carries, and what `podman load` registers.
    passthru.imageTag = "uosserver:${imageVersion}";
  };

  stateDir = "/srv/unifi-os-server";
  cfg = config.infra.unifiWatchdog;

  # The guard for the wedge that never recovers: what a wedged JVM looks like,
  # and the two measurements every default here is calibrated against, are
  # docs/unifi-os-server.md §the 27117 wedge.
  unifiWatchdog = CRANE.crate {
    pname = "unifi-watchdog";
    version = "0.1.0";
    member = "unifi-watchdog";
  };

  # The appliance runs systemd as PID 1 and its units assume a plain Debian
  # host, which a container is not.  These are the four that actually bite, as
  # drop-ins mounted into the container's /etc/systemd/system.
  fakeNtpService = pkgs.writeText "uos-fake-ntp.service" ''
    [Unit]
    Description=Fake NTP service for UniFi OS Server timedatectl checks

    [Service]
    Type=oneshot
    ExecStart=/bin/true
    RemainAfterExit=yes

    [Install]
    WantedBy=multi-user.target
  '';

  fakeNtpList = pkgs.writeText "uos-fake-ntp.list" ''
    unifi-os-server-fake-ntp.service
  '';

  # unifi-core refuses to start if its config dir is not there, and wants the
  # clock "synchronised", which a container does not have.
  ucorePreStart = pkgs.writeText "uos-unifi-core-prestart.conf" ''
    [Unit]
    Wants=unifi-os-server-fake-ntp.service
    After=unifi-os-server-fake-ntp.service

    [Service]
    ExecStartPre=-/bin/mkdir -p /data/unifi-core/config/http
  '';

  nginxPreStart = pkgs.writeText "uos-nginx-prestart.conf" ''
    [Service]
    ExecStartPre=-/bin/mkdir -p /var/log/nginx
  '';

  # mongodb's datadir is a bind mount, so it arrives owned by whoever made it
  # on the host rather than by the in-container mongodb user.
  mongoPreStart = pkgs.writeText "uos-mongodb-prestart.conf" ''
    [Service]
    ExecStartPre=+/bin/bash -c "mkdir -p /var/log/mongodb && chown mongodb:mongodb /var/log/mongodb /var/lib/mongodb"
  '';

  # The Network Application's stop timeout, shortened from the vendor's 15 min.
  #
  # `unifi.service` ships `TimeoutStopUSec=15min`, and a wedged JVM cannot honour
  # a SIGTERM: its shutdown hook needs the same application-wide MongoDB lock the
  # wedged `mongo-db` thread holds, so the unit sits in `deactivating`
  # (`SubState=stop-sigterm`) until systemd escalates to SIGKILL a quarter of an
  # hour later. Measured on 2026-12-04: of a 9m32s restart, **8m33s was nothing
  # but this timeout** — and 8080 stopped answering the moment SIGTERM arrived,
  # so every device was unable to inform for that whole window.
  #
  # 60s bounds the worst case for *any* restart, planned or not. It does not fix
  # the wedge — the driver state still needs a process restart to clear, which is
  # what the timer below performs — it only stops that restart costing 15 minutes.
  unifiStopTimeout = pkgs.writeText "uos-unifi-stop-timeout.conf" ''
    [Service]
    # SIGKILL 60s after SIGTERM rather than the vendor's 900s: the shutdown hook
    # deadlocks on the wedged lock, so the wait buys nothing and costs the network
    # its inform endpoint the entire time.
    TimeoutStopSec=60s
  '';

  stateSubdirs = [
    "persistent"
    "data"
    "srv"
    "unifi"
    "mongodb"
    "log"
    "rabbitmq-ssl"
  ];

  # CUT OVER 2026-10-14: the appliance now owns the real ports and the old
  # controller is parked (see the `autoStart` overrides at the bottom).
  #
  # This is not cosmetic.  Devices are told to inform
  # `http://10.3.1.20:8080/inform`, and `system_ip` is 10.3.1.20 for both
  # controllers, so whichever process holds host 8080 owns the network.  While
  # the appliance published 18080 instead it was healthy but stone deaf: its
  # server.log had zero inform hits and every AP showed offline.  Only one of
  # the two can ever hold 8080, which is why the migration ends here rather
  # than with both running.
  #
  # 443 stays at 11443 because host 443 belongs to nginx; the old
  # `unifi-admin.int` vhost still points at 127.0.0.1:8443, which is now the
  # appliance's controller UI.
  portMappings = [
    "11443:443" # UniFi OS web UI
    "8080:8080" # device inform
    "8443:8443" # controller HTTPS
    "6789:6789" # mobile speed test
    "8880:8880" # captive portal HTTP
    "8843:8843" # captive portal HTTPS
    "28082:28082" # device support files
    "5671:5671" # traffic-flow logging
    "3478:3478/udp" # STUN
    "10001:10001/udp" # device discovery
  ];
in {
  options.infra.unifiWatchdog = {
    enable =
      lib.mkEnableOption "the MongoDB-wedge timer over the appliance's JVM"
      // {
        # On by declaration, because a guard nobody remembered to enable is the
        # reason the 2026-12-04 wedge ran for 23.5 h: the incident was not missed
        # for lack of a check, it was missed for lack of a check that could see it.
        default = true;
      };
    interval = lib.mkOption {
      type = lib.types.str;
      default = "5m";
      description = "How often the timer re-checks. Bound the worst case of a burned core by this.";
    };
    threadPct = lib.mkOption {
      type = lib.types.numbers.between 0.0 800.0;
      default = 90;
      description = "Percent of one core above which a thread of the watched class is 'spinning'.";
    };
    maxThreads = lib.mkOption {
      type = lib.types.ints.positive;
      default = 16;
      description = "How many live threads of the watched name count as a pile-up (healthy: 1; wedged: 236).";
    };
    samples = lib.mkOption {
      type = lib.types.ints.between 2 32;
      default = 3;
      description = "Snapshots per window; 'sustained' means samples-1 consecutive intervals.";
    };
    sampleInterval = lib.mkOption {
      type = lib.types.ints.positive;
      default = 5;
      description = "Seconds between snapshots inside one window — distinct from `interval`, the timer's period.";
    };
    heal = {
      enable =
        lib.mkEnableOption "restarting the in-container Network Application when wedged"
        // {
          # Deliberately on: the wedge does not self-clear, so an alert with no
          # repair is a pager at 3am to run the one command this can run. The
          # restart is what the 2026-12-04 incident needed, it is bounded by
          # `minInterval` and by the `TimeoutStopSec=60s` drop-in above, and a
          # device session drop of ~1 min beats a core lost indefinitely.
          default = true;
        };
      minInterval = lib.mkOption {
        type = lib.types.ints.positive;
        default = 3600;
        description = "Seconds between allowed heals — the bound on cycling a live controller.";
      };
    };
  };
  config = {
    systemd.tmpfiles.rules =
      ["d ${stateDir} 0755 root root -"]
      ++ map (d: "d ${stateDir}/${d} 0755 root root -") stateSubdirs;

    virtualisation.oci-containers.containers.unifi-os-server = {
      image = uosImage.passthru.imageTag;
      imageFile = "${uosImage}/image.tar";
      autoStart = true;
      privileged = true;
      ports = portMappings;

      # What the installer would have set on a real appliance.  APP_MODEL and
      # PRODUCT_NAME are what unifi-core keys its whole product shape off;
      # getting them wrong gives a container that boots and serves nothing.
      environment = {
        APP_MODEL = "UOSSERVER";
        APP_VERSION = installerVersion;
        PRODUCT_NAME = "uosserver";
        UOS_SERVER_VERSION = installerVersion;
        FIRMWARE_PLATFORM = "linux-x64";
      };

      volumes = [
        "${stateDir}/persistent:/persistent"
        "${stateDir}/log:/var/log"
        "${stateDir}/data:/data"
        "${stateDir}/srv:/srv"
        "${stateDir}/unifi:/var/lib/unifi"
        "${stateDir}/mongodb:/var/lib/mongodb"
        "${stateDir}/rabbitmq-ssl:/etc/rabbitmq/ssl"
        "${fakeNtpService}:/etc/systemd/system/unifi-os-server-fake-ntp.service:ro"
        "${fakeNtpList}:/etc/systemd/ntp-units.d/unifi-os-server-fake-ntp.list:ro"
        "${ucorePreStart}:/etc/systemd/system/unifi-core.service.d/prestart-fix.conf:ro"
        "${nginxPreStart}:/etc/systemd/system/nginx.service.d/prestart-fix.conf:ro"
        "${mongoPreStart}:/etc/systemd/system/mongodb.service.d/prestart-fix.conf:ro"
        "${unifiStopTimeout}:/etc/systemd/system/unifi.service.d/stop-timeout.conf:ro"
      ];

      extraOptions = [
        "--systemd=always"
        "--add-host=host.docker.internal:host-gateway"
        "--pids-limit=8192"
      ];
    };

    systemd.services.podman-unifi-os-server = {
      # A new image means the container is recreated, which is the only way to
      # act on a version bump.
      restartTriggers = [uosImage];

      # The appliance's identity: a UUID it stores in /data, and the address it
      # hands devices as their inform URL.  The UUID is derived from
      # /etc/machine-id rather than random so a rebuilt container keeps the same
      # identity, and pre-created so the setup wizard starts from a known state.
      preStart = lib.mkBefore ''
        uuid_file="${stateDir}/data/uos_uuid"
        if ! grep -qP '^[0-9a-f]{8}-[0-9a-f]{4}-5' "$uuid_file" 2>/dev/null; then
          ${pkgs.util-linux}/bin/uuidgen -s -n @dns -N "$(cat /etc/machine-id)" > "$uuid_file"
        fi

        system_properties="${stateDir}/unifi/system.properties"
        system_ip=10.3.1.20
        if [ -s "$system_properties" ]; then
          if ${pkgs.gnugrep}/bin/grep -q '^system_ip=' "$system_properties"; then
            ${pkgs.gnused}/bin/sed -i "s|^system_ip=.*|system_ip=$system_ip|" "$system_properties"
          else
            printf '\n%s\n' "system_ip=$system_ip" >> "$system_properties"
          fi
        else
          printf 'system_ip=%s\n' "$system_ip" > "$system_properties"
        fi
      '';
    };

    # The controller's UI, on the name it has always had.
    #
    # This vhost used to live in ./unifi.nix and proxy to the old controller's
    # 8443.  It moved here with the controller: the file that owns the controller
    # owns its front door.  Two things about it are load-bearing:
    #
    #   * `websockets` — the UI opens `wss://<window.location.host>/proxy/network/ws`,
    #     so through a proxy it needs the Upgrade dance or the dashboard never
    #     updates.  (`/proxy/network/ws` answers 401 on the appliance, which is how
    #     it was identified: every other path is the SPA's catch-all 200.)
    #   * long timeouts — nginx's 60 s proxy_read_timeout otherwise drops an idle
    #     websocket and the UI silently stops updating until you reload.
    #
    # Upstream TLS is the appliance's own self-signed cert; nginx neither verifies
    # it nor sends SNI, which is the default and is what we want.  Passing the
    # client's Host through (which `recommendedProxySettings` does) is fine: the
    # appliance answers 200 for any Host, so there is no host-validation trap here.
    services.nginx.virtualHosts = {
      "unifi-admin.int.leighhack.org" = mkOriginVhost {
        proxyPass = "https://127.0.0.1:11443";
        websockets = true;
        timeouts = "3600s";
      };
    };

    # The wedge guard.
    #
    # `crates/unifi-watchdog` reads `/proc/<java>/task/*` on this box and asks the
    # one question no other check can: is a single thread of the watched class
    # pinned at ~100 % of a core *while* its own pool queues behind it? That is a
    # lock that will never be released, and it is invisible to every other probe on
    # the board — the container is `Up`, `mongod` answers `ping`, `/inform` returns
    # `200` in a millisecond and the UI loads, while one core is gone for good
    # (measured: 97.9 % for 23.5 h, 228 workers `BLOCKED`).
    #
    # What it watches, and the numbers every default below is calibrated against,
    # are docs/unifi-os-server.md §the 27117 wedge; changing a threshold without
    # re-reading those two rows is how a guard starts restarting a healthy
    # controller.

    systemd.services.unifi-watchdog = lib.mkIf cfg.enable {
      description = "Restart the UniFi Network Application when its MongoDB thread wedges";
      requires = ["podman-unifi-os-server.service"];
      after = ["podman-unifi-os-server.service"];
      # Root, because `heal` shells out to root's podman. It reads only world-
      # readable files under /proc, so nothing here needs a secret, and the
      # command it runs is fixed text from this file, not a shell string.
      serviceConfig = {
        Type = "oneshot";
        User = "root";
        StateDirectory = "unifi-watchdog";
        ExecStart = lib.escapeShellArgs (
          [
            "${unifiWatchdog}/bin/unifi-watchdog"
            (
              if cfg.heal.enable
              then "heal"
              else "check"
            )
            "--thread-pct"
            (toString cfg.threadPct)
            "--max-threads"
            (toString cfg.maxThreads)
            "--samples"
            (toString cfg.samples)
            "--interval"
            (toString cfg.sampleInterval)
            "--min-interval"
            (toString cfg.heal.minInterval)
            "--state-file"
            "/var/lib/unifi-watchdog/last-heal"
          ]
          ++ lib.optionals cfg.heal.enable [
            # The container's own unit name, `unifi`, is appliance state — the same
            # fact `uos runnable` and the pre-start drop-ins already assume. No
            # shell is involved, so there is no quoting trap; `--dry-run` on the
            # CLI prints exactly this argv and runs nothing.
            "--restart-command"
            "${pkgs.podman}/bin/podman"
            "--restart-arg"
            "exec"
            "--restart-arg"
            "unifi-os-server"
            "--restart-arg"
            "systemctl"
            "--restart-arg"
            "restart"
            "--restart-arg"
            "unifi"
          ]
        );
        # The CLI bounds its own child, but a `systemctl restart` already talking
        # to in-container systemd is a grandchild this program cannot reap; the
        # unit's timeout is the backstop. Matches the app's own start budget.
        TimeoutStartSec = "15min";
      };
    };

    systemd.timers.unifi-watchdog = lib.mkIf cfg.enable {
      wantedBy = ["timers.target"];
      timerConfig = {
        # Not `Persistent`: a missed check while the box was down must not fire a
        # restart the moment it boots, before the appliance has had its own chance
        # to come up.
        OnBootSec = "10m";
        OnUnitActiveSec = cfg.interval;
        RandomizedDelaySec = "30s";
      };
    };

    # The controller this replaced, parked rather than deleted.
    #
    # `autoStart = false` stops the units and keeps them off boot; the containers,
    # their images, /srv/unifi and /srv/unifi-db all stay exactly as they were, so
    # backing out is deleting these two lines and switching again.  Do not "tidy"
    # those directories while this block is here: they are the only way back to a
    # working controller if the appliance ever misbehaves badly.
    virtualisation.oci-containers.containers.unifi.autoStart = lib.mkForce false;
    virtualisation.oci-containers.containers.unifi-db.autoStart = lib.mkForce false;
  };
}
