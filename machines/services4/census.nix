# MODULE — NixOS module; in a machine's module list, never read as data.
#
# `services.census`: run `crates/census` on this box — the flake's network tables as a
# machine-readable document, and that document asked of the live network.
#
# The declaration lives in the flake and the asking lives on a box, which is the split
# AGENTS.md rule 31 mandates: `common/hosts.nix`, `common/dns-records.nix`,
# `common/vlans.nix`, `common/int-dns.nix`, `common/front-door.nix` and
# `common/ssh-known-hosts.nix` can state what the network is supposed to be and
# `common/census-rows.nix` can render the router's own `addn-hosts` files from them, but
# a build cannot ask the running box whether it agrees and an evaluation must not try.
# So the module renders the tables to a store path and a timer asks, recording the
# answer's provenance (which file, which address, which pass) beside it — and keeps the
# last known value with `valueSince` while a check cannot be reached, rather than
# showing a gap.
#
# ## Why this box
#
# `services4` (10.3.1.23, `common/hosts.nix`) is the fleet's unassigned X99: 12 threads
# on an i7-5820K, 414 GiB of NVMe, a gigabit port, an `ipv4 = 10.3.1.23` reservation with
# no IPv6 and no MAC of its own (`common/dns-records.nix`), and — as of
# `machines/services4/default.nix` — exactly one enabled service, its own status page on
# `:8088`. Every other box carries a role the census could disturb: the router answers
# DNS for the network and rule 22 refuses a build there, services1 is the door, `aibox`
# compiles for the fleet, `monster1` runs the print servers. A pass is ~250 parallel UDP
# sends and TCP connects against LAN addresses and finishes in well under a second, which
# is nothing to a switched network and nothing to this box; what it is to this box is a
# job. `docs/services.md` owns which box does what.
#
# ## The two units, and why they are separate
#
# `census-probe.service` + `census-probe.timer` and `census.service` share the crate and
# the state file and share almost nothing else — the shape `docs/llm-hub.md` records for
# `strata`/`llm-hub`, taken because the two jobs fail differently:
#
#   * The probe is a oneshot on a timer. A wedged `curl`, a hung `ssh-keyscan` or a pass
#     that cannot resolve should delay the *next* pass, not take the page down — so it
#     carries `TimeoutStartSec` and, unlike the page, `Restart=always` is absent: a
#     oneshot that failed is a failed unit, and `journalctl -u census-probe` is the
#     record of that, not a restart loop hiding it.
#   * The page is `Restart=always` because it is the thing a person opens *during* the
#     incident, and it opens no sockets: it reads the state file per request
#     (`crates/census/src/serve.rs`), so a pass in progress or a pass that died cannot
#     take it with it. The cost of that split is the race the renderer handles: a file
#     replaced between `open()` and `read()` — `read()` retries once, and a state file
#     that will not parse is answered 503 rather than 500.
#
# Both units are `ProtectSystem=strict`, `IPAddressDeny=any` and `CapabilityBoundingSet=`:
# no privileged ports, no writable `/etc`, no CAP_NET_RAW, no outbound route to a public
# address. `IPAddressAllow=` re-states the `networks` list `common/vlans.nix` yields — the
# same list `machines/gw/network-status.nix` reads for the same reason — so the kernel
# enforces what `crates/census/src/rows.rs::may_dial` already refuses to build a job for.
# That makes the guard two answers to one question rather than one (rule 31's argument
# reversed): if `networks` is wrong, both halves are wrong together, and only the eval-time
# check of that table can say which. Neither unit is `DynamicUser`: both need
# `/var/lib/census` to keep its owner across a reboot, and `User=` above is why that holds
# (the reasoning is at the account, below).
#
# ## The rows file
#
# `common/census-rows.nix` is the helper that translates the tables; this file only
# chooses the inputs and renders. Nothing here re-derives a MAC, an address, a vhost or a
# host key: `recordsHosts`/`intVhostHosts` are `network-tables.nix`'s two `addn-hosts`
# renderings (`machines/gw/dns.nix` starts dnsmasq with exactly those bytes), so a red
# row means the running router and the evaluation this box was built from disagree, not
# that a second copy of a table drifted from the first. `common/check-census-rows.nix`
# refuses the shapes that would make a verdict impossible (a `*.int` name with no door
# row, a host-key row whose `publicKey` has no type, no local prefix) at evaluation time,
# so a broken build is not an unreachable page.
{
  config,
  lib,
  pkgs,
  CRANE,
  ...
}: let
  cfg = config.services.census;

  # The DATA tables, imported the way every module here imports them — a relative path,
  # because the flake is the source of truth and nothing here copies a value out of one.
  HOSTS = import ../../common/hosts.nix;
  RECORDS = import ../../common/dns-records.nix;
  VLANS = import ../../common/vlans.nix;
  INT = import ../../common/int-dns.nix;
  DOOR = import ../../common/front-door.nix {hosts = HOSTS;};
  KEYS = import ../../common/ssh-known-hosts.nix;
  CONFIG = import ../../common/config.nix;
  CENSUS = import ../../common/census-rows.nix;

  # The crate. `sharedCrates` is transitive and hand-maintained
  # (`crates/common-rs/{ctime,json,llm,service,web}`; `docs/building-rust-code.md` owns the two
  # traps, and `crates/census/Cargo.toml` the zero-external-deps rule that keeps this
  # list short). `ctime` is required because `census/src/dial.rs` re-exports
  # `common_ctime::{days_from_civil,epoch_date,parse_gmt}`: omitting it here is invisible to a
  # plain `cargo check` (which reads the real `../common-rs/ctime` path) but breaks the crane
  # `--locked` build, whose source root only carries the named shared crates.
  census = CRANE.crate {
    pname = "census";
    version = "0.1.0";
    member = "census";
    sharedCrates = [ "ctime" "json" "llm" "service" "web" ];
  };

  rows = CENSUS.rows {
    hosts = HOSTS;
    records = RECORDS;
    vlans = VLANS;
    int = INT;
    door = DOOR;
    keys = KEYS;
    zone = CONFIG.LOCAL_DOMAIN;
    sockets = cfg.sockets;
  };

  # One store path, whose *contents* are the tables: changing a reservation, a vhost's
  # ACL or a pinned key changes the path, so the timer's next pass rebuilds nothing and
  # simply asks against new bytes.
  #
  # The units and `just census-jobs`/`census-status` all read it through
  # `/etc/census/rows.json`, not through the store path: that is how every other
  # flake-rendered table on the network is consumed (`machines/gw/dns.nix` starts dnsmasq
  # with `/etc/dnsmasq.d/…` files rendered the same way), it gives the three verbs one
  # path to name without asking systemd what its `ExecStart` was, and activation makes
  # the symlink the current evaluation's bytes — so `readlink -f /etc/census/rows.json`
  # is the exact provenance a verdict rests on, and the page's `source` column names the
  # table a value came from, which is the half that matters when the answer is red.
  #
  # The file is 0444 and holds no secret: `ssh-keyscan`'s public blob, a management MAC
  # and a client-id are what a person on the VLAN can see anyway (`common/ssh-known-hosts.nix`
  # and `common/dns-records.nix` state that reasoning; rule 13 is about what this box
  # must never *print*).
  rowsFile = pkgs.writeText "census-rows.json" (builtins.toJSON rows);
  rowsPath = "/etc/census/rows.json";

  # What both units get: no root, no writable system, no capabilities, no outbound
  # address outside the network's own prefixes.
  #
  # `IPAddressAllow=` is `networks`, so every prefix the code may dial (`rows.rs::may_dial`)
  # is also a kernel allow entry — the two answers to one question `docs/llm-hub.md`
  # argues for: if the list is wrong, both halves are wrong together, and only the
  # eval-time guard on `common/vlans.nix` can say which. `IPAddressDeny=any` is what
  # makes `may_dial` a restatement rather than a hope: a bug that let an out-of-network
  # address through would meet an errno, not a packet on the wire.
  #
  # `RestrictAddressFamilies` is not narrower than AF_INET+AF_INET6+AF_UNIX: the probe
  # dials both families and the page listens on both, and `AF_PACKET`/`AF_NETLINK` are
  # the ones that must be absent. `MemoryDenyWriteExecute` is deliberately **not** set:
  # the probe runs `openssl`, `ssh-keyscan` and `curl`, and a flag that breaks a
  # subprocess turns every `ssh/hostkey/*` and `door/https/*` row red — a finding about
  # the unit, not the network, and one that would read as an outage.
  sharedServiceConfig = {
    User = "census";
    Group = "census";
    StateDirectory = "census";
    ProtectSystem = "strict";
    ProtectHome = true;
    ProtectKernelTunables = true;
    ProtectKernelModules = true;
    ProtectControlGroups = true;
    PrivateTmp = true;
    PrivateDevices = true;
    NoNewPrivileges = true;
    CapabilityBoundingSet = "";
    RestrictAddressFamilies = ["AF_INET" "AF_INET6" "AF_UNIX"];
    RestrictSUIDSGID = true;
    LockPersonality = true;
    IPAddressAllow = rows.networks;
    IPAddressDeny = "any";
    UMask = "0027";
  };

  # The **serving** unit needs one thing the probe does not: loopback. `IPAddressAllow`
  # filters a unit's own sockets in *both* directions, so `IPAddressDeny=any` plus the VLAN
  # prefixes alone leaves the page listening on `0.0.0.0:8087` while a `curl
  # 127.0.0.1:8087` from its own box connects and is never answered. That is how the first
  # deploy was nearly called a wedged server, when Prometheus — dialling from another box,
  # i.e. from a permitted prefix — was scraping it happily the whole time. Read it as:
  # `IPAddressAllow=` is not only an egress list, and a `000` from `curl` on the box itself
  # is this unit, not the process.
  #
  # Loopback is granted to the page only. The probe keeps the narrower set, so nothing that
  # dials on a timer can reach a local socket at all — including this page, which is the
  # point: the census must not be its own evidence.
  serveServiceConfig =
    sharedServiceConfig
    // {
      IPAddressAllow = rows.networks ++ ["127.0.0.0/8" "::1/128"];
    };

  statePath = "/var/lib/census/state.json";
  historyDir = "/var/lib/census";
