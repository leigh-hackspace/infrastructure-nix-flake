# network-status: the router's own network dashboard, hosted on gw.
#
# This is gw's /proc and /sys rendered as charts: per-interface bandwidth, the
# nftables conntrack table, CPU/memory/load and "potential issues", plus the
# same data as Prometheus metrics.  The crate is `crates/network-status` (zero
# external crates); its Dioxus SPA in `frontend/` is built by the flake and
# **embedded in the binary** (`build.rs`, `common-rs/build-spa`) rather than served
# out of a directory, so there is no `dist/` to commit — see
# `crates/network-status/frontend/README.md`.
#
# It used to run on services1 and ssh to gw as `root`, first talking to the
# OPNsense box and then briefly to gw.  Hosting it here is the last step of that
# port: the probe is `--local`, so this unit is a DynamicUser reading kernel
# files — no login, no ssh key, no host-key pin.  Two of the things it reads are
# not world-readable, and each has its own module rather than a line here: the
# per-connection table is `0440 root:root` and ./conntrack-reader.nix gives this
# unit's group the right to read it (and turns on the accounting sysctl whose
# counters the table is made of), and dnsmasq's lease file is `0640 root:root` and
# ./lease-reader.nix decides that this unit's group may read it.  It binds
# the LAN address only (`10.3.1.1:8091`); `./firewall.nix` lets services1 reach
# it, and services1's nginx is what serves `network-info.int.leighhack.org`
# (TLS and the ACL stay there) while Prometheus on services1 scrapes `/metrics`.
#
# What that makes visible is worth stating plainly: the per-connection view is a
# list of which device talked to which address, the lease table adds what each of
# those devices calls itself, and both are served to anyone the front door's LAN
# ACL admits (the `int-` rule in `common/config.nix`) — plus services1, which is
# the only remote host `./firewall.nix` opens 8091 to.  The **read** API itself
# stays unauthenticated, as the rest of it always has been; the ACL is the access
# control, and these tables are the reason that sentence now carries more than it
# used to.  `machines/gw/lease-reader.nix` states what handing the lease file's
# names to that audience means, in the same paragraph that decides it.
#
# The one **write** verb is the exception, and saying so is the point: `POST
# /api/wake/<name>` sends a Wake-on-LAN magic packet, so it is not covered by "the
# ACL is the access control" — an ACL that decides who may *read* this box's /proc
# says nothing about who may change another box's power state.  It requires the
# `X-Status-Token` header `common/front-door.nix` injects on the vhost
# (`lanToken = true`), the same credential `status-dashboard` already demands for
# its own `POST /api/restart/<unit>`; `crates/network-status/src/wake.rs` owns the
# check, the MAC list and the journal line each accepted press leaves behind, and
# `docs/ups-and-fleet-shutdown.md` §8 owns why a *power* or *restart* button is
# still not this page's to have.
#
# Consequence for deploying this box: its system contains a Rust crate (and that crate
# embeds a wasm bundle), so a switch here compiles.  Since 2026-11-23 nothing delegates
# that compile elsewhere: gw builds for itself, at 2 jobs inside a capped build cgroup, so
# the cost is minutes of two of this box's 4 threads and a ceiling it cannot exceed
# (`machines/gw/default.nix`), and `just deploy gw` from anywhere is the same thing over
# ssh.  The recipes that compile *other* boxes' closures — `just check-build`, the crate
# suites, `nix develop` — still refuse here (`_build-host-guard`), and `just check-eval`
# stays the router's gate (AGENTS.md rule 22).
{
  config,
  lib,
  pkgs,
  CRANE,
  INFRA,
  ...
}: let
  VLANS = import ../../common/vlans.nix;
  HOSTS = import ../../common/hosts.nix;
  RECORDS = import ../../common/dns-records.nix;
  TABLES = import ./lib/network-tables.nix;
  WAKE = import ./lib/wake-targets.nix;
  # The two numbers at which the fleet calls a box's load or memory "bad", in
  # the one place both this unit and the Prometheus alert rules read them
  # (`common/health-thresholds.nix`): a row the Servers tab colours amber is a
  # row the alert board would already have called amber, and two copies of one
  # threshold drift the moment somebody retunes one of them.
  HEALTH = import ../../common/health-thresholds.nix;

  # The SPA and the binary that embeds it — `CRANE.spaApp`, the one shape every
  # browser-served app in this fleet shares (common/crane.nix has the recipe, the pinned
  # wasm-bindgen-cli and why the bundle is a build-hook input rather than a cargo
  # dependency; common/frontend-build-spa.sh is the one recipe the flake and
  # `just build-frontend` both run).  This crate is the last one converted to it: its
  # frontend used to be SolidJS, its npm deps were not nixpkgs-cached, so the flake could
  # not rebuild it offline and `dist/` was committed — which is why `--static-dir` and the
  # `pkgs.stdenv.mkDerivation` above it are gone.  What is specific to this app:
  # `sharedCrates` are the ones its manifest reads (`json` for the JSON emitter, `web` for
  # the request/response plumbing and `build-spa` for build.rs), and `ui` is not a Rust
  # dependency of the binary at all — it is a manifest path dependency of the *frontend*
  # (`common-rs/ui` through the git-ignored symlink), so it has to be copied into the
  # frontend's source tree as `spaSharedCrates`, because a symlink cannot travel in a flake
  # source. The tabs are the library's, not written here.
  networkStatus =
    (CRANE.spaApp {
      name = "network-status";
      version = "0.1.0";
      sharedCrates = ["json" "web" "build-spa" "service"];
      spaSharedCrates = ["ui"];
    }).binary;

  # The prefixes the connection view counts as "ours", which is what decides
  # whether a flow is a device downloading something (`out`), something arriving
  # (`in`), LAN-internal (`lan`) or neither (`wan`).  Derived from
  # common/vlans.nix by ./lib/network-tables.nix — the file that already turns
  # those tables into dnsmasq tags and nft sets — rather than repeated here, for
  # the reason that file gives for existing: an address written twice is a fact
  # that can disagree with itself.  To see what the router will be told:
  #
  #   nix-instantiate --eval -E '(import ./machines/gw/lib/network-tables.nix).localPrefixes (import ./common/vlans.nix)'
  #
  # Passed as `--vlan vlan225=10.3.1.0/24` rather than `--local-prefix`: the same
  # prefix either way (both land in one `Localness`, so the direction rules are
  # unchanged), but the labelled form also tells `/api/leases` which VLAN an
  # address was handed out on — one list serving both questions, instead of a
  # second table that could disagree with the one the connection table uses.
  # `./lib/check-network-tables.nix` asserts the two forms describe the same set.
  vlanArgs = builtins.concatLists (map (net: ["--vlan" net]) (TABLES.vlanPrefixes VLANS));

  # The group ./conntrack-reader.nix puts on /proc/net/nf_conntrack, read back out
  # of the option rather than written again here: if that module ever stops being
  # imported, this box fails to evaluate instead of deploying a service that reads
  # nothing and shows a router with no connections.  The account itself is defined
  # there too, with that group as its primary group, because that file is the one
  # that measured why a `DynamicUser` cannot have it (see ./conntrack-reader.nix
  # before changing any of this — the reason is in its header and it is not
  # obvious).
  conntrackGroup = config.users.groups.conntrack-readers.name;

  # The Servers tab's target list, in one place because two flags have to agree
  # on it: `--servers` names the rows, and `--wake` names which of them may be
  # woken.  `wake.rs` refuses a name that is on one list and not the other, so a
  # second hand-maintained list would be a fact that can disagree with itself.
  serverNames = ["services1" "services2" "services3" "services4" "aibox" "nas"];

  # `--wake <name>=<mac>`, one pair per target, read out of `common/dns-records.nix`
  # by **address** by `./lib/wake-targets.nix` — the file that owns that reading, so
  # `./lib/check-network-tables.nix` asserts the same one and cannot drift from it.
  #
  # Why the reservation and not the lease file the same service already reads: dnsmasq
  # drops a row once its lease lapses, so a box switched off for a day has no lease
  # left to read a MAC out of — which is exactly the box a wake button is for, and two
  # of these six rows (services1, `nas2`) have no lease at all because they answer
  # statically.  Matched on `ipv4` because the two tables do not share a spelling:
  # `common/hosts.nix` calls the NAS `nas` (10.3.1.6) and `common/dns-records.nix`
  # calls the same record `nas2`, and a name-based join would drop that row's button.
  #
  # It reads the record's **`wake` field**, and not `macs[0]` — the bug this line had.
  # The two differ on services1 and on aibox, and `macs[0]` on both is a VLAN child's
  # synthetic address (`systemd.network.netdevs`' `MACAddress =`, `84:47:09:40:d2:25`
  # on aibox).  The router really does hand that address out — `GET :8091/api/leases`
  # answers `aibox 84:47:09:40:d2:25 10.3.1.32` — but a sleeping NIC compares a magic
  # packet against its own hardware address register, and that register holds the
  # board's address, never a software address.  The journal already held the result:
  # `wake services1 mac=c8:d3:ff:a5:b2:25 … (magic packet sent)` — a button that
  # reported success and woke nothing.  Measured across all six boxes on 2026-12-08
  # (the NIC's own address, its `Supports Wake-on`, its current `Wake-on`); the
  # decision and the numbers are `docs/ups-and-fleet-shutdown.md` §8's "Amended
  # 2026-12-08".
  #
  # A name with no `wake` field gets **no `--wake` pair at all** rather than a
  # placeholder: the row then says `no --wake row for this name`, which is the missing
  # fact named, where `00:00:00:00:00:00` would send a packet to an invented address
  # and report success.  Only the NAS is such a row, and its field is marked
  # unverified in `common/dns-records.nix` because `ssh leigh-admin@10.3.1.6` cannot
  # be pinned (`common/ssh-known-hosts.nix` carries no row for it).
  wakeArgs = WAKE.wakeFlags RECORDS HOSTS serverNames;
