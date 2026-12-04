# MODULE — NixOS module; in a machine's module list or a directory's imports, never read as data.
# The network tools every box must have, in one list, read by both `commonModules` and `routerModules`.
#
# Why a module of its own and not a few lines in `common/tools.nix`: `flake.nix`'s `routerModules`
# deliberately does not import tools.nix, because that file's `wait-for-network` unit reads
# `config.infra.nas.host` and so the two are added and removed as a pair. This file has no NAS
# dependency, so the router can read the same list as every other box — which is what makes "every
# box" actually true instead of "every box except the one that has been carrying these tools by
# itself since the WAN incidents" (`machines/gw/wan-backup.nix`, which now keeps only the USB,
# serial and process half).
#
# **Measured 2026-12-04, the day the gap cost a diagnosis:** services2's I211 had wedged transmit
# queue 1 — the MSI-X vector for that ring (`lan-tx-1`, IRQ 92) has never fired in that boot while the
# other four count normally — and the fault could only be read through `/proc/interrupts` and sysfs,
# because `ethtool` was on exactly one machine. `ethtool -S` is that card's ring error counters and
# `ethtool -L` is the only way to take traffic off a ring that will not drain; without the package the
# only repair available from the box was a per-CPU XPS mask written by hand. `dig`, `nslookup`, `mtr`
# and `iftop` were missing on the same five boxes, and the router had all of them. Receipts and the
# causal chain: `machines/services2/README.md` ("Network"), and the open half is in
# `docs/follow-ups.md`.
#
# What each entry is for, because "network tooling" is not a plan:
#
# | package | the verb it answers |
# | --- | --- |
# | `iproute2` | `ip`, `ss`, `ip neigh`, `ip monitor` — the neighbour and route facts rules 25 and 29 are about |
# | `ethtool` | a NIC's negotiated speed/duplex/flow control, its ring counters (`-S`), its queue count (`-L`), EEE (`--show-eee`) |
# | `bind` | `dig`, `nslookup`, `host` — the `*.int` tables in `common/int-dns.nix` are asserted with `dig` |
# | `mtr` | loss and path over a window, not one packet |
# | `socat` | a bounded dial of a socket (`nc` already reaches every box through libressl) |
# | `tcpdump` | what is actually on the wire |
# | `nmap` | a port sweep — "is anything else listening here" |
# | `arp-scan` | the ARP table built by asking, not by remembering |
# | `iftop` | what is moving on the wire right now |
#
# Two are deliberately **not** here, and the reason is a warning rather than a preference: `net-tools`'
# `netstat` collides with inetutils' `ifconfig` on the same profile, and `ping`/`traceroute` already
# arrive from `inetutils` (`common/tools.nix`) plus the default profile — putting two packages on one
# name is the warning rule 9 refuses. `iputils` is therefore not re-listed here; `ping` is already on
# every box by the default profile, and this file adds nothing it would collide with.
{pkgs, ...}: {
  environment.systemPackages = with pkgs; [
    iproute2
    ethtool
    bind
    mtr
    socat
    tcpdump
    nmap
    arp-scan
    iftop
  ];
}
