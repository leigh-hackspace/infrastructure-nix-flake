# gw — the router

The flake's replacement for the network's OPNsense box at `10.3.1.1`: DNS and DHCP for every VLAN, the firewall that decides what may leave the building, the AAISP tunnel that leaves it through, and the network's tailnet presence.

**The box is the network's router: a Supermicro X9SCL/X9SCM at `10.3.1.1`.** It was installed 2026-10-17 in **co-existence mode** beside the OPNsense appliance, **cut over on 2026-10-21**, and the appliance is retired. Co-existence mode itself was deleted on 2026-10-22 (`./coexist.nix`, its `hostAddr` substitution and the `!COEXIST.enable` branches in four files): this box owns `.1` on every VLAN, advertises, leases and leaves by the AAISP tunnel, and nothing in the tree can put it back into the shadow mode. The table below is what that mode switched off, kept as the four checks that prove the router is doing its job — they were the acceptance test at the cutover and they are the ones to run after any change to `dns.nix`, `networking.nix` or `uplink.nix`.

> **State as of 2026-10-22: deployed and live at `10.3.1.1`, measured.** The tunnel dialled (`81.187.223.123`), DHCP/DNS/RA serve every VLAN (`ip -4 addr` shows `.1` on 225/226/227/1337 and `192.168.20.82` on the uplink; 70 live lines in `/etc/dnsmasq.d/network.conf`, three of them `ra-`; the lease file holds 65 leases), the policy routes and inbound NAT are installed. The journals of the 2026-10-17 attempt and of the live cutover are in git history; what survived from them is in this file. `just switch-gw` defaults to `10.3.1.1`; the `10.3.1.254` seen below appears only in the co-existence narrative and no longer answers.

```bash
# from services1, the whole loop: sync the mirror, build here, push to gw, confirm
just switch-gw

# what it will do, without touching a box
just check                                    # evaluates gw, checks the tables
nix build .#nixosConfigurations.gw.config.system.build.etc -o /tmp/gw-etc
                                              # renders dnsmasq's conf, the networkd
                                              # files, the nftables ruleset — read them
nixos-rebuild dry-build --flake .#gw          # builds the system, activates nothing

# on the box, which is the same thing with the steps visible
ssh -i ~/.ssh/agent-hop-key leigh-admin@10.3.1.1
just switch                                   # `--flake .` resolves against hostname=gw
```

`gw` **is** in `just check-build` now, and that is the whole meaning of the box existing: the recipe says "about to deploy", and this machine is.

## The box, as installed

Measured on the box, 2026-10-17, when it was installed over the Windows it arrived running (that is what "erase Windows" meant, and it is why the disk layout below is written down rather than assumed):

| | |
| --- | --- |
| Board | Supermicro X9SCL/X9SCM, BIOS 2.3a (2021-01-06), **UEFI** (`bootctl`: firmware supported, Secure Boot disabled in setup) |
| CPU / RAM | Xeon E3-1220 v2 (4 cores, no SMT) / 8 GB |
| Disk | Micron MTFDDAK256TDL 256 GB SATA (`/dev/disk/by-id/ata-Micron_MTFDDAK256TDL_2007267FBA4B`) |
| Layout | GPT: 1 GB ESP `NIXBOOT` (vfat), rest ext4 `NIXROOT`, no swap |
| Boot | systemd-boot from `common/base.nix`, entry `NixOS`, `root=fstab` (the same shape services1 and aibox boot with), `BootOrder` = Linux Boot Manager, its fallback, then the installer USB |
| NICs | two Intel e1000e: `00:25:90:d3:f0:ea` → `router-lan` (link up, **100 Mbit**, carrying the VLAN 225 trunk), `00:25:90:d3:f0:eb` → `router-uplink` (no carrier) |
| stateVersion | `26.05` — the release of the installer image the disk was laid out from, which is *not* the release this flake evaluates (26.11-pre). Do not "fix" it to another machine's value |

Installed from a NixOS 26.05 live USB (its own SSH endpoint, `root`/`password`), which is gone now: the box runs the flake, its SSH is the fleet's (`leigh-admin` + the hop key, root login `prohibit-password`), and the installer's own store was an overlay — so the closure had to be copied onto the disk's store, not merely into the running system's. That is the trap in any installer-based deploy here: **`nixos-install --store-path` does not copy the closure to the target disk** (it registers it in the chroot's view of the store, which on a live image is a tmpfs overlay), and the result looks like a finished install until you reboot into a system with no bootloader.

## The four things a router must be seen to do

The mode this box used to run in switched four behaviours off, because each is a router answering a request that belonged to `10.3.1.1`. They are now its whole job, and each is still checkable in one command on the box — which is the only reason they are written down twice, four days and one deletion later:

| It must | How that is done | How to prove it on the box |
| --- | --- | --- |
| own `.1` on every VLAN | `common/vlans.nix`'s `ipv4`, put on the interface by `./networking.nix`; `common/hosts.nix`'s `router` is that address, and `./lib/check-network-tables.nix` refuses a table where it is not one of this box's own | `ip -4 addr show scope global` → `10.3.1.1 10.3.2.1 10.3.14.1 10.3.22.1`; `getent hosts gw` answers `10.3.1.1` |
| hand out the leases | the generated `dhcp-range`/`dhcp-host`/`dhcp-boot` blocks in `/etc/dnsmasq.d/network.conf`, and `dhcp-authoritative` | `sudo wc -l /var/lib/dnsmasq/dnsmasq.leases` is non-zero and grows; `grep -c '^[^#]' /etc/dnsmasq.d/network.conf` is non-zero |
| announce the default gateway (RA) | `enable-ra = true` plus the generated `ra-only`/`ra-param` lines | `grep -c '^ra-' /etc/dnsmasq.d/network.conf` is non-zero, and see "the third way dnsmasq breaks the LAN silently" below — an RA timer that stopped is invisible in `systemctl` |
| advertise the tailnet routes it means to | `--advertise-exit-node` and `--advertise-routes` in ./uplink.nix | `sudo tailscale debug prefs \| jq .AdvertiseRoutes` — **and read "The tailnet's advertised routes only move at boot" below, because as of 2026-10-22 this one answers `null`** |

The lesson the mode taught and the deletion keeps: a shadow router is dangerous through *behaviour*, not configuration. Two DHCP servers, two RA advertisers and two advertised route sets all produce a network that works until a client picks the other one, hours later, on a machine that is not this one. `./lib/check-network-tables.nix` and the four commands above are what make that class of fault visible from the box that causes it.

When something does look wrong, in the order that has been useful: `journalctl -u xl2tpd-aaisp` (is the tunnel dialled?), `ip route show table 100` and `sudo ip route show table 200` (are the two egresses installed?), `ip -6 route show default` (must be `dev ppp0`, or there is no IPv6 anywhere), `networkctl status ppp0`, and `systemctl restart dnsmasq` if the LAN link has flapped (the RA-timer trap below — a dnsmasq that is `active` and has stopped advertising is the failure `systemctl` cannot see). **When the box itself has internet and the LAN does not, test the path rather than the link:** `sudo ping -c1 -W2 -I router-uplink 1.1.1.1` answers whether the primary egress carries packets at all, and `journalctl -u wan-manager` says which egress the reconciler chose. The 2026-11-07 case was a live hub link with a dead upstream, and the backup WAN is what carries the network in it — `docs/wan-manager-2026-11-09.md`. While it does, the AAISP session is dialled over the working backup too (`ip -4 route get 194.4.172.12` names the backup interface; `ip -br addr show ppp0` is the public address; the Uplink tab on network-info shows each adapter, its BSS and its measured rate).

## The rule this directory is written to

**Nothing here is invented.** Every address, VLAN id, lease, range and rule is generated from the network's own tables — `common/vlans.nix`, `common/dns-records.nix`, `common/hosts.nix`, `common/config.nix` — or it is a `TODO` saying which fact is missing and where to read it. That is why the config is worth having before the hardware: the parts that come from the tables are already as correct as the tables are, and the parts that do not are marked, rather than being plausible-looking numbers someone typed.

The corollary is the rule for editing: **if you want to change an address, a lease or a range, change the table, not this directory.** `./lib/check-network-tables.nix` is what makes that true rather than aspirational — it refuses a reservation naming a VLAN that does not exist, two devices claiming one address, a dynamic range outside its VLAN's block, a VLAN block the network's ACL does not cover, and a record with no MAC and no client-id (which renders as no line at all, i.e. a reservation that silently does not exist). It runs twice on purpose: as a module assertion, so no evaluation of this machine succeeds with tables that disagree, and standalone via `just check`, so the finding is a message naming the record rather than an eval error.

## Files

| File | Owns |
| --- | --- |
| `default.nix` | the import list, and the machine's name (`gw`, the name `common/hosts.nix` and every client's known_hosts entry use) |
| `configuration.nix` | system-level: packages (including the self-build trio `git`/`just`/`jq`), time, `stateVersion`, the daemon trust the fallback deploy needs. No NAS, deliberately |
| `hardware-configuration.nix` | the measured root FS, the ESP, and the three `links` rules that pin `router-lan`/`router-uplink` to the two e1000e MACs and the backup WAN's USB adapter to its own name |
| `constants.nix` | `LAN_NIC`, `UPLINK_NIC`, `UPLINK_TUNNEL`, `WWAN_NIC` — the four interface names the rest of the directory keys on |
| `networking.nix` | the VLAN netdevs, the addresses on them, the uplink NIC's DHCP |
| `dns.nix` | dnsmasq: the generated conf, the two generated hosts files (the device records and the `*.int` front door), the netboot variants |
| `netd.nix` + `netd-config.nix` | the **replacement** for `dns.nix`, rendered from the same tables and **`enable = false`**: the module wiring and, separately, the one call to `common/netd/mk-config.nix` that produces the JSON document `crates/netd` reads. The split is so `lib/check-netd-config.nix` can evaluate the same document (it runs in `just check-eval` and `nix flake check`). `docs/netd-2026-11-26.md` is the design and the one-commit cutover — read it before enabling anything here |
| `http.nix` | nginx and the network's certificate: the vhosts this box serves — **all of them, rendered from `common/front-door.nix`, none written in this file** — the `nginx-sso` gate and `anubis`, the `dnsResolver` + propagation-wait lines the zone's own authority makes mandatory, and `front-door-cert-check` — the only check that can tell an issued certificate from nixpkgs' minica placeholder. All four phases of `docs/router-front-door-migration.md`, **deployed 2026-10-24**; read that file before adding a name |
| `headscale.nix` | the network's tailnet control server and its admin UI, moved from services1 with their state copied; loopback 8085/8086 behind the door's `tailscale.*`/`headplane.*` rows. The router was already a tailnet client (`./uplink.nix`) |
| `int-dns.nix` | the guard over `common/int-dns.nix` read from *this box's* `virtualHosts`: equality now that `frontDoor` names `gw` (AGENTS.md rule 24) |
| `firewall.nix` | nftables: forward, input, NAT, and the IPv6 pair |
| `uplink.nix` | pppd's tunnel, the tailnet (headscale) client |
| `wan-backup.nix` | the **WAN supervisor** (`crates/wan-manager`): discovers every non-LAN Ethernet NIC by its DHCP offer, every USB-tethered phone by the USB bus, and **every wireless adapter of any brand**; runs one supplicant per adapter scanning for `Leighhack WAN Backup`; probes each path's own gateway and the internet through it; ranks by measured throughput/latency with hysteresis; installs the main/table-200 defaults and the AAISP `/32`, fills the firewall's `wan_ifaces` NAT set, and resets a selected backup whose gateway has been silent for 12 ticks. Break-glass: `wan-backup-emergency.sh` at `/etc/`. **Read `docs/wan-manager-2026-11-09.md` before changing the policy** — it owns the Android USB diagnosis, the limits, and the measured speed |
| `openvpn.nix` | the old box's two OpenVPN servers, **off by default** |
| `sops.nix` | the secrets this box needs: the AAISP PPP password, the tailnet's join key, and the shared env-file — for its `DO_AUTH_TOKEN` alone, because `http.nix` answers for the zone through DigitalOcean |
| `lib/network-tables.nix` | the renderers: tables → dnsmasq lines, nft set literals, device names |
| `lib/check-netd-config.nix` | the projection guard over `netd-config.nix`: nothing from `common/vlans.nix`, `common/dns-records.nix` or `common/int-dns.nix` was dropped on the way to the daemon's document (pure evaluation, so the router can run it) |
| `lib/check-network-tables.nix` | the assertions over those tables (standalone, prints findings) |
| `lib/assert-network-tables.nix` | the three-line module wrapper that runs them at eval time |
| `network-status.nix` | the router's own dashboard (`network-info.int.leighhack.org`, :8091) — including the per-connection table, whose *permission* half is not here |
| `conntrack-reader.nix` | the half of that dashboard that has to be true before its process starts: the `conntrack-readers` group, the service account whose primary group it is, `nf_conntrack_acct`, and the root `ExecStartPre` that `chgrp`s `/proc/net/nf_conntrack`. **Read its header before touching either file** — it records the four measurements that decided the design, including the one that killed the version before it |
| `ups.nix` | the Back-UPS XS 1400U on this box's USB port, and everything that happens when the mains go: NUT (`usbhid-ups` → `upsd` → `upsmon`), the 300 s outage countdown in a generated `upssched.conf`, the notice that `wall`s every server at the start of the outage and again before the shutdown, and the ordered ssh power-off of `services1`/`services2`/`aibox` before this box. **The grace period, the notice texts and the target list are here; `docs/ups-and-fleet-shutdown.md` has the battery maths, the recovery question, and §7 — the list of what has never been tested on a live battery.** Read that before changing a timeout, a recipient, or anything that touches the UPS's load |