in {
  assertions = [
    {
      # The same fact as above, one step later: `User=` a name that no module
      # creates is a unit that fails at start, on the router, during a switch.
      assertion = config.users.users ? network-status;
      message = ''systemd.services.network-status runs as `User = "network-status"`, which no module defines: ./conntrack-reader.nix (imported by ./default.nix) owns the account and its group.'';
    }
    {
      # Every row of the Servers tab can be woken, so a missing field is a finding on
      # this box during a switch rather than a button that quietly disappears.  The
      # guard that says the same thing at `just check` time is
      # ./lib/check-network-tables.nix, over the same two tables.
      assertion =
        lib.all
        (
          n: let
            r = WAKE.recordOf RECORDS HOSTS n;
          in
            r != null && (r ? wake)
        )
        serverNames;
      message = "a machine in machines/gw/network-status.nix's `serverNames` has no `wake` field in common/dns-records.nix, so its Servers-tab row can never offer a Wake button: ${
        lib.concatStringsSep ", "
        (
          lib.filter
          (
            n: let
              r = WAKE.recordOf RECORDS HOSTS n;
            in
              r == null || !(r ? wake)
          )
          serverNames
        )
      }";
    }
  ];

  systemd.services.network-status = INFRA.mkNeverGiveUp {
    description = "Router network status dashboard (network-info.int.leighhack.org)";
    wantedBy = ["multi-user.target"];
    # Bind the LAN address rather than 0.0.0.0: the only clients are the nginx
    # proxy and Prometheus on services1, so there is no reason to listen on
    # ppp0 or tailscale0 too.  The address comes from networkd, hence the
    # online wait; the never-give-up policy covers a lost race anyway.
    after = ["network.target" "network-online.target"];
    wants = ["network-online.target"];
    # The probe is POSIX sh; the commands it pipes through must be on the unit's
    # PATH rather than inherited from whatever the operator's shell had.
    #
    # The last three are the Servers tab's channels, and they are load-bearing
    # rather than decorative: `servers.rs` asks `ip route get` whether this box
    # has a route at all (the design's `unreachable` before `dark`), `upsc` for
    # the UPS block, and `pgrep` for the `upssched` countdown.  A missing binary
    # is not an error there — an unreadable channel is reported as unknown, so
    # forgetting one of these three quietly drops a verdict to `unknown` instead
    # of failing the unit.  `ip route get` and `upsc` both run unprivileged.
    path = [
      pkgs.bash
      pkgs.coreutils
      pkgs.gnugrep
      pkgs.gawk
      pkgs.iproute2
      pkgs.nut
      pkgs.procps
    ];

    # The account ./conntrack-reader.nix defines, in serviceConfig because that is
    # where systemd's setting lives.  Not `DynamicUser`: a dynamic uid is given no
    # supplementary groups on this box, and the header of that file has the four
    # measurements that say so.  Without the account the connection table is empty
    # rather than broken — which is why this line sits next to the flags that turn
    # the feature on.
    serviceConfig = {
      Type = "simple";
      User = "network-status";
      # A router dashboard has no business owning a login.  Every file the probe
      # reads is world-readable except the conntrack table, and that one is
      # group-readable to this account's primary group only.
      ProtectSystem = "strict";
      ProtectHome = true;
      PrivateTmp = true;
      NoNewPrivileges = true;
      ExecStart = lib.concatStringsSep " " ([
          "${networkStatus}/bin/network-status"
          "--bind"
          "10.3.1.1"
          "--port"
          "8091"
          "--local"
          "--interval"
          "5"
          "--wan"
          # The AAISP L2TP tunnel (./constants.nix `UPLINK_TUNNEL`), not the hub
          # handoff NIC: ppp0 only exists while the tunnel is up, which is what
          # makes its disappearance the WAN-down signal.
          "ppp0"
          "--title"
          # Quoted: the em dash + spaces would otherwise split the argv.
          "\"Network — router\""
          # The WAN supervisor's own status. It is a separate file so the two
          # services can fail independently: this tab then says the daemon is
          # unavailable instead of serving an empty ranking that looks healthy.
          "--wan-status"
          "/run/wan-manager/status.json"
          "--wan-metrics"
          "/run/wan-manager/metrics.prom"
        ]
        # --- the per-connection view (the `/api/connections` table) -------------
        # Byte counters come out of /proc/net/nf_conntrack only while
        # `net.netfilter.nf_conntrack_acct` is on, and count only connections
        # created after it went on, so the sysctl is part of this feature and not a
        # tuning knob — ./conntrack-reader.nix sets it, next to the group read bit.
        ++ [
          "--conn-min-age"
          "5"
          "--conn-max-rows"
          "200"
          "--conn-stale"
          "15"
          # Names for the addresses.  The records file is the flake's own table
          # (world-readable, store-backed, and a `restartTriggers` input to
          # dnsmasq, so it cannot be stale).  The lease file is `0640 root:root` and
          # ./lease-reader.nix is what makes this account able to read it, which is
          # also what makes the `/api/leases` table below have rows at all — an
          # unreadable file is reported as an error by that endpoint, never as an
          # empty table.
          "--hosts-file"
          "/etc/dnsmasq-records.hosts"
          "--leases-file"
          "/var/lib/dnsmasq/dnsmasq.leases"
        ]
        # --- the lease table (`/api/leases`) ------------------------------------
        # dnsmasq stores an expiry and no lease length, so "how much of this lease
        # is left" is recovered from the block the address falls in — and every
        # `dhcp-range` ./lib/network-tables.nix generates is generated at
        # `leaseTtl`.  Read from that table rather than written again here: a
        # `--lease-ttl` that disagreed with dnsmasq's own value would draw every
        # bar the wrong length and nothing else would notice.
        ++ [
          "--lease-ttl"
          (toString TABLES.leaseTtl)
          "--lease-max-rows"
          "500"
        ]
        # --- the Servers tab (`/api/servers`) ----------------------------------
        # The "which servers are up" question: the same four channels the UPS doc
        # names — the lease file (this account may read it), the conntrack
        # tracker (already local), the bounded dial of each box's own status
        # dashboard (`crates/status-dashboard`, `GET /api/status` on `:8088`)
        # and the UPS block.  Read from common/hosts.nix so the list cannot
        # disagree with the rest of the flake about where a server lives.
        #
        # Which of these the dial reaches is a fact about the *other* boxes:
        # `common/status-dashboard.nix` binds `:8088` to loopback unless a
        # machine opens it, and measured from here on 2026-11-29 only services2
        # and aibox answer — services1 and services3 refuse, and the NAS has no
        # dashboard.  That is why a refusal carries no verdict: `judge()` in
        # `crates/network-status/src/servers.rs` reads only a reply, and the row
        # prints the refusal verbatim.  The measurement, and what opening the
        # other two binds would cost, are in docs/ups-and-fleet-shutdown.md §8.
        # services3 has since opened its own (`machines/services3/status.nix`), and services4
        # arrives already open (`machines/services4/status.nix`) for a reason worth stating:
        # adding a row to the list below while the box leaves `:8088` on loopback is how a
        # machine joins this tab as a refusal, which is the state this comment exists to
        # explain.
        ++ [
          "--servers"
          (lib.concatStringsSep "," (map (n: "${n}=${HOSTS.${n}}") serverNames))
          "--status-port"
          "8088"
          "--status-timeout"
          "2"
          "--ups-name"
          "apc"
        ]
        # --- the Servers tab's health column (`crates/network-status/src/health.rs`) ---
        # Load and RAM per row, from each box's own node_exporter on :9100
        # (`common/exporters.nix`, LAN-bound on the flake machines; the NAS
        # runs no exporter and its row honestly says `unreadable`). The same
        # socket services1's Prometheus already scrapes per box, so the page
        # and the alert board read one number — and the two thresholds are
        # read from `common/health-thresholds.nix`, the one table
        # `machines/services1/services/observability.nix` builds its `HighLoad`
        # and `LowMemory` exprs from too. The cache window is the reason this
        # is not a per-poll scrape: four boxes' ~200 KB every 5 s would be
        # ~200 KB/s across the LAN for a number that moves on the minute; the
        # row serves the last reading in between and says it is kept (rule 31).
        ++ [
          "--health-port"
          "9100"
          "--health-refresh"
          "30"
          "--health-load-factor"
          (toString HEALTH.loadFactor)
          "--health-mem-pct"
          (toString HEALTH.memAvailMinPct)
        ]
        # --- the wake verb (`POST /api/wake/<name>`) ---------------------------
        # The one write endpoint this box serves, and the reason the tab has a
        # button.  `wake.rs` owns the packet, the destination and who may ask;
        # what the unit adds is the MAC list (above, read by ./lib/wake-targets.nix)
        # and the secret the check compares against.
        #
        # `--wake-token` is the *same* `status_dashboard_lan_token` the door
        # injects as `X-Status-Token` on the vhost (`lanToken = true` in
        # `common/front-door.nix`) and that `status-dashboard` already requires
        # for `POST /api/restart/<unit>`, so there is one credential to rotate and
        # one header to trust — a browser cannot put it on a cross-origin request,
        # and the bundle never sees it.  It is a build-time `readFile`
        # (world-readable in the store, which `common/sops.nix` records by name)
        # because the value has to match the door's rendered header, which is
        # itself a built file.
        #
        # An empty token does not disable the endpoint — it makes it reachable and
        # never successful — so the binary's startup line names `token: NOT SET`
        # rather than leaving an operator to discover it by pressing a button.
        ++ [
          "--wake-token"
          (builtins.toJSON (builtins.readFile (config.sopsSecretText "status_dashboard_lan_token")))
          "--wake-port"
          "9"
          "--wake-min-interval"
          "10"
        ]
        ++ wakeArgs
        ++ vlanArgs);
    };
  };
}
