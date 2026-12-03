# Hardware configuration for services4 — the fourth services box, adopted 2026-12-03.
#
# Derived from the `nixos-generate-config` output the box's own installer left on the disk
# (read off `/etc/nixos/hardware-configuration.nix` over ssh before the first switch, so
# every UUID here is the one the live system is mounted from, not a transcription), with the
# per-machine bits every other services box carries added back: the deliberate
# `mitigations=off` tradeoff (paired with `security.sudo.wheelNeedsPassword = false` in
# `common/base.nix`) and `kvm-intel`, which services1 and services3 also load.
#
# `./README.md` owns the measured hardware behind these lines — the 960 EVO's partition
# table, the I218-V, and the GT218 that is deliberately **not** driven by anything here.
{
  config,
  lib,
  modulesPath,
  ...
}: {
  imports = [
    (modulesPath + "/installer/scan/not-detected.nix")
  ];

  # `nvme` is what the root filesystem is on; the rest is what the installer's own initrd
  # needed to get this far on an X99 board (XHCI-attached USB, and `sd_mod` for the optical
  # bay), kept rather than trimmed because an initrd that cannot see its own keyboard is a
  # console-only recovery.
  boot.initrd.availableKernelModules = [
    "xhci_pci"
    "ehci_pci"
    "nvme"
    "usb_storage"
    "usbhid"
    "sd_mod"
  ];
  boot.initrd.kernelModules = [];
  boot.kernelModules = ["kvm-intel"];
  boot.extraModulePackages = [];

  # Performance tradeoff, decided deliberately, and the same decision every other
  # deployable box in this flake records (services1, services2 and services3 all carry the
  # line, and machines/services2/hardware-configuration.nix has the wording and the pairing
  # with passwordless wheel).  These boxes are single-operator, on a trusted LAN behind
  # authentik/nginx, and the cost is real (Spectre/Meltdown class) and accepted, not
  # overlooked.
  #
  # Unlike services3's, this is **not** a reading of what the box was already running: the
  # installer's command line is `initrd=… init=/nix/store/…-nixos-system-nixos-26.05.4193.…
  # root=fstab loglevel=4 lsm=landlock,yama,bpf` (`cat /proc/cmdline`, 2026-12-03) and says
  # nothing about mitigations, so this line changes the box's posture on purpose, to match
  # the fleet rather than to record it.  Read it back after the first switch.
  boot.kernelParams = [
    "mitigations=off"
  ];

  # The OS, the store and the generations: 456 GiB of a Samsung SSD 960 EVO 500GB, ext4,
  # labelled `root` by the installer.  12 GiB used at adoption, so a nixpkgs bump and a
  # build have somewhere to live (unlike services3, whose README has the disk-pressure
  # arithmetic); `smartctl_exporter` from `common/exporters.nix` is what watches it.
  fileSystems."/" = {
    device = "/dev/disk/by-uuid/81fad36d-ac56-4ef9-9de4-797875e13d9a";
    fsType = "ext4";
  };

  fileSystems."/boot" = {
    device = "/dev/disk/by-uuid/BF5A-EFB3";
    fsType = "vfat";
    options = [
      "fmask=0077"
      "dmask=0077"
    ];
  };

  # The installer's own 8.8 GiB swap partition, kept.  Nothing on this box is
  # RAM-resident the way services2's and services3's engines are, so swap here is headroom
  # for a compile rather than a load-bearing tier — which is also why its size needs no
  # argument: 12 threads of Haswell-E against 24 GiB is a build that can want it.
  swapDevices = [
    {
      device = "/dev/disk/by-uuid/a780ac75-0773-43c6-bfa1-91a84a51c689";
    }
  ];

  nixpkgs.hostPlatform = lib.mkDefault "x86_64-linux";
  hardware.cpu.intel.updateMicrocode = lib.mkDefault config.hardware.enableRedistributableFirmware;
}