## DNS: three generated files, nothing mutable

`docs/router-and-dns.md` is the network's DNS manual (what answers what, the exceptions, DigitalOcean, the failure classes). What belongs here is the shape on this box:

| File | Answers | Written by |
| --- | --- | --- |
| `/etc/dnsmasq.d/network.conf` | DHCP ranges, reservations, RA ranges, netboot boot files | `./dns.nix` from `common/vlans.nix` + `common/dns-records.nix` |
| `/etc/dnsmasq-records.hosts` | every device's name, bare and `<name>.int.leighhack.org` | `./dns.nix` from `common/dns-records.nix` |
| `/etc/dnsmasq-int-vhosts.hosts` | every `*.int.leighhack.org` vhost, with the front door's three addresses | `./dns.nix` from `common/int-dns.nix` |

All three are store paths, all three are in `systemd.services.dnsmasq.restartTriggers`, and dnsmasq reads the two hosts files **at startup** — which is why the trigger list is not optional: before it, a switch that moved a device's address wrote the new file, exited 0, and went on answering from the old one. The file that used to be here and was *edited over ssh* by `crates/dns-sync`, `/var/lib/dnsmasq/names.hosts`, is the reason `common/int-dns.nix` exists; see "Known-incomplete" for why it is still on disk.

```bash
dig +short @10.3.1.1 grafana.int.leighhack.org A AAAA   # bind is in this box's
getent ahosts grafana.int.leighhack.org                #   systemPackages; there is
sudo systemctl status dnsmasq --no-pager               #   no need for getent alone
sudo journalctl -u dnsmasq -n 30
```

(`docs/router-and-dns.md` used to say there is no `dig` on gw. There is — `bind` is installed precisely so the resolver can be asked from the box.)

## What is proven, and from where

Proven means "read off the running old box", and the old box is `ssh -i ~/.ssh/agent-hop-key root@10.3.1.1` (tcsh: `2>` fails, quote grep patterns containing `<`/`>`). The artifacts that were read:

* **`/usr/local/etc/dnsmasq.conf`** — generated by OPNsense from its `<Interfaces>` XML. Source of: the per-VLAN `dhcp-range` lines and their tags, the reservations, the netboot `dhcp-match`/`dhcp-boot` variants, `local-ttl=1`, `strict-order`, `no-ident`, `dns-forward-max=5000`, `cache-size=10000`, the `wpad` suppression, the `*.int.leighhack.org` zone, the `ts.leighhack.org` conditional forward and its `rebind-domain-ok` exception, and the fact that dnsmasq answered on the VLANs, the OpenVPN TAPs and `tailscale0`.
* **`/conf/config.xml`** — the `<Interfaces>` section: which VLAN ids exist, which block each one is, which have IPv6. That is `common/vlans.nix`.
* **the running process list** — `/usr/local/sbin/nft -f /var/etc/nftables.conf`, which is why the flake's firewall is nftables and not the nixpkgs firewall module.
* **`uname`** — FreeBSD 15.1 on an mpc858 board. A fact about the *old* box: nothing here assumes the new one is the same board.

And, since 2026-10-17, proven **on the new box** — a different kind of proof, and worth keeping separate from the list above because it says nothing about the old one:

* the disk, its UUIDs, the board, the two NIC MACs, UEFI, and the 100 Mbit LAN link, all in `hardware-configuration.nix`, from `nixos-generate-config` and `ip -br link`;
* the `.link` mechanism itself, validated by hand on the live box (`udevadm test` → `Set network interface name: router-uplink`, then the interface answering under that name) before it was trusted at boot — a wrong name here is a router with no interfaces, and the failure is silent until something needs one;
* the rendered conf, the networkd files and the ruleset, read back off the **running box** rather than off the build: `ip -4 addr` shows `.254` on all five VLANs, exactly one default route (`via 10.3.1.1 dev vlan225`), `nft list ruleset` loaded, dnsmasq answering on `:53`, zero leases handed out, tailnet joined and advertising nothing.

Everything not in those lists is inferred or marked. The old box's *shape* (one generated file, tags from device names, nft from XML) is inherited; its *values* are inherited only where they were read.

## Port 53, or why the first boot had no DNS

The box's first boot looked healthy. `systemctl is-system-running` said `running`, the addresses were right, the ruleset was loaded — and the router answered no DNS at all, because dnsmasq had exited 2 and was being retried forever:

```
dnsmasq: failed to create listening socket for port 53: Address already in use
```

`networking.useNetworkd` (which this box needs, for the VLAN netdevs) enables systemd-resolved; resolved binds its stub to `127.0.0.53:53`; dnsmasq binds the wildcard and filters by interface. The two cannot coexist, and a router that serves no DNS has no failed unit to show for it. `dns.nix` now turns resolved off — and openresolv's resolvconf with it, whose module asserts once `/etc/resolv.conf` is managed elsewhere — and writes `/etc/resolv.conf` pointing at `127.0.0.1`. dnsmasq's `no-resolv` is what stops that being a loop: the box resolves through itself, and dnsmasq's upstreams are its own `server=` lines.

The tempting alternative was `bind-interfaces`, and it is the wrong way round twice over: a VLAN device networkd has not created yet is a *fatal* error for dnsmasq with that option (which is why `dns.nix` says not to set it), and a stub cache in front of the network's authoritative answer is a second behaviour to reason about on the one box whose answer *is* the network's.

## The second way dnsmasq refuses to start: duplicate dhcp-host lines

The co-existence mode this box shipped in **comments out** the DHCP blocks, so for four days dnsmasq never parsed the `dhcp-host` lines and the box was healthy. The first cutover un-commented them, and dnsmasq exited immediately:

```
dnsmasq: duplicate dhcp-host IP address 10.3.1.16 at line 30 of /etc/dnsmasq.d/network.conf
```

