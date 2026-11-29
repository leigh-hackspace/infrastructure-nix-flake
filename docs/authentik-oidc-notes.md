# Authentik — OIDC provider notes (moved out of AGENTS.md 2026-10-08)

The rules an agent needs day to day are in `AGENTS.md` (the Authentik section: admin access, the PKCE contract, "read this **before** minting a new OIDC app"). This file holds the detail that only matters when creating or debugging a provider, and the deployed-integrations table (provider pks, client ids, where each secret lives) — read it **before** minting a new OIDC app, every part of it has bitten once.

## Minting an admin API token

The default `akadmin` user is disabled; real admins are in the superuser groups `Infra` (or `pgina`), e.g. `cjdell`.

```bash
# Since the 2026-10-28 migration the IdP is the **podman** stack on services1 and the
# container is `authentik-server` (no `-1`: that suffix was the docker-compose appliance's
# naming, and it is what the snippets here used to say). Measured again 2026-11-28:
# `sudo podman ps` answers authentik-server / authentik-postgres / authentik-redis, and
# `ak shell` inside it prints `authentik shell (2026.8.1)`.
sudo podman exec -i authentik-server ak shell <<'PY'
from authentik.core.models import Token, User
t = Token(identifier="setup", user=User.objects.get(username="cjdell"),
          intent="api", expiring=False)
t.save(); print(t.key)   # shown once — delete the token when done
PY
```

