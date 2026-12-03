# services4 LAN wiring — VLAN 225, **untagged**, by MAC.
#
# This is the one box in the fleet whose port hands out VLAN 225 without a tag, and the
# difference is measured rather than assumed, because services3's move (2026-11-25,
# `machines/services3/README.md`) is the receipt for what happens when you guess this
# wrong: on that box an *untagged* DHCP request on the wired NIC was answered by nothing at
# all — every offer the router makes is `tag:`-qualified per VLAN — and the port only worked
# once a `vlan225` child was put on it.  Here the reading is the opposite and it was taken
# before any of this config existed, off the box's own installer config: NetworkManager
# owning `eno1`, no VLAN device anywhere in `networkctl`, and a lease of `10.3.1.191/24`
# whose gateway the router named as `10.3.1.1` (`ip route`, read 2026-12-03).  A lease in
# 10.3.1.x with no tag on the wire means that cable's untagged/native path lands in VLAN
# 225, so this box needs a plain DHCP interface and must **not** be given a `vlan225` child:
# a tagged request on a port that is not a trunk is the same fault in the other direction —
# the tag goes nowhere and the box is unreachable after the switch that added it.
#
# What the flake still cannot state is which port on which switch this is, or whether that
# port is configured as access-225 or as a trunk with native 225; nothing here can tell
# those apart and nobody has read the switch.  It is the same class of fact services3's
# README calls out ("the port must be a **trunk**" is invisible to a flake), and the way to
# re-verify it is the same one: `ip -4 addr show lan` after a boot, and the router's lease
# table for the MAC in `common/dns-records.nix`.
#
# The NIC is renamed to `lan` by MAC rather than matched by its kernel name, as on
# services1/services2/services3: `eno1` is firmware-dependent and the MAC is not, and the
# consequence of the rename is that this box wants a **boot**, not only a switch — udev
# applies a `.link` when the device is (re)created, so the first switch writes
# `/etc/systemd/network/10-lan.{link,network}` and leaves the live interface named `eno1`.
# That is harmless here in a way it was not on services3, because the untagged lease follows
# whichever name the interface has, but read the name back before believing the address.
{config, ...}: {
  networking = {
    useDHCP = false;
    firewall.enable = false;

    # Off, not absent-by-accident.  The installer left NetworkManager in charge of `eno1`
    # (and of a laptop's worth of `wpa_supplicant`/`ModemManager`), which is fine for a
    # desktop and is the wrong owner for a box whose address the router reserves: two DHCP
    # clients on one NIC is the fault `machines/services3/vlan225.nix` documents, and NM
    # would also keep writing connection files in `/etc/NetworkManager` that no deploy can
    # reproduce.  `common/base.nix` does not enable NM; this line only makes the refusal
    # explicit.
    networkmanager.enable = false;
  };

  systemd.network = {
    enable = true;
    # Same reasoning as services2: `network-online.target` here waits on a DHCP lease the
    # router is the only answerer of, and every unit that actually cares already orders
    # against its own dependency.
    wait-online.enable = false;

    links = {
      "10-lan" = {
        matchConfig = {
          # The board's wired I218-V — the same MAC `common/dns-records.nix` reserves
          # 10.3.1.23 for, so the two ends of the hop cannot drift apart.
          MACAddress = "38:2c:4a:72:49:ae";
        };
        linkConfig = {
          Name = "lan";
        };
      };
    };

    networks = {
      "10-lan" = {
        matchConfig.Name = "lan";
        linkConfig.RequiredForOnline = "yes";
        networkConfig = {
          # The address is the router's reservation for the MAC above; this box asks, it
          # does not answer.  IPv6 is RA/SLAAC inside VLAN 225's advertised range
          # (`common/vlans.nix`), which is why `common/dns-records.nix` carries `ipv6 = []`
          # for this box: at arrival it held four global/ULA addresses
          # (`ip -br addr` on 2026-12-03) and none of them were MAC-derived — they are
          # privacy-extension addresses, which rotate — so there is nothing here that could
          # be pinned, and pinning a made-up one is the hang
          # `common/dns-records.nix`'s header is about.
          DHCP = "yes";
          IPv6AcceptRA = true;
        };
      };
    };
  };

  # Guarded rather than assumed: refuse to evaluate a config that also creates a VLAN
  # device on this NIC.  If a future change moves this box onto a trunk port, delete this
  # assertion **with** the `netdevs` block that replaces it, not after — the failure it is
  # preventing (a tagged request into an access port) presents as an unreachable box, which
  # is the least diagnosable thing a network can do to itself.
  assertions = [
    {
      # `?` rather than `lib.hasAttr`: the latter is deprecated in this nixpkgs and
      # throws, which would turn a guard that is supposed to explain a stranding into one
      # that causes an eval failure of its own on every switch of this box.
      assertion = !(config.systemd.network.netdevs ? "11-vlan225");
      message = "services4's port carries VLAN 225 **untagged** (measured 2026-12-03, see this file's header): a vlan225 child here is a box that cannot be reached after the switch that adds it.";
    }
  ];
}