dnsmasq refuses **any two `dhcp-host` lines naming the same IPv4 address** — it does not matter whether they differ by MAC, by client id or by hostname — and it refuses to start rather than serving the one it manages to read. Multiple selectors on *one* line are legal, and so is a second line carrying only an IPv6 address for the same host. `lib/network-tables.nix`'s `hostLines` used to emit one line per *identifier*, so every record with both a MAC and a client id produced two lines for one address, and the assertion in `lib/check-network-tables.nix` counted identifiers rather than addresses and passed.

That is one line per record with the selectors comma-joined, and the assertion now asks that each record's IPv4 appear on exactly one `dhcp-host` line. The whole attempt — the uplink that did work, the resolver that did not, the port forwards the flake does not have — is in git history (`git log --diff-filter=D -- docs/gw-cutover-attempt-2026-10-21.md`), and the durable half of it became the assertion above and the `dstnat` chain in `firewall.nix`. Read both before the next cutover.

## The third way dnsmasq breaks the LAN silently: its RA timer stops on a link flap

Measured on the cut-over box, 2026-10-21, after the LAN trunk was re-cabled. It is the failure that looks like "WiFi hangs and nothing else does":

* `router-lan` lost carrier at 17:14:30 and the VLANs followed. dnsmasq kept running and kept answering **solicited** RAs, but its **unsolicited** RA timer never restarted — the last periodic advertisement was 17:15:39 and the next one was a response to an `rdisc6` probe an hour later. `journalctl -u dnsmasq | grep 'RTR-ADVERT(vlan225)'` shows the cadence stopping dead; there is no error and no failed unit.
* The damage is delayed by exactly the router lifetime, so it does not look like the flap: clients keep the RA-learned default for `ra-param`'s 1200 s, then drop it. WiFi clients keep a public IPv6 address in `2001:8b0:1d14:226::/64` with **no default route**, so a dual-stack name (`id.leighhack.org`, `filestore.int.leighhack.org`) is tried over IPv6, hangs, and only then falls back to IPv4. On a phone that reads as "the internet is down".
* A host that *forwards* (services1, because of podman) does not take the RA default at all once it is forwarding, so it loses the ability to **reply** to the other VLANs. That is why the symptom includes services1 being unreachable over IPv6 from VLANs 226/227 while every wired client was fine — and it is repaired by the same restart, because the RS that the restart's burst provokes is what makes networkd install the default.

**The fix is `systemctl restart dnsmasq` on the router**, after any `router-lan` link flap — and since 2026-11-26 it is done for you: **`ra-watch.timer`** (`ra-watch.nix`) counts the advertisements on the wire on every `ra`-advertising VLAN twice a minute and a half, restarts dnsmasq when they stop, and posts to Slack as well as failing its own unit. It still cannot *prevent* the timer from stopping; it makes the stop cost nothing but a red unit — *provided the watcher itself is armed*, which is the half that failed on 2026-12-07 (below) and the reason `NEXT` is the first line of the list below. Verify both halves rather than the symptom:

```bash
# the watcher is armed at all — `NEXT` must never be `-` (ra-watch.nix, 2026-12-07)
systemctl list-timers ra-watch.timer --no-pager | tail -1
# the router is advertising again (should grow every ~20–60 s)
sudo journalctl -u dnsmasq --since '-70s' | grep -c 'RTR-ADVERT(vlan225) 2001'
# a host has a default and it is being refreshed, not counting down
ssh leigh-admin@10.3.1.20 'ip -6 route show default'
```

If the second line's `expires` keeps falling, the router is still not advertising; if it resets towards 1200 s, it is. A one-off `rdisc6` makes the route appear and **hides** the bug for 20 minutes, so do not treat "it works now" as proof. The alternative answer is a dedicated RA daemon (radvd), which is immune to it because it re-advertises on link-up; `ra-watch.nix` was built instead, and its header says why.

The check that now runs itself is the same one, one step earlier: `sudo systemctl start ra-watch` is clean when every RA VLAN produced an advertisement inside 150 s, and red — with the repair already applied — when they had not.

**Recurred 2026-11-21, and this time it took the wired LAN for two days without a complaint.** `router-lan` lost carrier 14:17:02 and regained it 14:23:34 on 2026-11-19; the default routes expired 1200 s later and were never refreshed. It surfaced only as "services2 can't ping `2a02:8010:6680:49::50`", and four things came out of that — three of them re-measured on 2026-11-26 when it happened a third time:

* **Nothing off-link works over IPv6 and nothing in-link notices.** services1 and services2 both answered `ip -6 route get <off-net>` with `Network is unreachable`, while `ip -6 addr` still showed their `2001:8b0:1d14:225::/64` and ULA addresses with `valid_lft 84597` — a box that looks IPv6-configured for a full day after losing its gateway. Every `*.int` name answers with `2001:8b0:1d14:225::1`, which is **on-link**, so no in-network client ever needed the missing route; the first victim is always something outside the /64. That is the whole reason this is invisible.
* **aibox is not a control group.** It had a default route the whole time because its IPv6 default is `proto static` in the flake, not `proto ra` — so the one box that "proved IPv6 was fine" was the one box not using the mechanism under test.
* **`tcpdump` on `vlan225` *can* see this box's RAs, and that is a correction (2026-11-26).** Measured *after* the repair, two simultaneous 90 s captures, one on `vlan225` and one on `router-lan`, held 25 ICMPv6 frames and **no type-134 at all** — and before the repair, 75 s on each of `vlan225` and `vlan226` held nothing either. That was read as "this box's RAs are invisible to a capture", which is what this bullet used to say, and it is wrong: on 2026-11-26 a 70 s capture on `vlan225` during the fault held **0** type-134 frames and a 150 s capture after the restart held **3, 51 s apart**. The earlier reading was the timer's own jitter (gaps of 35 s, 64 s and 304 s are in that journal) against captures that were too short, not an invisible packet. So a capture *is* usable evidence in both directions, and `ra-watch.nix` counts advertisements with one.
* **The gw-side meter that is *not* good enough is the multicast egress counter**, which is what `docs/follow-ups.md` proposed. `nstat Ip6OutMcastPkts` moved 36379 → 36394 (+15) in the 150 s in which only three advertisements left this box, so ~40 % of its movement is other IPv6 multicast and a dead RA timer would leave it moving; the check would never fire. Measured 2026-11-26, and it is why `ra-watch.nix` asks for the packets themselves.
* **The cadence, measured 2026-11-26 (after a restart):** 16:02:57.75, 16:03:49.75, 16:04:40.75 on `vlan225` — 52 s, 51 s, against `ra-param`'s 60. Read beside it, the journal's cadence is a weak signal — `RTR-ADVERT(vlan225)` appeared at gaps of 35 s, 64 s and 304 s, which is solicited replies, not the `ra-param` timer; ask for the *rate*, not for lines.

**Recurred a third time on 2026-11-26, and that is the one that closed the item.** `router-lan` lost carrier at 11:08:28 and regained it at 11:13:26 (five minutes of a switch being worked on); by 15:55 `services1`, `services2` and `services3` all had their `proto ra … expires` prefix routes and **no default route at all** — the fault was found by somebody running `ping -6 google.com`, which is exactly the failure this section is about. A 70 s capture on `vlan225` at 15:59 held no type-134 frame, `systemctl restart dnsmasq` at 16:00 was followed by an advertisement within seconds, and all three boxes re-installed `default via fe80::225:90ff:fed3:f0ea dev vlan225 proto ra metric 1024 expires ~1200sec` without being touched. `ra-watch.nix` is the hook that does that restart — inside the 1200 s the clients are given, so nobody should ever see the outage again.

**Recurred a fourth time on 2026-12-05, and it was *partial* — which `ra-watch.nix` did not repair until that day was amended.** `router-lan` flapped three times (03:05, 06:03, 18:29); the first two were caught and the 06:13 run repaired the whole lot with one restart, but the 18:29 flap killed the RA timers on `vlan226` and `vlan227` only — and the watcher's partial-fault path only reported, posting to Slack once per run: ~70 messages in five hours while `vlan226`/`vlan227` had no off-link IPv6, all of them describing a fault it refused to fix. The restart was done by hand at ~23:55 and the timers came back; the module now repairs a partial fault with the same rate-limited restart and posts each alert state once instead of once per run (the quiet set wobbles between runs — a late advertisement reads as fine next time — so the dedup is by state, not by message text).

**Recurred a fifth time on 2026-12-06, and the half that failed was the watcher, not dnsmasq.** The last run before it (`2026-12-06 12:10`) failed on the *unrepaired* path and posted to Slack; the box then rebooted at 13:36 and `ra-watch.timer` came back `active (elapsed)` with **`NEXT: -`**, `NextElapseMonotonic=infinity`, `LastTriggerUSec=` empty and `journalctl -u ra-watch -b` empty — it never fired once in the following 30 h. A partial fault was live that whole time: a 150 s capture at 19:39 the next day found `vlan225` and `vlan227` silent while `vlan226` advertised (the 2026-12-05 class again), and services2 was in the state this section describes — `proto ra … expires` prefixes, **no default route**, `ping -6` to an off-link address failing — found by a person asking, with no red unit and no Slack message to explain the gap.

* **The mechanism is a timer with no base, and the earlier note about it was a race.** `OnUnitInactiveSec=` alone measures from `ra-watch.service`'s `InactiveEnterTimestamp`, and a unit that has not run in this boot has none (`InactiveEnterTimestamp=` empty), so the directive contributes no elapse point and the timer lands on `infinity` instead of "already elapsed". `ra-watch.nix` used to claim the opposite from a 2026-11-26 measurement ("it fires **immediately** on the activation that creates it") and to say so in the timer's own comment, which is why there was no `OnBootSec`; on the 2026-11-28 boot the unit *had* picked up an inactive timestamp before the timer armed, and the observation held, so the race looked like a rule for 10 days. Reproduced on this box's systemd 262 with a minimal service + timer pair: `OnUnitInactiveSec` alone → `infinity`; `OnBootSec` alone → `infinity` (correctly — it is a one-shot base that elapses once and queues nothing); **`OnBootSec` + `OnUnitInactiveSec` → arms, and then re-arms every 2 min** (elapses at monotonic 108326.8 and 108447.1, 120.2 s apart). The module now declares both, and the rule generalises the way the multicast-counter lesson does: a guard whose existence depends on what a previous activation happened to record is a guard that cannot fail, which is worse than none.