The admin REST API is **not** usable from the box (the box's nginx proxies `/api/v3/...` collection endpoints to the UI SPA — they 404 with HTML), so manage everything through the ORM shell above. `ak shell` prints a banner and swallows tracebacks unless you keep stderr and filter the log noise:

```bash
sudo podman exec -i authentik-server ak shell 2>&1 <<'PY' | grep -viE "imported related module" | grep -vE '"level": "(debug|info)"'
```

## Creating an OIDC provider that actually works

All three of these bites are invisible until login is tried.

1. Copy `authentication_flow` / `authorization_flow` / `invalidation_flow` / `signing_key` from a known-good provider (Grafana, pk 3). Redirect URIs match **strictly**.
2. Duration fields (`access_code_validity`, `access_token_validity`, `refresh_token_validity`) must be the `key=value` format, e.g. `"minutes=5"` (what `authentik.lib.utils.time.timedelta_from_string` parses). ISO-8601 values like `"5m"` save fine but crash `/application/o/authorize/` with a 500 (`ValueError` in `timedelta_from_string`).
3. Custom scopes need a **ScopeMapping child row** (multi-table inheritance). A plain `PropertyMapping` attached to the provider silently does not advertise its scope — the token is issued without it (log line: "Application requested scopes not configured, setting to overlap"). Create it with:

   ```python
   from authentik.core.models import PropertyMapping
   from authentik.providers.oauth2.models import ScopeMapping
   pm = PropertyMapping.objects.create(name="... groups scope",
                                       expression='''return {
       "groups": [g.name for g in request.user.ak_groups.all()],
   }''')
   sm = ScopeMapping(pk=pm.pk, scope_name="groups")  # child reuses parent pk!
   sm.save()
   # then include pm in provider.property_mappings.set([...])
   ```

   `get_or_create(propertymapping_ptr=...)` does NOT work (it tries to insert a second parent row → IntegrityError). The stock OpenID mappings (openid/email/profile) are regular scope mappings already present.

There is no `code_challenge_methods` field on this version's `OAuth2Provider` (AttributeError) — S256 PKCE is just available.

## Client-side OIDC contract

What `gocardless-dashboard` (and `filestore`) implement; keep new clients consistent: authorization-code flow with **S256 PKCE**, where the challenge must be **unpadded** base64url — authentik recomputes `urlsafe_b64encode(sha256(verifier)).replace("=","")` and compares equality, so a padded challenge fails at token time with `invalid_grant` ("Code challenge not matching"). Scopes `openid profile email groups`; the group claim is read from the token's `groups` list, whatever mapping produced it — see the next section, because the mapping you think is issuing it may not be.

## What the `groups` claim actually contains (measured 2026-11-29)

Two things about it are load-bearing for any app that gates on a group, and neither is visible from the app.

**The claim is direct membership only — nesting buys nothing.** The stock `authentik default OAuth Mapping: OpenID 'profile'` PropertyMapping contains `"groups": [group.name for group in request.user.groups.all()]`, and `user.groups` is the plain M2M: it does not walk `parents`, and `user.ak_groups` (which the expression in "Creating an OIDC provider" above uses) is only a **deprecated alias of it** — authentik logs `User.ak_groups is deprecated … use User.groups instead` and returns `self.groups`. Measured: `hack_admin` is in `Infra`, `Infra`'s parent is `Members`, and both accessors answer `['Infra']` — no `Members`, no `Public`. So this is the same trap the LDAP half of the fleet has (`common/auth-posix.nix` header: `Members ⊂ Public` delivers `Public` to nobody who is not a direct member), arriving by a different route. **A gate naming one group admits only that group's direct members**, and the day it names `Members` it names a group that the staff accounts sitting below it in the tree do not have — so those apps list every ring they mean (`crates/common-rs/oidc`'s `required_groups`, `crates/filestore/src/main.rs`'s `DEFAULT_REQUIRED_GROUPS`).

**On the filestore provider, the `groups` ScopeMapping is a no-op.** Provider pk 34's mapping list is the three stock OpenID mappings plus a child ScopeMapping with `scope_name = "groups"` whose `name` and `expression` are both **empty** (pk `5a3b3f14-a19a-46dc-8b14-61a3629f72af`, used by no other provider), so it contributes nothing and the claim arrives from `profile`. That is why login works while the scope mapping looks broken, and why "add a groups scope" is not the fix for a group gate that will not pass: print the expressions, do not trust the scope list.

```python
from authentik.core.models import PropertyMapping, User
from authentik.providers.oauth2.models import OAuth2Provider, ScopeMapping
p = OAuth2Provider.objects.get(pk=34)
for pm in p.property_mappings.all():
    print(pm.pk, repr(pm.name), pm.expression.strip()[:60])
try:
    sm = ScopeMapping.objects.get(pk="5a3b3f14-a19a-46dc-8b14-61a3629f72af")
    print("scope:", sm.scope_name, "| expr:", repr(sm.expression))
except ScopeMapping.DoesNotExist:
    print("no such ScopeMapping")
print(sorted(g.name for g in User.objects.get(username="hack_admin").groups.all()))
```

The group table as measured the same day, direct counts only: `Members` 49, `Infra` 11 (10 of them also directly in `Members`; `hack_admin` is not), `Directors` 2 (both also in `Members`), `Trusted` 4 (`Johnze` is not in `Members`), `Public` 14 (6 not in `Members`). `Public ⊃ Members ⊃ {Infra, Directors, Trusted}` in the tree, and none of that reaches a token. Note also that 47 of 109 users are in **no group at all** — accounts the GoCardless sync has made and then not kept, or never placed — so "everyone in authentik" and "every member" are not the same set, and `just`-level counts of `Members` are the only honest way to size a gate.

## Debugging

`sudo podman logs authentik-server` is JSON; `system_exception` events carry full tracebacks, `authentik.asgi` lines carry request + status. OIDC endpoints: `/application/o/authorize/` (browser GET), `/application/o/token/` (client POST). A POST to `/application/o/authorize/` with an API token 403s on CSRF — expected, not a bug.

## Database

`docker exec authentik-postgresql-1 psql -U authentik -d authentik`

## ORM names on 2026.8.1 (several things renamed since the snippets above)

`ak shell` on 2026.8.1 differs from the older snippets in this file. Hit while creating the `switch-gui` provider (pk 35) on 2026-10-12:

- `OAuthProvider` → **`OAuth2Provider`** (still in `authentik.providers.oauth2.models`; `Provider.__subclasses__()` is the quick way to find a renamed model).
- `redirect_urls` → **`redirect_uris`**, and it is a list of `RedirectURI` dataclasses, not strings: `RedirectURI(url=…, matching_mode=RedirectURIMatchingMode.STRICT, redirect_uri_type=RedirectURIType.AUTHORIZATION)`.
- `Event.type` → **`Event.action`** (filter with `action__in=["login", "login_failed"]`; `type` raises `FieldError` listing the real fields).
- `Flow.binding_set` → **`Flow.bindings`**.
- `Application` has **no `launch_url`** — it is `meta_launch_url` (plus `meta_description`, `meta_icon`, …).
- `User.active` → `User.is_active`; `RadiusProvider` has no `slug`.
- Duration fields still must be `key=value` (`minutes=5`), and copying them from a working provider is the safe move.

**`client_secret` is readable through the ORM** even though the UI treats it as write-only. So never dump a whole provider (`values()` / `print(obj)`) into a terminal or a log you will keep — read the specific fields you need. A provider dump is a secret leak; rotate anything you have exposed.

**A fresh `groups` ScopeMapping cannot be made the way this file used to say.** `PropertyMapping.objects.create(name=…)` followed by `ScopeMapping(pk=pm.pk, scope_name="groups").save()` dies on `duplicate key value violates unique constraint "authentik_core_propertymapping_name_…_uniq"` with `Key (name)=() already exists` — the child write lands an empty name, and empty-named rows already exist. Reusing an existing `groups` ScopeMapping row is fine (providers already share the OpenID default mappings), so that is what `switch-gui` does. Creating one properly means the web UI or the real API.

## An app served under two names: the redirect URI is per-name

`filestore` is the one client app here with two names — `filestore.int.leighhack.org` (LAN) and `filestore.leighhack.org` (public, added 2026-11-28). The provider has one client id/secret pair for both, but **one redirect URI is not enough**: the browser has to come back to the name it left from, and a public client sent to `filestore.int…` is sent to a private address (the LAN's resolver answers it that way, and the tailnet's split DNS does too). So the app presents the URI belonging to the request's `Host` (`redirect_uri_for` in `crates/common-rs/oidc`, chosen at `/authorize/` time and replayed at the token exchange, where a mismatch is an `invalid_grant`), and the provider must list **both**.

Two things make that safe rather than a host-header trap: only a URI in the app's configured set can ever be presented — a spoofed `Host` selects the default, which is registered — and authentik's `STRICT` matching is the second gate, so the worst case is a failed login, never a bypass.

`redirect_uris` is an **embedded list on the provider row**, not a relation: there is no `RedirectURI` table to `create()` into and no `.all()` on the attribute (a list, so `p.redirect_uris.all()` raises `AttributeError`). Read it:

```python
from authentik.providers.oauth2.models import (
    OAuth2Provider, RedirectURI, RedirectURIMatchingMode, RedirectURIType)
p = OAuth2Provider.objects.get(pk=34)
print([(r.url, str(r.matching_mode), str(r.redirect_uri_type)) for r in p.redirect_uris])
```

(measured 2026-11-28: `[('https://filestore.int.leighhack.org/auth/callback', 'strict', 'authorization')]` — and **both names are registered now**, after the public name was landed the same day: the list is now the `.int` callback plus `https://filestore.leighhack.org/auth/callback`, both `strict`/`authorization`. The proof that distinguishes "registered" from "the provider happens to be lenient" is the pair of requests against `/application/o/authorize/`: a registered callback 302s into `default-authentication-flow` carrying that exact `redirect_uri`, and a callback the provider does not know is a **400 with an error** — so run the unregistered one as the control, or the 302 proves nothing. `Application.objects.get(slug="filestore").provider` is **not** the way in: `.provider` is the base `Provider` row and has no `redirect_uris` — go through `OAuth2Provider` by pk.

Append by rebuilding the list and saving the provider; mutating the list in place saves nothing:

```python
p.redirect_uris = list(p.redirect_uris) + [RedirectURI(
    url="https://filestore.leighhack.org/auth/callback",
    matching_mode=RedirectURIMatchingMode.STRICT,
    redirect_uri_type=RedirectURIType.AUTHORIZATION,
)]
p.save()
```

The same list is in the app (`FILESTORE_REDIRECT_URIS`, whose default carries both names — `crates/filestore/src/main.rs`) and both names are rows in `common/front-door.nix`. Three places, no guard: `just check` can see the rows and the app's default, cannot see the provider, and a name missing from the provider fails *at login*, far from any of them. When a name is added or removed, all three move together, and `journalctl -u filestore -b | head` prints what the running binary knows.

## Debugging RADIUS (the switch/AP logins, not the web UI)

The outpost is its own container: `docker logs ak-outpost-radius-outpost`. It logs every packet at **info**, which is the fastest way to tell "the NAS/switch never reached us" from "we refused it":

```
{"code":"Access-Request","event":"Radius Request","ip":"10.3.1.2", …}
```

The outcome is not in that line — look for the matching `login_failed` event (`Event.objects.filter(action="login_failed", client_ip="10.3.1.2")`); its `context` names the stage that rejected, and `model_name: "identificationstage"` means plain bad credentials. Note that a RADIUS login never produces the interactive flow's `rad_*` context keys, so grepping events for `rad` finds nothing.

`RadiusProvider` (pk 7, application `Switches`) has `authentication_flow = None` yet the flow used is `radius-authentication-flow` — resolved from the outpost, not the provider, so do not read that `None` as "no flow is running".

## Deployed integrations

Provider pks, where each secret lives, and what it gates.  Client ids are identifiers, not secrets; the secrets themselves are never in this repo — the sops key names are.

| App | Provider pk | Client id | Secret location | Gate |
| --- | --- | --- | --- | --- |
| Grafana (services1) | 3 | `8TMM2mYHBV2YQCovNbgGKbuEp0LJcxo2TjpqNN9s` | sops: `grafana_oidc_client_secret` (runtime secret on services1) | role mapping: `Infra` → GrafanaAdmin, else Viewer |
| gocardless-dashboard | 33 (name "gocardless-dashboard", slug `gocardless-dashboard`) | `UonE3N21HsJH5ia12zxUSqo8wzoG19Hk6LQbOfBw` | shared env-file secret: `GOCARDLESS_DASHBOARD_OIDC_CLIENT_SECRET` | `Infra` group, from the `groups` scope claim |
| filestore | 34 (slug `filestore`) | in the shared env-file secret as `FILESTORE_OIDC_CLIENT_ID` | shared env-file secret: `FILESTORE_OIDC_CLIENT_SECRET` | `Members`, `Infra`, `Directors`, `Trusted` — any one admits (opened to members 2026-11-29; the list, not one group, because of the direct-membership claim above). **two names, two strict redirect URIs: see "An app served under two names" above** |
| switch-gui | 35 | in `switch_gui_env_file` as `SWITCH_GUI_OIDC_CLIENT_ID` | `switch_gui_env_file`: `SWITCH_GUI_OIDC_CLIENT_SECRET` | `Infra` |
| Switches (RADIUS) | `RadiusProvider` pk 7 | — | — | see "Debugging RADIUS" above |

The three client-side apps all implement the same contract (above) through `crates/common-rs/oidc`, so a bug in one is a bug in three — and a new one should reuse that crate rather than re-implementing the flow.

`switch-gui` (pk 35) was copied from gocardless-dashboard's provider on 2026-10-12: strict redirect `https://switch.int.leighhack.org/auth/callback`, the three OpenID mappings plus a `groups` scope, and the same flows and `signing_key`.  Its `groups` scope **reuses gocardless-dashboard's ScopeMapping row** rather than owning one — creating a fresh child row through the ORM trips the unique-violation described above.
