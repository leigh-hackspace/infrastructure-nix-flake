# services4-specific system configuration.
#
# Everything shared with the other machines (timezone, i18n, keyboard, sudo, nix-ld, ssh,
# bootloader, autoRollback, experimental-features, the nixbld invariant) comes from
# `common/base.nix`, imported below — keep this file to what is specific to this box, which
# today is almost nothing, because this box runs no service of its own yet.  Add a
# per-service module here alongside the first real service that needs one, not before (the
# rule `machines/services2/configuration.nix` states, which services3's configuration.nix
# repeats).
{...}: {
  imports = [../../common/base.nix];

  # Not inherited: this is the release the box was actually installed from, read off the
  # live system rather than guessed (`BUILD_ID="26.05.4193.a50de1b7d8a5"`,
  # `CPE_NAME="cpe:/o:nixos:nixos:26.05"`, kernel 6.18.37, `cat /etc/os-release`,
  # 2026-12-03), and it is what the installer's own `system.stateVersion` says.  Unlike
  # services3, whose 24.11 is a receipt from a fleet nobody here watched install, this box
  # has had exactly one system before this flake's and it was 26.05.
  system.stateVersion = "26.05"; # Did you read the comment?
}