* **`NEXT: -` is the whole signature, so it is now the first line to read** (`systemctl list-timers ra-watch.timer`, in the block above) — after any reboot of this box, and before concluding from a quiet journal that nothing was wrong. `auto-rollback.timer` legitimately prints `-` once its single `OnActiveSec` has elapsed; `ra-watch.timer` printing it means nobody is watching.

## "Only VLAN 225 has no internet": the tunnel's password, not the firewall

This is the one failure here that looks like a routing or nat bug and is a credential bug. The policy it is being confused with — which VLAN leaves by which uplink, and why — is `docs/router-and-dns.md`, "Which uplink each VLAN leaves by"; this section is only the time the tunnel's *IPv4 path* looked wrong. The shape, measured on the cut-over box on 2026-10-21:

* **only VLAN 225 is affected, and only for IPv4.** Every other VLAN leaves through the hub (`mark 2` → table 200) and works; VLAN 225 is the one `./firewall.nix` marks `1`, i.e. the one sent into the AAISP tunnel. The router's *own* traffic works too, because its default route is the hub.
* **everything on the tunnel's side looks right**: `ppp0` holds `81.187.223.123`, `ip route show table 100` is `default dev ppp0`, `ip rule` has `fwmark 0x1 lookup 100`, `routerNat` has `oifname "ppp0" … masquerade`, and `tcpdump -ni router-uplink 'udp port 1701'` shows LCP echo request/reply in both directions. Nothing in this directory is misconfigured in a way that check can see.
* **and every packet inside the tunnel comes back rejected** in about 13 ms, from the LNS itself: `From 194.4.172.12 icmp_seq=1 Destination Net Unreachable`. Not a timeout — an ICMP unreachable for *every* destination, including the peer's own address (`ping -I ppp0 81.187.81.187`) and the LNS's (`ping -I ppp0 194.4.172.12`). A peer that cannot route to its own address is not doing a route lookup: it is saying the session has no service attached to it.
* **the dial log says it**: in `journalctl -u xl2tpd-aaisp`, `pppd: CHAP authentication succeeded: Authentication failure`. pppd prints the message from the CHAP *Success* packet after "succeeded", and AAISP's message is literally that: the link comes up and is given an address, but the session was not authorised, so nothing is routed through it.

The cause: **OPNsense stores the PPP password base64-encoded** in `/conf/config.xml` (`<ppps><ppp><password>`), and `aaisp_ppp_password` was copied into `secrets/secrets.yaml` verbatim on 2026-10-17 — so pppd dialled with the base64 *text*. The tell is the length: 36 bytes in sops, 25 after `base64 -d` (compare hashes, not contents — AGENTS.md). Decode it before it goes into sops, and note that `/run/secrets` is rendered at activation, so the fix is `just switch` **and then** `systemctl restart xl2tpd-aaisp`: it is the unit's `preStart` that copies the password into pppd's `pap-secrets`/`chap-secrets`, and it only runs when the unit starts.

Two lessons worth more than the fix:

* **A tunnel that is up is not a tunnel that routes.** Both cutover attempts recorded "the tunnel came up, CHAP succeeded, table 100 got its default" as the uplink proven, and all of that was true while no packet ever crossed it — measured twice, on both attempts. The proof is `ping -I ppp0 1.1.1.1` from the router and a `curl` from a VLAN-225 host — traffic *through* the tunnel, not a look at its interface.
* **The failure mode is shaped like a firewall rule**, which is why it survived a cutover: the VLAN that has no internet is exactly the one the policy routing sends somewhere different. When one VLAN misbehaves and the others do not, the difference is the mark rule, so check what the marked path does (`ip route get 1.1.1.1 mark 1`) before reading the ruleset.

## Public IPv6 inbound is a rule, not a side effect

`curl -6 https://id.leighhack.org/` from the internet has exactly one thing holding it up: one line in `./firewall.nix`. IPv4 inbound is easy to see because it is a *translation* — `portForwards` names the public address, the port and the LAN box, and `ct status dnat` then admits the packet. IPv6 has no translation, so the packet from an internet client is already addressed to services1's own interface address and nothing about it looks special; the v6 forward chain's `policy drop` therefore refuses the entire public IPv6 internet, quietly and while every IPv4 test passes.

This was the state until 2026-10-21. The rule set that the retired box ran (`pf.txt` in `~/tmp/opnsense-archive-20261017` on services1) had three lines the flake had not reproduced:

```sh
pass in quick on l2tp0 reply-to (l2tp0 fe80::9e89:1eff:fe3f:0) inet6 proto tcp from any to <SERVICES1_IPV6> port = http
pass in quick on l2tp0 reply-to (l2tp0 fe80::9e89:1eff:fe3f:0) inet6 proto tcp from any to <SERVICES1_IPV6> port = https
pass in quick on l2tp0 reply-to (l2tp0 fe80::9e89:1eff:fe3f:0) inet6 proto tcp from any to <SERVICES1_IPV6> port = 8522
```

and the network publishes AAAAs for all of it: every `*.leighhack.org` vhost is a CNAME to `nginx.leighhack.org`, which answers `2001:8b0:1d14:225::20` — so the addresses the world dials are on the far side of this box, and were for four days after the cutover.

The flake's version is `publicV6ForwardRules`, one rule, in the same table as the forward chain so it cannot be installed apart from it, over the two addresses in `constants.nix`'s `PUBLIC_SERVICES1_V6` (the published AAAA, and `2001:8b0:1d14:225:d::1020` — the old box's `SERVICES1_IPV6`, still on services1 and still what headscale's DERP publishes as its IPv6). Read the rendered chain rather than this comment:

```bash
sudo nft list chain ip6 router6 forward      # the iifname "ppp0" line, and its counters
```

Three things follow from this rule, and each is a decision rather than an oversight:

* **80 and 443 only.**  The retired box's rule also let 8522 (GitLab SSH) in over v6; the 2026-10-21 post-cutover audit removed it to match the v4 policy (web plus tailscale only).  The v4 table's 3478, 50443 and 51820 were never allowed in over IPv6, so headscale's DERP has a published IPv6 address whose STUN socket is v4-only.  Opening them here would be a new listener on the network's public prefix, not a ported one.
* **`iifname "ppp0"`, not "not a VLAN"** — the hub's handoff has no public IPv6, and a rule without an input interface would let that segment pose as the internet.
* **The yunohost appliance has no v6 row** because `yunohost.leighhack.org` has no AAAA. Anything *new* that publishes one needs its address added to `PUBLIC_SERVICES1_V6`, and a vhost that publishes a AAAA on its own while this list does not know it is a vhost that works over IPv4 only, which is the failure mode this section exists to end.

The one thing this section cannot prove from inside the network: a LAN client reaching those addresses matches `ip6 saddr 2001:8b0:1d14::/48` as well, so a LAN `curl -6` passing says nothing about the new rule. Test it from a v6 address that is not in `common/config.nix`'s ACL, or read the rule's packet counter after an external probe.

## The tailnet's advertised routes only move at boot

`./uplink.nix` advertises the network's blocks and offers this box as an exit node, and on the live box `sudo tailscale debug prefs | jq .AdvertiseRoutes` says `null`. Both are true because those flags are `extraUpFlags`, and they reach the daemon only when `tailscaled-autoconnect.service` runs `tailscale up` — **at boot**. A switch changes the unit and not the node; and a `tailscale up` typed by hand on the box wins from then on, because the daemon's prefs are what it reports and nothing re-asserts them. That is what happened at the cutover: the unit timed out (`16:36:22 State = NoState` → `16:37:53 Failed with result 'timeout'`, the login it wanted was the one that could not resolve `81.187.195.17` until the inbound NAT existed), the join was done by hand, and the box has advertised nothing since — it also registered as `gw-1`, because the stale node `docs/follow-ups.md` names still owns `gw`.

So the check after a cutover, or after editing that line, is:

```bash
ssh -i ~/.ssh/agent-hop-key leigh-admin@10.3.1.1 'sudo tailscale debug prefs | jq -c .AdvertiseRoutes'
```

and it wants a **boot**, not a switch. The overlap `./uplink.nix` used to warn about — services1 advertising a different set imperatively — is gone: services1's tailscaled was removed with the headscale move, so `gw` is the only subnet router. Its routes were set by hand and approved on 2026-10-24; verify the prefs and the approved list, not the unit's state.

## Comparing the two routers, which is how to find what is wrong here

While both boxes were up there was a check better than reading this directory: ask the same question of each and compare. That is how the 2026-10-17 bugs were found. **The old box is retired now**, so the `.254` half below is history; the same instinct still works against the public resolver (`@1.1.1.1`) and against the other LAN hosts.

```bash
# historical: gw in co-existence (.254) vs the then-live OPNsense (.1)
for n in services1 services1.int.leighhack.org aibox.int.leighhack.org 3d-blue.int.leighhack.org; do
  printf "%-36s old=%-14s new=%s\n" "$n" "$(dig +short @10.3.1.1 $n)" "$(dig +short @10.3.1.254 $n)"
done
```

That loop found two real bugs on 2026-10-17, and neither was visible any other way:

* **the generated records file answered short names and not FQDNs** — `local=` makes dnsmasq authoritative for a zone and does not complete a hosts entry, so every `*.int.leighhack.org` name would have gone NXDOMAIN at the cutover. Fixed in `lib/network-tables.nix`'s `recordsHosts` (one line per address, both names on it, the old box's shape), with two assertions in `lib/check-network-tables.nix` behind it: every record's FQDN must appear in the rendered text, and the line count must equal the address count, because dnsmasq reads only the first field of a hosts line as an address and the rest as names.
* **a records change never reached the running dnsmasq** — nixpkgs restarts it only for `/etc/hosts`, and dnsmasq reads `addn-hosts` at startup. Fixed with `restartTriggers` in `dns.nix`, verified by moving a record, switching, and watching dnsmasq restart and answer the new address.

