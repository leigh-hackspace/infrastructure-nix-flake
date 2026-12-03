{
  config,
  lib,
  pkgs,
  modulesPath,
  INFRA,
  ...
}: let
  CONFIG = import ../../../common/config.nix;
  slackWebhookUrl = lib.strings.trim (builtins.readFile (config.sopsSecretText "slack_url"));
  pgPass = lib.strings.trim (builtins.readFile (config.sopsSecretText "pg_pass"));
  # Define a single data structure for DB names and passwords.
  #
  # `switch_gui`'s password is set like everyone else's and used by nobody: that
  # service connects over the unix socket, which `CONFIG.PG_AUTH` trusts for local
  # connections (`local all all trust`), so it needs no credential — which is why
  # its unit can stay a DynamicUser with no secret of its own for the database.
  dbs = {
    door_system = pgPass;
    door_system_dev = pgPass;
    outline = pgPass;
    gocardless_dashboard = pgPass;
    switch_gui = pgPass;
  };
in {
  services.postgresql = {
    enable = true;
    package = pkgs.postgresql_17;
    enableTCPIP = true;

    # Define a single data structure for DB names and passwords.
    ensureDatabases = lib.attrNames dbs;
    ensureUsers =
      lib.mapAttrsToList (db: _: {
        name = db;
        ensureDBOwnership = true;
      })
      dbs;

    settings = {
      ssl = true;
    };

    authentication = pkgs.lib.mkOverride 10 CONFIG.PG_AUTH;
  };

  # **Never give up, on this unit especially.** `switch-gui`, `gocardless-dashboard`
  # and the door-entry backend all name `postgresql.service` in `requires`, and a
  # dependency whose start *failed* does not make them wait — it fails their job with
  # `result 'dependency'`, which is not a start failure, so their own
  # `Restart=always` never fires and nothing retries them until a human does.
  #
  # Measured 2026-12-03, when services1's root filesystem filled in under an hour:
  # postgres's `ExecStartPre` could not create `/var/lib/postgresql/17/postgresql.conf`,
  # systemd's default start rate limit put the unit in `start-limit-hit` at 17:06:36
  # and it never attempted a start again, and the three dependents died with
  # `Dependency failed` in the same second — so `switch-gui` was still down at 22:30,
  # five and a half hours after the disk had been cleared and with nothing in its own
  # log after `Stopped`.  `mkNeverGiveUpOverride` is the fix in the only place it can
  # live: `startLimitIntervalSec=0` plus `Restart=always` means a failed pre-start is
  # a retry every 5 s forever, so a dependent's `requires` has something to wait for
  # once the reason for the failure is gone (common/systemd.nix).
  systemd.services.postgresql = INFRA.mkNeverGiveUpOverride;

  # journalctl -u postgres-set-password
  systemd.services.postgres-set-password = let
    generateSql = db: password: ''
      DO
      $do$
      BEGIN
        IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = '${db}') THEN
          ALTER USER "${db}" WITH PASSWORD '${password}';
          RAISE NOTICE 'Set password for user "${db}".';
        END IF;
      END
      $do$;
    '';
    fullSql = builtins.concatStringsSep "\n" (lib.mapAttrsToList generateSql dbs);
  in {
    script = ''
      ${pkgs.postgresql_17}/bin/psql -U postgres <<'EOF'
        ${fullSql}
      EOF
    '';
    after = ["postgresql.service"];
    wantedBy = ["multi-user.target"];
    serviceConfig = {
      Type = "oneshot";
    };
  };

  users.groups.backups.members = ["postgres"];

  services.postgresqlBackup = {
    enable = true;
    startAt = "*-*-* 01:30:00";
    pgdumpOptions = "--no-owner";
    location = "/mnt/backups/services1.int.leighhack.org/postgres";
    databases = [
      "door_system"
      "outline"
    ];
  };

  # Wait for the mount to become available
  systemd.services.postgresqlBackup-door_system = {
    after = ["mnt-backups.mount"];
    requires = ["mnt-backups.mount"];
    serviceConfig = {
      ExecStartPost = "${pkgs.curl}/bin/curl -X POST -H 'Content-type: application/json' --data $data '{\"text\":\"Postgres door_system backup complete\"}' ${slackWebhookUrl}";
    };
  };

  # Wait for the mount to become available
  systemd.services.postgresqlBackup-outline = {
    after = ["mnt-backups.mount"];
    requires = ["mnt-backups.mount"];
    serviceConfig = {
      ExecStartPost = "${pkgs.curl}/bin/curl -X POST -H 'Content-type: application/json' --data $data '{\"text\":\"Postgres outline backup complete\"}' ${slackWebhookUrl}";
    };
  };

  system.activationScripts.postgresqlBackup = ''
    # Only set up the backup dir when the NAS share is actually mounted.  When
    # the NAS is still booting (e.g. after a power cut) this must not fail the
    # activation, and must not create a shadowing local directory either.
    # (findmnt reports "autofs" while the automount point is idle.)
    if [ "$(findmnt -n -o FSTYPE /mnt/backups 2>/dev/null)" != "autofs" ] \
       && [ -n "$(findmnt -n -o FSTYPE /mnt/backups 2>/dev/null)" ]; then
      mkdir -p /mnt/backups/services1.int.leighhack.org/postgres
      chown -R backups:backups /mnt/backups/services1.int.leighhack.org
      chmod -R u+rwX,g+rwX,o-rwx /mnt/backups/services1.int.leighhack.org
    fi
  '';
}
## Open a PSQL shell to the database
# sudo -u postgres psql door_system
## Dump schema for the "user" table
# sudo -u postgres pg_dump -st user door_system
## First time setup of PostgreSQL certificate
# cd ~postgres
# sudo -u postgres openssl req -new -x509 -days 3650 -nodes -text -out server.crt -keyout server.key -subj "/CN=services1.int.leighhack.org"
# chmod og-rwx server.key
# systemctl restart postgresql
# journalctl -u postgresql.service

