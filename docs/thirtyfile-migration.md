# ThirtyFile migration

`filestore` now runs ThirtyFile 1.5.3 in a podman container on services1. The image is pinned by digest in `machines/services1/services/filestore.nix`.

The hostnames do not change: `filestore.int.leighhack.org` and `filestore.leighhack.org` still proxy to `127.0.0.1:8096`. The container publishes only on loopback.

The NAS share stays at `/mnt/filestore`. ThirtyFile keeps its database and settings in `/srv/thirtyfile/data` and its own storage in `/srv/thirtyfile/storage`. The existing files stay in the NAS share.

## Current setup

The first start is complete. The site URL is `https://filestore.leighhack.org`.

The folder space is **Hackspace files**, at `/mnt/filestore`. The **Filestore members** group has **Editor** access to it. The `admin` account is its owner.

The group contains the ThirtyFile accounts created for active authentik users with an email address who are direct members of `Members`, `Infra`, `Directors` or `Trusted`. Their ThirtyFile accounts have no password. OIDC uses `link` provisioning and matches their verified email addresses. The folder-space ACL is the access gate after sign-in. ThirtyFile does not use authentik's `groups` claim for this gate.

Native ThirtyFile password sign-in is off. The sign-in lock is off too. With OIDC as the only provider, the sign-in page goes straight to Authentik.

All 40 provisioned accounts have their forced ThirtyFile password-change flag cleared. They sign in only through Authentik and are not asked to choose a ThirtyFile password.

The administrator account for `cjdell` uses `me@chrisdell.info`, has no ThirtyFile password, and is an owner of the folder space. It signs in through Authentik by matching the verified email.

Authentik contains duplicate email addresses. Review them before you open the public name to new users. Review case-only duplicates too, because ThirtyFile matches accounts by email.

## Single sign-on

The existing authentik provider, pk 34, is enabled with its existing client id and secret. The issuer is `https://id.leighhack.org/application/o/filestore/`. Token endpoint authentication is `client_secret_post`. Native password sign-in is set to `nobody`.

The provider's `email` property mapping emits `email_verified` as true when the authentik user has an email address. ThirtyFile requires this claim before it can match an existing account by email. Provider pk 34 is used only by the filestore application.

Both of these strict authorization redirect URIs are registered on the authentik provider:

- `https://filestore.int.leighhack.org/api/auth/sso/oidc/callback`
- `https://filestore.leighhack.org/api/auth/sso/oidc/callback`

The old `/auth/callback` paths belonged to the deleted Rust app. They are not ThirtyFile callbacks.

## Backup

Back up `/srv/thirtyfile/data`, `/srv/thirtyfile/storage` and the NAS `filestore` share. The services1 `/srv` backup covers the first two paths. The NAS share is backed up by the existing NAS and borg arrangement.