Both had a healthy-looking system: `is-system-running` said `running`, the switch exited 0, and the config read correctly. The bug was in the gap between the file and the process, which is exactly what a second router answering the same question exposes.

## How this box is deployed, and what the box itself is still for

**It deploys itself**, like every other box: `just deploy gw` from anywhere (or `just switch` here) fetches the commit into this checkout, runs `nixos-rebuild switch --flake .#gw` **on this box** and `sudo nixos-confirm` on this box in the same shell invocation (AGENTS.md's GOLDEN RULE — a confirm on another machine confirms nothing, because it confirms the local system).

That works because what it pays is bounded and local: this box builds for itself at `nix.settings.max-jobs = 2` inside a `nix-daemon` cgroup capped at 3 GiB throttled / 4.5 GiB refusing, out of its 7 GiB (`./default.nix`), so the Rust crate this box hosts (`./network-status.nix`) and its embedded wasm bundle compile here in minutes when they change and in nothing when they do not. It has built for itself since 2026-11-23; before that it delegated to aibox and held `max-jobs = 0`, and that arrangement ended because it moved the risk onto the box holding the network's engine (`machines/aibox/STRATA.md`). What this box still always pays is the **evaluation** — seconds of the network's resolver per deploy — which is the honest price of not making another machine the fleet's deploy host.

Until 2026-10-25 the routine path was the opposite: `just switch-gw` **from services1** rsynced this tree over the checkout (`sync-gw`) and pushed the closure with `nixos-rebuild --target-host`. That made services1 the centre of the fleet, kept this checkout as an rsync *mirror* — which silently ate its own `.git/config` once — and needed `--elevate=sudo` plus `NIX_SSHOPTS` to work at all. Both recipes are gone; `switch-gw` is now a one-line alias for `just deploy gw`, and this checkout is a normal one.

The box still keeps the checkout at `~/Projects/infrastructure-nix-flake`, with `git`/`just`/`jq` in its own `environment.systemPackages` (not from `common/tools.nix`, which this machine must not import because tools.nix and nas.nix arrive as a pair), and it reaches GitHub for the flake inputs over its own route out. That is for reading the tree, for `just check` (eval and format only), and for the emergency case where the push path is the broken thing: `sudo nixos-rebuild switch --flake .` locally still works, but it now compiles the dashboard crate on the router, so it is a fallback rather than the way.

Five things the box needs for that checkout to work at all, and none of them are in the flake. Three were set during the install, the fourth is a habit, and the fifth is the box's own GitHub credential (`./`'s last section in this file, dated 2026-12-01):

1. `sudo git config --global --add safe.directory /home/leigh-admin/Projects/infrastructure-nix-flake` — root's config, because `sudo` here sets `HOME=/root`, so the same command run without `sudo` writes a file nix never reads and the emergency local build dies with "repository path … is not owned by current user". Every machine in the fleet has it; it is one of the imperative pre-flight checks in `docs/network-upgrade-runbook.md`.
2. `/var/lib/sops-nix/key.txt` — the network's age key, `root:nixbld 0440`, from services1. Needed for a local evaluation/build of this box's config; when the deploy is pushed from services1, *that* box's copy is what the evaluation uses.
3. `~/.ssh/agent-hop-key` (+ `.pub`) for `leigh-admin` — the fleet's shared hop key: the identity every LAN `ssh`, `git fetch` and `nix copy` to another flake box offers (`common/ssh-hop.nix` puts it in the system `ssh_config`, rule 32). It is *not* what reaches GitHub: that is the box's own `~/.ssh/id_ed25519` since 2026-12-01, and until that date this box had no other credential and carried services1's checkout as a remote named `infra` — see the section at the end of this file.
4. The tree is a **normal checkout** at the deployed commit: `just deploy gw` (or `just switch`) fetches the commit into it — from GitHub where the box has a key, otherwise from whichever box ran the recipe over the hop. It is no longer an rsync mirror of the admin's working tree, so a divergence from what was deployed cannot go unnoticed: `git log -1` here is the commit that built the running system.

**But "normal checkout" is a claim about the future, and it was false from 2026-10-31 to 2026-11-03** — which was the `infra`-remote era, and the shape of it is why that remote is gone (last section). What follows is quoted as history; the fetch source named in it is `infra` and today that line is `git fetch origin main`.

This box had no GitHub key, so `deploy`'s first `git fetch -q origin` fails silently (`2>/dev/null`) and the recipe fetches from `infra` — services1's checkout — and `git merge --ff-only FETCH_HEAD`. On 2026-11-03 that merge refused, and the reason was that the three newest commits **here** (`3b2e424`, `a874d1f`, `21c7034`, the cam8 pin and its two doc follow-ups) were *duplicates*: same subjects, same content, different hashes, because the work was committed on this box and again on services1. Two histories with one content is not something a fast-forward can express, so the deploy exited 128 having touched nothing — which is the recipe being right, and the only reason the box was not silently switched onto a commit that is not the network's.

The repair, in the order that keeps the proof rather than trusting it (all of it done 2026-11-03, and worth repeating if `deploy` ever says `Not possible to fast-forward`):

```bash
cd ~/Projects/infrastructure-nix-flake
git log --oneline main ^FETCH_HEAD                 # what only this box has
git diff --stat <that> FETCH_HEAD                  # and is it content, or a rewrite?
git tag gw-divergent-$(date +%Y%m%d) main          # keep the old line reachable
git fetch origin main && git reset --hard FETCH_HEAD && git log --oneline -1   # `infra` in 2026-11-03's run
```

What makes `reset --hard` honest here rather than destructive: the tree diff between the two heads was **additive plus one rewrapped AGENTS.md line**, so this box held no work of its own — `git cherry FETCH_HEAD main` says which of the local commits have an equivalent upstream, and it said so for two of three, with the third's content arriving upstream under a later rewrite. Reading the tree diff is the check; the tag is the insurance. Then `deploy` fast-forwards from now on, and `git log -1` means what the claim above says it means.

The push path (`--target-host`, retired 2026-10-25) had two gotchas worth keeping if it is ever reintroduced, both hit for real:

* **`--elevate=sudo` is not the default.** This nixpkgs ships `nixos-rebuild-ng`, which does not elevate remotely where the old shell script did, so without the flag the deploy builds, copies, and dies with `Permission denied` creating the profile symlink. Running the *client* under `sudo` does not substitute for it — the elevator is a separate decision from the client's uid.
* **`--target-host` uses plain ssh, and the default identity is not authorised here.** It needs `NIX_SSHOPTS="-i ~/.ssh/agent-hop-key -o BatchMode=yes"` (which `just switch-gw` sets); and the copy needs **daemon trust**, which is what `nix.settings.trusted-users` in `configuration.nix` grants. Without the latter the push dies with "lacks a signature by a trusted key". Neither exists on a fresh install, so the first generation has to be laid down by `nixos-install` from the installer, or streamed into the disk's store as root (`nix-store --export … | sudo nix-store --import`) — which is how gen 2 arrived.

Two more things about this box that its files do not mention, both worth knowing before you read `/run/secrets` and wonder:

* `common/sops.nix` declares two *shared* secrets (`immich_oidc_client_secret`, `status_dashboard_lan_token`) for every machine that imports it, so they render on the router too. Harmless (root:secrets, 0440) and the price of one shared secrets module; `machines/gw/sops.nix` owns only the router's own.
* The tailnet node joined as **`gw-1`**, not `gw`: headscale already had a node called `gw` (id 15, 100.64.0.11, registered 2025-08-25, offline since 2026-04-13; `docs/follow-ups.md` has it). Rename or expire that one before the cutover, or the tailnet has two `gw`s and the ACLs and the humans reading them mean different machines.

## Its own GitHub credential, and the `infra` remote that went with it (2026-12-01)

Until this date the router could not put a commit on GitHub, which is the only reason it carried a second remote: `deploy`'s `git fetch -q origin` died, the recipe fell through to the peer fetch, and `git fetch infra main` — services1's checkout over the hop — was the only hand fetch that worked here. That is the arrangement whose failure mode is two sections above, and on 2026-12-01 the box grew a credential of its own and `git remote remove infra` took the peer away, so `git remote -v` here answers `origin` alone exactly as services1 and aibox answer it, `just repo-status` reads this box as `remotes=origin … origin=reaches<rev>`, and `git status -sb`'s `ahead N` became a live comparison rather than one against a ref this box could never refresh. Removing the remote removed its tracking refs too; the checkout also carried `refs/remotes/relay/main`, whose *remote* was already gone (the fossil of the 2026-10-27 agent-forwarded relay in `machines/services2/README.md`) — `git merge-base --is-ancestor` proved that commit contained in `origin/main`, so `git update-ref -d` pruned it. A tracking ref for a remote that no longer exists is the same class of fossil as an `origin/HEAD` pointing at `refs/remotes/infra/main` (`docs/network-upgrade-runbook.md`): nothing fails, `git log --all` just lies.

**The credential is a repo-scoped deploy key, not a key on the account** — the same decision `machines/services3/README.md` ("Getting commits on and off this box, on its own") records and for the same reason: `ssh -T git@github.com` on services1 and aibox answers `Hi cjdell!`, i.e. an account key reaches every private repository that account can, including the thingino firmware repo whose history carries the cameras' Wi-Fi PMKs (rule 30). Here the handshake answers `Hi leigh-hackspace/infrastructure-nix-flake!`, which is the deploy-key identity: this repository, and nothing else, in both directions. `AGENTS.md` rule 33 is the rule, that services3 section is the worked procedure, and `docs/follow-ups.md` keeps the one box still on the relay.