in {
  options.services.census = {
    enable =
      lib.mkEnableOption ''
        census: the flake's network tables — `common/hosts.nix`,
        `common/dns-records.nix`, `common/vlans.nix`, `common/int-dns.nix`,
        `common/front-door.nix`, `common/ssh-known-hosts.nix` — as a machine-readable
        document, and that document asked of the live network on a timer

      ''
      // {
        # Enabled by the module's import, like `machines/services4/status.nix`: this box
        # is the census's host, so importing the module *is* the decision to run it.
        default = true;
      };

    bind = lib.mkOption {
      type = lib.types.str;
      default = "0.0.0.0";
      description = ''
        The page's bind address. `0.0.0.0` is the fleet's default
        (`common/status-dashboard.nix`, `machines/services4/status.nix`): the point of
        the page is that a person on any VLAN can open it, and it states facts about
        *other* boxes, which nobody on a management VLAN wants behind a host firewall.
        There is no host firewall on these boxes (`common/base.nix` enables none; the
        router is the firewall), so this is the whole exposure statement.
      '';
    };

    port = lib.mkOption {
      type = lib.types.port;
      default = 8087;
      description = ''
        The page's port. `8087`: `8088` is this box's status dashboard, `8086` network-status,
        `8089` monitor, `8092` `cups-web`, and a `--bind 127.0.0.1` default would be a page
        nobody can see from the VLAN it describes.
      '';
    };

    interval = lib.mkOption {
      type = lib.types.int;
      default = 300;
      description = ''
        The probe timer's period, in seconds, and the number written to the state file as
        `intervalSec` — the thing that makes a row's age a *judgement* (`page.rs` calls a
        row stale past two of them). Keep it above the ~1 s a pass takes with 24 GiB of
        RAM and 12 threads; the DNS rows have a 15-minute floor (`check::cadence`) and a
        `door/aliases` row a 24-hour one, so a short period buys the sockets and the vhosts
        more samples and not more names.
      '';
    };

    historyDays = lib.mkOption {
      type = lib.types.int;
      default = 400;
      description = ''
        Whole day files `census-probe` keeps under `/var/lib/census` before pruning them.
        400 > 365 so a year of days survives (`history.rs` prunes whole files older than
        that, by the name's UTC date — never a partial day, and never a file it cannot
        parse as one). This is the one number the 414 GiB of NVMe was chosen for.
      '';
    };

    sockets = lib.mkOption {
      type = lib.types.attrsOf lib.types.port;
      default = {};
      example = {mqtt = 1883;};
      description = ''
        Extra `answeredBy` names to dial, merged over `common/census-rows.nix`'s
        `defaultSockets` (`mqtt` at 1883 — `docs/mqtt-int-legacy-answer-2026-11-02.md`).

        The port is the only number here that no shared table carries, and
        `crates/census/src/rows.rs::load` refuses a socket whose name `int-dns.nix`'s
        `answeredBy` does not list: the name is what decides *which row's address* the
        port is dialled at, so an invented name would be a port floating free of the fact
        it qualifies, and the answer would verify nothing.
      '';
    };

    threads = lib.mkOption {
      type = lib.types.int;
      default = 0;
      description = ''
        Worker threads for a pass. `0` means the box's core count (12 here); a pass is
        ~250 blocking connects, so the floor is DNS latency, not CPU, and taking more
        threads than cores just lengthens the queue.
      '';
    };

    # The house shape (`common/pi-agent.nix`, `machines/gw/llm-hub.nix`): the crate is
    # not in `pkgs`, so `mkPackageOption pkgs "census"` would look for an attribute that
    # does not exist.
    package = lib.mkOption {
      type = lib.types.package;
      default = census;
      description = "The `census` package to run (`CRANE.crate` over `crates/census`).";
    };
  };

  config = lib.mkIf cfg.enable {
    # The rendered tables at the one path every consumer names (see `rowsPath` above),
    # and the binary on `PATH` so `just census-jobs` and a person on the box run the
    # same `census` the units do.
    environment.etc."census/rows.json".source = rowsFile;
    environment.systemPackages = [cfg.package];

    # A named account, not `DynamicUser` alone: `StateDirectory=census` then lands in a
    # directory whose owner is stable across boots, so a state file written before a
    # reboot is still readable after it. A `DynamicUser=` uid is allocated from a range
    # and can move, and a `/var/lib/census` chowned to a uid nobody holds any more is a
    # page that 503s "the probe has not run yet" while the timer says otherwise —
    # `machines/gw/conntrack-reader.nix` is this repo's record of what an assumed uid
    # costs, and `User=`/`Group=` here is the cheap version of that lesson.
    users.users.census = {
      isSystemUser = true;
      group = "census";
    };
    users.groups.census = {};

    systemd.services.census-probe = {
      description = "census — ask the network its own tables' facts, once";
      after = ["network-online.target"];
      wants = ["network-online.target"];
      # A oneshot the timer starts; `path` is why the unit can shell out to
      # `ssh-keyscan`, `openssl` and `curl` at all (rule 10's lesson: read the rendered
      # unit, because a `PATH` a systemd service sees is not a login shell's).
      path = with pkgs; [
        openssh
        openssl
        curl
        coreutils
      ];
      serviceConfig =
        sharedServiceConfig
        // {
          Type = "oneshot";
          # One argument per list item, joined the way `common/status-dashboard.nix`
          # joins them — a multi-line string in `''…''` would carry the indentation
          # inside an argv element, which is rule 10's failure mode one layer down.
          ExecStart = builtins.concatStringsSep " " (
            [
              "${cfg.package}/bin/census"
              "--once"
              "--rows"
              rowsPath
              "--state"
              "${statePath}"
              "--history-dir"
              "${historyDir}"
              "--interval"
              (toString cfg.interval)
              "--history-days"
              (toString cfg.historyDays)
            ]
            ++ lib.optionals (cfg.threads > 0) ["--threads" (toString cfg.threads)]
          );
          # The bound rule 11 asks for: a hung `ssh-keyscan` is `Unknown` at 8 s
          # (`dial.rs` wraps every subprocess in `timeout`), and a pass that outlives
          # this is killed rather than stacking behind the next firing — the pass's own
          # duration is on the state file, so a `TimeoutStartSec` hit shows as the
          # `pass` row going stale.
          TimeoutStartSec = 120;
          # Not `Restart=always`: a failed oneshot is the record, and
          # `systemd-analyze verify` reads a restart loop on a oneshot as a unit that
          # is trying to hide something.
        };
      # No `restartTriggers` and no `startAt`: the probe is not a long-lived process to
      # bounce, and a store-path change is picked up by the next timer firing — the
      # whole point of a file whose path *is* the tables.
    };

    systemd.timers.census-probe = {
      description = "census probe pass";
      wantedBy = ["timers.target"];
      timerConfig = {
        # 30 s after boot, then every `interval`: the first pass lands after the box has
        # a route and a resolved `/etc/resolv.conf`, and after the router has had a
        # chance to answer at all. `AccuracySec` is left at systemd's default so a pass
        # coalesces with other timers on the box rather than waking it precisely.
        OnBootSec = "30s";
        OnUnitActiveSec = "${toString cfg.interval}s";
        Persistent = false;
      };
    };

    systemd.services.census = {
      description = "census web page and /metrics — the network's declared facts, as answered";
      wants = ["census-probe.timer"];
      after = ["census-probe.timer"];
      partOf = ["census-probe.timer"];
      wantedBy = ["multi-user.target"];
      serviceConfig =
        serveServiceConfig
        // {
          Type = "simple";
          # Same one-argument-per-item join as the probe unit: a multi-line `''…''`
          # string puts literal newlines inside `ExecStart=`, which is not what the
          # renderer emits for every other service here.
          ExecStart = builtins.concatStringsSep " " [
            "${cfg.package}/bin/census"
            "--serve"
            "--rows"
            rowsPath
            "--state"
            "${statePath}"
            "--history-dir"
            "${historyDir}"
            "--bind"
            cfg.bind
            "--port"
            (toString cfg.port)
          ];
          Restart = "always";
          RestartSec = 5;
        };
    };
  };
}
