# ThirtyFile migration

`filestore` now runs ThirtyFile 1.5.3 in a podman container on services1. The image is pinned by digest in `machines/services1/services/filestore.nix`.

The hostnames do not change: `filestore.int.leighhack.org` and `filestore.leighhack.org` still proxy to `127.0.0.1:8096`. The container publishes only on loopback.

The NAS share stays at `/mnt/filestore`. ThirtyFile keeps its database and settings in `/srv/thirtyfile/data` and its own storage in `/srv/thirtyfile/storage`. The existing files stay in the NAS share.

## First start

Read the first-start administrator password from the `podman-filestore` journal. Sign in through `filestore.int.leighhack.org` and change it.

Set **Control panel › General › Site URL** to `https://filestore.leighhack.org`.

Under **Control panel › Spaces**, choose **New folder space** and enter `/mnt/filestore`. Add the intended members and roles. This step is required because ThirtyFile does not infer a folder space from the mount alone.

## Single sign-on

Use the existing authentik provider, pk 34, with its existing client id and secret. Enter those values in **Control panel › Single sign-on** without printing them.

Set the issuer to `https://id.leighhack.org/application/o/filestore/` and leave token endpoint authentication at `client_secret_post`.

Register both of these strict authorization redirect URIs on the authentik provider:

- `https://filestore.int.leighhack.org/api/auth/sso/oidc/callback`
- `https://filestore.leighhack.org/api/auth/sso/oidc/callback`

The old `/auth/callback` paths belonged to the deleted Rust app. They are not ThirtyFile callbacks.

Review **allowed email domains**, account provisioning and folder-space membership before opening the public name. ThirtyFile does not enforce authentik's `groups` claim as the old Rust app did. The folder-space ACL is the access gate after sign-in.

## Backup

Back up `/srv/thirtyfile/data`, `/srv/thirtyfile/storage` and the NAS `filestore` share. The services1 `/srv` backup covers the first two paths. The NAS share is backed up by the existing NAS and borg arrangement.