The receipts, half on this box and half deliberately not:

* The private key is the box's own and was made on it: `ssh-keygen -t ed25519 -N '' -f ~/.ssh/id_ed25519 -C gw@leighhack.org`, `MD5:7f:fd:5f:3b:51:78:31:f1:af:71:95:2f:42:89:cb:ac` (`ssh-keygen -l -E md5 -f ~/.ssh/id_ed25519` re-reads it). The file *name* is load-bearing: `id_ed25519` is one of the names ssh tries with no config at all, which is why a credential needs no stanza and why `common/ssh-hop.nix` must stay keyed to `common/hosts.nix`'s addresses — a `Host` block that named the hop key is the documented way to put the LAN key on the GitHub remote (rule 32).
* The grant is off-box state this flake cannot see, read back from the only box with `gh`: `gh api repos/leigh-hackspace/infrastructure-nix-flake/keys --jq '.[]|{title,read_only,verified,created_at}'` on services1 answers `gw (router, 2026-12-01)` with `read_only: false`, `verified: true`, `2026-12-01T14:30Z`, next to `services3 (bench box, 2026-11-23)`. `read_only=false` is load-bearing: a read-only key authenticates a push and then refuses the write, which reads as a broken remote rather than as the wrong grant. **A deploy key cannot be added twice** (re-POSTing the same material is refused `key is already in use`) so a rename is delete-then-recreate, which is the one window in which this box cannot push.
* Proven in both directions on 2026-12-01 with `SSH_AUTH_SOCK` unset (docs/nix-dev-workflow.md: a dead agent socket makes a hop *hang*, silently — the harness's own variable on this box pointed at a socket that no longer exists while a live forwarded one sat two characters away in the same directory): `git ls-remote origin HEAD` → `01dc409…`, `git fetch origin` → ok, then the write half as a **scratch branch** because pushing a commit GitHub already has is a no-op that never asks the grant — `git push origin HEAD:refs/heads/key-check-gw` → pushed, `git push origin --delete key-check-gw` → deleted, `git ls-remote origin refs/heads/key-check-gw` → empty, residue 0.
* The **host** half was already flake config here (`grep -c github /etc/ssh/ssh_known_hosts` → 3, `common/ssh-known-hosts.nix`), so nothing was hand-pinned to make this work and a reinstall still reaches GitHub.

**What this does not change about the router.** It is still not the fleet's build host: every build-shaped recipe refuses on this box (`_build-host-guard`) and the router's gate is `just check-eval`, so what it does with GitHub is fetch a commit and read the flake inputs, never compile for another machine (rule 22) — and `just deploy gw` still runs its switch and its `nixos-confirm` in one invocation here (rule 4). The peer-fetch fallback inside `just deploy` is **not** dead code either: it is how `services2` gets a commit (no credential, `machines/services2/README.md`), and it fetches from **whichever box ran the recipe**, which is the whole difference — the removed `infra` remote was a *named* centre, and the fallback is deliberately centreless, so no box is the fleet's deploy host.

## Netboot is a two-box path, and the split is easy to get wrong

The generated `dhcp-boot` lines name `/etc/tftp/undionly.kpxe` and `/etc/tftp/ipxe.efi` with `common/hosts.nix`'s `aibox` address as the server. **aibox is the TFTP server** — `machines/aibox/netboot.nix` runs `in.tftpd -l -a 10.3.1.32:69 … /etc/tftp`, and those paths are its `/etc/tftp`, not this box's. The router serves the DHCP answer only; it has no `/etc/tftp` and no `enable-tftp`, which is deliberate (the bootfile name is what the client asks the named server for, so the path and the server address are one fact and `./lib/network-tables.nix` keeps them together). Moving netboot to the router means moving the three files *and* the server address, not one of them.

## A second router was considered on 2026-10-27 and not built

The question was "another dual-NIC box, two `gw`s with HA — OPNsense did it with CARP". The whole answer is `docs/router-ha.md`; the four findings worth having before anyone asks again:

* **The retired appliance never configured CARP or pfsync.** Its `config.xml` holds two `ipalias` virtual IPs with empty `vhid`, and a `<hasync>` section whose only content is `pfsyncversion=1400` — a default that looks like a decision — plus `disconnectppps=0` and empty `pfsyncinterface`/`pfsyncpeerip`/`synchronizetoip`. `docs/follow-ups.md` carries the correction to "disabled": it was never filled in, so there is no redundancy to miss.
* **This network already tolerates ~20 minutes of a dead router** — 24 h leases renewed at ~12 h, and `ra-param`'s 1200 s router lifetime — and a replacement running the same tables does not NAK anyone (`dhcp-authoritative` is safe precisely because the tables are the same). A rehearsed cold spare therefore covers the failure this box can actually suffer, while VRRP's 1–3 s covers process crashes, which `INFRA.mkNeverGiveUpOverride` and `Restart = "always"` already do on the box.
* **CARP's seamless half is state, not the address.** pfsync on FreeBSD; on Linux that is `conntrackd` in FTFW mode (in nixpkgs, no module, needs a crosslink and identical NAT on both). Without it a failover resets every established connection, because the new master holds no NAT binding for the return traffic. nixpkgs' literal CARP, `networking.ucarp`, is IPv4-only and so cannot float this network's front-door address.
* **The tunnel gates everything else.** `ppp0`, the routed `81.187.195.17/29` and the delegated `/48` are one AAISP session, and VLAN 225 must egress it in both directions, so no floating address moves the public door until AAISP says the block follows a failover dial. Everything else in `docs/router-ha.md` protects the LAN only.

One correction this directory should own: the check named above as refusing "a table where [`hosts.router`] is not one of this box's own" is **table-scoped, not box-scoped** — it never asks which machine is evaluating, and `machines/gw/int-dns.nix` only compares this box's vhosts against the table, which a second box running the same directory satisfies. So no guard in this repo refuses a duplicate router: a second `gw` renders a byte-identical dnsmasq conf and evaluates green. Only the cabling currently says there is one router, and that is the same fault shape the deleted co-existence mode left behind.

## Facts that were read off the old box, and what is still open

The old box was reachable until 2026-10-17, and its config, pf rules, interface state and generated PPP files were archived under `~/tmp/opnsense-archive-20261017` on services1.  What that settled:

| Fact | Where it went | State |
| --- | --- | --- |
| LAN/uplink MACs | `hardware-configuration.nix` `links` rules | **read and proven** on the live box; which physical port is which is still an assumption (re-check `ip -br link` when the handoff cable moves) |
| The uplink takes its address from the hub by DHCP | `networking.nix` `10-uplink` | **read**: old `enc0` was `192.168.20.41` on the hub's handoff, and networkd now requests the same |
| L2TP endpoint, username, password | `constants.nix`, `sops.nix`, `uplink.nix` | **read**: `194.4.172.12`, `lhc1@a`, and the password is now `aaisp_ppp_password` in `secrets/secrets.yaml` |
| Tunnel MTU and keep-alive | `uplink.nix` pppd options | **read**: `ifconfig l2tp0` was MTU 1460, and the old keep-alive was `10 60` |
| The peer's IPv6 default | `constants.nix` `UPLINK_TUNNEL_PEER6` | **read**: `fe80::9e89:1eff:fe3f:0` from `netstat -rn -f inet6` |
| AAISP's dial script | replaced by `xl2tpd` | **not needed**: `xl2tpd` is the daemon pppd's `pppol2tp` plugin expects, and it dials the same L2TP endpoint |
| The static hosts' **IPv6** addresses, and the two NPT66 rules behind the `*d::/64` ones | **not carried over**, deliberately left out rather than missed: `dns.nix` sends `option6:23,[::]` with `ra-only` ranges and the ruleset has no NPT66, so the fourteen `<hosts>` bindings survive in `common/dns-records.nix` as answers with nothing behind them | **read, and now refused**: the old `config.xml` shows `<dhcpdv6>` with **no `range6`** (fourteen per-host bindings, never a pool) and two NPT rules (`fd99:dead:beef:225d::/64` → `2001:8b0:1d14:225d::/64`, same for `227d`); twelve records were emptied of it on 2026-10-26 and `./lib/check-network-tables.nix` refuses a record whose IPv6 is outside every advertised /64. What it cannot refuse is *in-prefix but unowned* — the test for that is `ip -6 neigh show` here (`INCOMPLETE` = nobody holds it). `docs/router-and-dns.md`, "And the IPv6 half, which is the half that was lost" |
| The tailnet's `ts.leighhack.org` resolver address | `dns.nix` `server` line | **read**: `100.100.100.100`, exactly as the placeholder guessed |
| The routes the old box advertised to the tailnet | `uplink.nix` `--advertise-routes` | **open**: the new list is the network's aggregate blocks; headscale still has to approve them for this node, **and the live node advertises nothing at all** — the flags are boot-only and the cutover's join was typed by hand (see "The tailnet's advertised routes only move at boot") |
| Public IPv6 inbound | `firewall.nix` `publicV6ForwardRules`, `constants.nix` `PUBLIC_SERVICES1_V6` | **read and implemented 2026-10-21**: the old box's three `pass in on l2tp0 inet6 … to <SERVICES1_IPV6>` rules (:80, :443, :8522), which the flake did not have for its first four days. The same day's post-cutover audit cut 8522, so it is **80/443 only** now — see "Public IPv6 inbound is a rule, not a side effect" |
| The tailnet's own address block | `common/config.nix` `TAILNET_V4`/`TAILNET_V6` | **read**: `<alias name="TAILSCALE">` was `100.64.0.0/10, fd7a:115c:a1e0::/48`, and headscale allocates from that /10 — three copies of the fact here said /16 until 2026-10-21 |
| The upstream resolvers | `dns.nix` `server` | **read**: `<dnsserver>` was 9.9.9.9, 8.8.8.8, 1.1.1.1, 8.8.4.4. `dnsallowoverride` (letting the uplink's DHCP hand back resolvers) is deliberately **not** inherited |
| Interface offload knobs | nothing | **read but not ported**: `<Interfaces><settings>` disabled checksum, segmentation and large-receive offloading and the VLAN hardware filter. Those are FreeBSD-driver-era settings; Linux's defaults for `e1000e` want them on, so this is recorded rather than copied — if the tunnel ever misbehaves on TCP, this is a difference from the box that worked |
| VLAN 50 (`MILL`) | absent from `common/vlans.nix` | **read and deliberately absent**: the old box defined `vlan0.50` on `em0` and put no interface on it (the uplink was untagged `em3`, `192.168.20.0/24`). If the mill's handoff is ever re-tagged, this box needs a netdev for it |
| Config backup (`sftp` to `nas2`, 60 copies) | nothing | **not ported, and the gap is now almost nothing**: the config is this tree and, since 2026-10-22, so is its DNS — both `addn-hosts` files are store paths generated from `common/dns-records.nix` and `common/int-dns.nix`, so a rebuilt box answers exactly what this one answers. The only mutable state left is `/var/lib/tailscale` (the node key), which has no backup, and the `backups@nas2` id_ed25519 that job used is still authorised on the NAS for a box that no longer exists |
| The OpenVPN server | `openvpn.nix` | **read but not migrated**: one TUN server `MembersVPN`, UDP 1194, pool `10.3.254.0/24`, push `10.3.0.0/16`, Authentik LDAP auth (`Members`, LDAPS to 10.3.1.36:636 with a `cn=pfsense-gw` bind DN), certificates in the old XML. It was reachable from the internet: `pass in on l2tp0 proto {tcp,udp} from any to any port = openvpn` |
| How the network's IPv6 prefix arrives | `networking.nix` `10-tunnel` and `50-vlan226/227` | **read**: DHCPv6-PD, `/48` hint, VLAN id as `SubnetId`; networkd now requests it and assigns the per-VLAN /64s |
| The old box's firewall | `firewall.nix` | **read**: `pfctl -sr`/`-sn`/`-sa`; the per-VLAN `route-to` split is copied as fwmark policy routing |

Still open for the cutover itself: the old box's **OpenVPN server** and its **port-forward/round-robin NAT rules** are not reproduced here (the tunnel and the LAN routing are).  If those are still in use, they need a follow-up before the old box goes away for good.  `network-status` was the last OPNsense-shaped tool; it was ported **and moved onto this box** on 2026-10-21 (`./network-status.nix`, a DynamicUser reading the local `/proc` and `/sys`).  The last tool that still spoke to this box from outside it — `crates/dns-sync`, ssh'ing in from services1 to append DNS records — was deleted on 2026-10-22; `common/int-dns.nix` is that feature now.

## Known-incomplete, by name

* **The front door is live and `services1` is an origin** (`http.nix`, the migration in `docs/router-front-door-migration.md`, **deployed 2026-10-24**). `common/int-dns.nix`'s `frontDoor` is `gw`, so `/etc/dnsmasq-int-vhosts.hosts` answers 10.3.1.1 (hash `aa35bcf…`) and every name is terminated here. `services1` keeps only its app-shaped origin vhosts on :80 behind `CONFIG.ROUTER_ONLY`; a direct request to it from the LAN is 403, and its `int-dns.nix` guard compares those vhosts to the table's origin rows. The origin-reachability forward rows in `./firewall.nix` shipped in the same switch as the flip — before it they would have cut clients off from the box still serving them. `headscale`/`headplane` moved here too (`./headscale.nix`), with their state copied while services1's units were stopped; the node list survived, which is the proof. The part the first deploy could not test in advance was **renewal**, and the deploy learned what that looks like anyway, because the first issuance *failed*: lego lost the propagation check for `_acme-challenge.int` — its own two SANs, one TXT name, and a public resolver answering from a cached negative about a record the CA had already confirmed — and nixpkgs then wrote a **minica self-signed certificate** with no red anything: nginx `active`, both acme units `Result=success`, `nginx -t` clean, the canary answering 200, and a client-visible `issuer=CN=minica root ca …`. Three things follow, all of them in `./http.nix`: `security.acme.defaults.extraLegoFlags = [ "--dns.propagation.wait=120s" ]` — stop asking a resolver and let the zone settle, which is what actually issues the cert (`dnsResolver` names the resolvers and cannot un-teach them); **`sudo systemctl start front-door-cert-check.service` after any switch here**, which reads the *issuer* because nothing else can; and no new timer on this box written as a monotonic one — `OnBootSec` on a box that has been up past its window fires the instant the unit appears, and a unit failing *during* activation fails the switch, which arms `auto-rollback`, which here means rebooting the network's router over a health check's opinion.

* **`/var/lib/dnsmasq/names.hosts` is dead weight, deliberately, for one deploy.** It is no longer in dnsmasq's `addn-hosts` list (`./dns.nix`), so nothing reads it, but tmpfiles still creates it — because a generation built before 2026-10-22 names it and `system.autoRollback` can put that generation back within five minutes of a switch, and dnsmasq **exits** on a missing `addn-hosts` file. Deleting the file in the deploy that made it dead therefore turns a rollback into a router with no DNS. The follow-up (file + tmpfiles rule, together, in a later deploy) is in `docs/follow-ups.md`. Its contents are in git: every line of it is now generated from `common/dns-records.nix` and `common/int-dns.nix`, and the 2026-10-21 snapshot is `/var/lib/dns-sync-backups/` here and on services1.
* **The LAN port is doing 100 Mbit, not gigabit** (measured at install). Cable, PHY, or the switch port it lands on. Irrelevant while it is a shadow; it is the ceiling on every byte the network sends once it is not, so read the switch port's own config before blaming the NIC.
* **`mitigations=off` is deliberately absent** from this box's kernel command line, unlike the other three machines. The tradeoff is `common/base.nix`'s to make, and the cutover is the moment to make it for this box; `hardware-configuration.nix` says why the installer did not decide it.
* **OpenVPN is off** (`infra.gw.openvpn.enable = false`). An OpenVPN listener with guessed certificates on the network's public address is worse than none; the firewall rule for its port lives in `openvpn.nix` so it cannot outlive the service. The facts needed to turn it on are in the table above. **This is a service the network had and no longer has**: the old box let members dial `vpn.leighhack.org` from the internet over TCP *and* UDP 1194 and auth'd them against authentik's `Members` group, and nothing here does. Reviving it needs a decision plus three secrets that were in the old box's XML (the CA and its key, the server cert and its key, and the LDAP bind password), so it is `docs/follow-ups.md`'s problem, not a flag to flip.
* **The `nftables` unit gets no never-give-up override**, unlike every other unit here, because it is `Type=oneshot` and systemd does not restart those. What protects the ruleset instead: nixpkgs validates it against a user-mode kernel at *build* time (`networking.nftables.checkRuleset`, which has already caught two real mistakes in this file), and `reloadIfChanged` re-applies it on switch.
* **The VLAN match form is unverified.** `firewall.nix` emits both `vlan id N` and `iifname "vlanN"` per VLAN because they match at different points in the kernel's VLAN path and which one is redundant is a question about the real box. Read `nft list ruleset` and the counters on it, then delete the half that never matches. The box now *loads* the ruleset, so those counters are readable — and they are all zero for forwarded traffic while co-existence is on, which is expected and is not evidence of anything.
* **`system.stateVersion` is `26.05`** — the installer's release, which is a measurement of this disk rather than a copy of another machine's value. It is the one number here meant to disagree with the flake's nixpkgs (26.11-pre).

## Re-installing this box, or installing the next one

The procedure that actually produced the current box, including the steps that are easy to skip and one reboot away from an unbootable machine:

1. Boot the installer, get onto the network, and **partition the target disk** (the old OS is not "going away": `wipefs -a`, then GPT, 1 GB ESP (`esp`, fat32), the rest ext4, `mkfs.vfat -F 32`, `mkfs.ext4`, mounted at `/mnt` and `/mnt/boot`). If the disk was partitioned earlier in this session, `partprobe` and `udevadm settle` before `mkfs` — the node for the new partition may not exist yet.
2. `nixos-generate-config --root /mnt`, then put the flake's `hardware-configuration.nix` in place of the generated one. The generator cannot know the two `links` rules (`matchConfig.MACAddress` + `linkConfig.Name`); the MAC in `ruleConfig` is a silent no-match, which is how this file was first written.
3. Lay the closure on the **disk**, not in the live system: `nix copy --to /mnt`, or `nixos-install --store-path <toplevel>` — which builds nothing and copies nothing, it only registers and links. Then `nix-env --store /mnt -p /mnt/nix/var/nix/profiles/system --set <toplevel>`. **The trap:** a live image's `/nix/store` is an overlay, so a copy that never named `/mnt` leaves 12 GB of store that the reboot deletes, and every command in between looks like it worked.
4. Put the sops key at `/mnt/var/lib/sops-nix/key.txt` (`root:nixbld 0440`; the gid is `nixbld`'s because `common/sops.nix` reads the file during *evaluation*) and `touch /mnt/etc/NIXOS`.
5. Set the root password **on the disk** (`nixos-enter -c '/nix/var/nix/profiles/system/sw/bin/chpasswd'`), because the flake sets no `passwordFile` and a fresh NixOS has no console login. Do it while the installer is still reachable.
6. Install the bootloader, because step 3 skipped the step that does it: `NIXOS_INSTALL_BOOTLOADER=1 nixos-enter -c '<install-systemd-boot.sh>'`, taking the script's path from the new system's own `INSTALL_BOOTLOADER` export in `<toplevel>/bin/switch-to-configuration` — running the *new system's* copy is what keeps the installed version the one `switch` will use. Verify the ESP has `loader/entries/` and `EFI/systemd/` before rebooting.
7. Check the firmware will boot it: `BootOrder` under `/sys/firmware/efi/efivars`. The installer's USB entry is a live one and disappears, but a `Windows Boot Manager` entry pointing at a disk you just erased does not, and it outranks the new entry until something fixes the order.
8. Then unmount, reboot, and **confirm on the way back in**: `sudo nixos-confirm`, and `readlink -f /run/current-system /nix/var/nix/profiles/system-good` equal. Note that on a fresh install there is no `system-good` yet, so the rollback timer disarms itself (`No generation is marked as good yet`) instead of saving you: the first confirm creates the safety net rather than checking it, and it has to be in the same invocation as the switch that needed it.
9. Then the four imperative facts from the section above, after which `just switch` here (or `just deploy gw` from anywhere) is the way forward.

## Do not build on this box

This is a router: 4 cores, 8 GB, and the DNS/DHCP answer for every VLAN. It **builds for itself, bounded** (since 2026-11-23 — `./default.nix`): **`nix.settings.max-jobs = 2`** of its 4 threads, and `nix-daemon.service` capped at **3 GiB (`MemoryHigh`, throttled) / 4.5 GiB (`MemoryMax`, refusing)** so that a stray `rustc` can be slowed or stopped but cannot take the box. Before that it delegated everything to aibox and held `max-jobs = 0`, which was a guarantee rather than a feature: nothing could fall back to compiling here. The bound is the same guarantee with a different shape — the router's own switch may compile, the fleet's gate may not (`_build-host-guard`). Check it with `nix config show | grep max-jobs` and `systemctl show nix-daemon -p MemoryHigh -p MemoryMax --value`; `/etc/nix/machines` is declaratively empty now. The garbage-collection half of the old build module is still switched off for this box (`infra.nixGc.enable = false` in `./default.nix`) — a router should not be rewriting its own store on a timer, and `system-good` is the rollback profile's own GC root.

That makes the *accident* harmless; it does not make building here correct. Evaluation still costs this box CPU, which is why the build-shaped recipes stay guarded and why a local `just switch` is the *deploy* and not a build host.

`nix develop` used to be a build: the one devShell this box had pinned `CRANE.wasmBindgenCli`, which is compiled with cargo, so entering it here compiled on the gateway. On 2026-10-21 a `just check` on this box ran `just fmt-check` → `nix develop` and put four `rustc` processes on the gateway. Two changes keep them off: `devShells.default` builds nothing (the wasm toolchain lives in `devShells.wasm`, which nothing on this box has a reason to enter), and the justfile keeps the recipes apart — `just check` and `just fmt` evaluate/format only (`nix flake check --no-build`, `nix fmt`), and the build-shaped recipes (`test`, `clippy`, `check-build`, `build-frontend`, `filestore-*`, `switch-gui-test`) refuse here via `_build-host-guard`. Run those from aibox. `just switch` is not one of them: it deploys the box it is run on, and since 2026-11-23 that means a **bounded** compile here when a crate or nixpkgs moved — the box hosts a Rust crate (`./network-status.nix`), and it is 2 jobs inside a capped cgroup rather than the 4 unbounded processes of 2026-10-21 — which is also what `just deploy gw` from elsewhere does. If the build cannot fit in the cap it fails instead of reaching outside it, which is the point. Mechanism and the incident: `docs/nix-dev-workflow.md`, "The router builds for itself, bounded".

Do not read the Nix to find out what the router will do; read what the Nix produced.

```
nix build .#nixosConfigurations.gw.config.system.build.etc -o /tmp/gw-etc
less /tmp/gw-etc/etc/dnsmasq.d/network.conf      # the generated leases and ranges
less /tmp/gw-etc/etc/systemd/network/            # netdevs, addresses, the uplink
cat /nix/store/…-nftables-rules                  # the ruleset (find it: nix build -o … .#…etc)
nix build .#nixosConfigurations.gw.config.system.build.toplevel -o /tmp/gw-top   # slow
```

On a running box: `nft list ruleset` (read-only), `systemctl status pppd-aaisp-tunnel`, `journalctl -u dnsmasq -n 50`, `dig @10.3.1.1 services1.int.leighhack.org` — and if you are on a generation still in co-existence, `@10.3.1.254` is where *it* answers; comparing the two answers is the fastest way to tell whether the tables and the live box agree — `ip -4 addr` and `ip route show default` (one default route, via the old router), `sudo tailscale status --json | jq .Self.AllowedIPs`, `tail /var/lib/dnsmasq/dnsmasq.leases` (empty, and it has to stay empty until the cutover), `ip -d link show vlan225`.

## Security notes

**What the internet can reach (audited 2026-10-21, after the cutover).** Read the live rules rather than this list — `sudo nft list chain ip routerNat dstnat`, `ip6 router6 forward`, `ip routerIn input` — but the intended set is:

| From the internet | Port | What |
| --- | --- | --- |
| 81.187.195.17 | tcp 80, 443 | this box: nginx, every `*.leighhack.org` vhost |
| 81.187.195.17 | udp 3478 | headscale DERP STUN → this box's 3479 (DNAT onto the router) |
| 81.187.195.18 | tcp 80, 443 | the yunohost appliance |
| `2001:8b0:1d14:225::1` | tcp 80, 443 | the same vhosts, no NAT (the DO AAAA moved here) |
| gw itself | udp 41641 | tailscale's direct data plane (both families) |

The retired box's 8522 (GitLab SSH), 50443 (matrix/livekit) and 51820 (WireGuard to the NAS) forwards were removed on 2026-10-21: not web, not tailscale, and 8522/50443 had no listener left on services1.  Nothing else on the gateway answers from the WAN: DNS and DHCP are `iifname "vlan*"`/`tailscale0`, SSH is source-gated by the ACL below, `network-status` is `10.3.1.20` only, and the L2TP daemon's 1701 listener is not in any input rule (the tunnel's own replies are `ct established`).

**The `*.int` front door is `iifname`-scoped for the same reason, and that is not a slip** (`frontDoorRules`, 2026-10-24). nginx now listens on 80/443 here, and the rules that admit traffic to it name the *interfaces* dnsmasq serves — `vlan*` and `tailscale0` — rather than `ip saddr ${aclV4}` the way the SSH rule two lines below does. The ACL contains five public ranges (next paragraph), this box has public addresses of its own (`2001:8b0:1d14:225::1`, and the tunnel's IPv4), and the only thing that keeps `*.int` a private namespace today is that **no public address answers one**. An ACL-shaped rule would have put the internal vhosts on the internet for five lucky sources; the interface rule puts them where the names resolve, which is the invariant worth stating: *if you can resolve it here, you can reach the door here*. The public half is separate and is now live: `portForwards` translates the DMZ address onto this box and `publicInboundRules` admits 80/443 (and DERP's 3479) arriving on the tunnel, while the certificate covers the public names. Put a public vhost on this box without moving the DO AAAA and IPv6 clients will still dial services1's old address, which no longer holds a certificate.

Which is also why the match stays by interface and never becomes `ip saddr ${aclV6}`. Once `*.int` answers at this box, one of its three addresses (`2001:8b0:1d14:225::1`) is inside a publicly routed prefix, so "no public address answers an internal name" stops being the sentence that protects it — the sentence that keeps protecting it is that a packet arriving on `ppp0` is not on `vlan*` or `tailscale0`, and is dropped by the input chain's policy. The address was never the boundary here; the interface is.

**The ACL is a source exception, and it is wider than the port policy.** `common/config.nix`'s `LOCAL_NETWORK` contains six *public* ranges — `51.148.168.145/32`, `217.155.231.1/32`, `2a02:8010:6680::/48`, `2a02:8011:d000::/48`, `2a0a:ef40:154a::/48`, `2001:4860:7::/48` — alongside the LAN and tailnet, and both the input SSH rule and the forward chain trust the whole ACL.  So from those addresses port 22 is open and forwarded traffic on *any* port is admitted, which is not "80/443 + tailscale".  On top of that, `sshd -T` reports `passwordauthentication yes` (NixOS' default), so anyone in the ACL who reaches 22 can attempt a password even though the fleet's access is key-based.  Moving those admins to the tailnet (their nodes are already there) or splitting `LOCAL_NETWORK` into "service clients" and "routable admins", and disabling password/KbdInteractive auth, are the next security decisions; neither is changed here because both can lock someone out.  `docs/follow-ups.md` carries them as open items.

**ICMP echo is answered on every interface**, v4 and v6, so the router is pingable from the internet. That is not a port and is needed for diagnosing a dead uplink from a laptop with no DNS; it is noted because it is the one other WAN response.

* **One router, by construction.** There is no mode that can make this box a second authoritative DHCP server or a second RA advertiser: `common/vlans.nix` gives it `.1` on every VLAN, `./lib/check-network-tables.nix` refuses to evaluate if any VLAN's own address falls inside a dynamic range or is claimed by a reservation, and the assertions run as a module as well as via `just check`. The failure that class is an availability attack on the whole network launched by a well-meant deploy, which is why it is an eval error rather than a paragraph of advice. What is left of it is behavioural, not declarative: two routers cannot be told apart by reading one of them, so the four checks near the top of this file are run on the box.
* `--dev-user`-style test hooks do not exist here, and nothing in this directory listens on the WAN: dnsmasq's `interface=` list is the VLANs only (the old box's generated file listed every interface OPNsense knew, WAN included, because it was generated wholesale from `<Interfaces>`).
* The old box's admin UI on 443 is **not** opened. There is no web UI to reach; ssh from the network's ACL is the way in.
* The input chains are `policy drop`. Secrets are read by PID 1 from `/run/secrets/<name>` and referenced by path — no secret appears in this directory, in a rendered unit, or in a transcript.
* The firewall's boundary is `common/config.nix`'s `LOCAL_NETWORK`, the same table the network's nginx servers read. The per-VLAN rules are anti-spoofing, not a boundary, and are documented as such in `firewall.nix`.
