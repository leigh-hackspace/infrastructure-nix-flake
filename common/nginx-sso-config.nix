# HELPER — function of {lib, sopsSecretText, listenAddr} returning nginx-sso's YAML.
#
# The front door's gate, generated where the gate runs. It moved here from
# `machines/services1/lib/nginx-sso-config.nix` with the duty rather than being copied, so
# there is one cookie key, one OIDC client and one ACL for the network's logins.
#
# `listenAddr` is the argument that is the whole point of the move. It was `0.0.0.0`, and
# services1's `ss -lntp` read `*:8082`: the auth endpoint the whole network's
# authentication depends on answered any LAN client, while the ACL below decides "is this
# caller LAN or tailnet" from an `x-real-ip` **field** that only our nginx sets honestly and
# any other caller can put anything in. Co-locating the gate with the nginx that calls it is
# what lets the caller be this box alone, so `machines/gw/http.nix` passes `127.0.0.1`.
#
# services1 has no gate any more; the migration is deployed
# (`docs/router-front-door-migration.md`).
#
# Both secrets go in through `sopsSecretText`, which puts them in a world-readable store
# path; `common/sops.nix`'s `infra.buildTimeSecrets` carries the sentence justifying each
# one, and re-justifies it per box rather than inheriting it.
{
  lib,
  sopsSecretText,
  listenAddr,
}: let
  CONFIG = import ./config.nix;

  readSecret = name: lib.strings.trim (builtins.readFile (sopsSecretText name));

  # The `*.int` names that must see a real `X-WEBAUTH-User`, not the door's LAN/tailnet/home
  # anonymous pass. `night-warden` records *who* ran an action, so an empty username would be a
  # finding rather than an identity; `night-audit` is here for a second reason, and it is the
  # reason this stopped being one string: its own server answers 401 with a body when it gets
  # neither `X-WEBAUTH-User` nor `X-Audit-Token`, and **`proxy_intercept_errors` is not set
  # anywhere in `common/nginx/int-vhost.nix`, so nginx forwards an *upstream* 401 verbatim** —
  # `grep -c proxy_intercept_errors /etc/nginx/nginx.conf` on `gw` is `0`. So an `sso` row's
  # `error_page 401 = @error401` only catches the 401 that `auth_request` itself raises, and a
  # source the gate passes anonymously (a LAN `^10.3.`, a tailnet `^100.64.`/`^fd7a:`, or the
  # home-side `^2a02:801[01]:` rows) reaches the app and is served the origin's 401 page instead
  # of the login redirect. Excluding the host from every `@_anonymous` rule_set makes the *gate*
  # raise the 401, which is the 401 `@error401` intercepts, so every network gets the same 302 to
  # `login.leighhack.org`. Every other name keeps its existing LAN/tailnet-anonymous behaviour
  # byte-for-byte, because for any host not named here the inverted `x-host` rule matches, so each
  # rule_set still matches.
  #
  # A list, not one string, and one `x-host` rule with an anchored alternation: Go's RE2 has no
  # negative lookahead, so `^(a|b)$` + `invert = true` is the only way to say "not any of these".
  # `escapeRegex` each label because the dot in `night-audit.int` would otherwise be any
  # character, and `^`/`$` keep `night-auditXint` from matching.
  gateHosts = [
    "night-warden.int.${CONFIG.PUBLIC_DOMAIN}"
    "night-audit.int.${CONFIG.PUBLIC_DOMAIN}"
  ];
  gateHostRules = [
    {
      field = "x-host";
      regexp = "^(${lib.concatStringsSep "|" (map lib.strings.escapeRegex gateHosts)})$";
      invert = true;
    }
  ];
in
  lib.generators.toYAML {} {
    login = {
      title = "Leigh Hackspace - Login";
      default_method = "oidc";
      hide_mfa_field = true;
      names.oidc = "Leigh Hackspace Account";
    };

    # The cookie domain is the registered domain, so one login serves every name the door
    # answers — and renaming the login host would invalidate every session at once.
    cookie = {
      domain = ".${CONFIG.PUBLIC_DOMAIN}";
      authentication_key = readSecret "nginx_sso_auth";
      expire = 86400;
    };

    listen = {
      addr = listenAddr;
      port = 8082;
    };

    audit_log = {
      targets = [
        "fd://stdout"
        "file:///var/log/nginx-sso/audit.jsonl"
      ];
      events = [
        "access_denied"
        "login_success"
        "login_failure"
        "logout"
        "validate"
      ];
      headers = ["x-origin-uri"];
      trusted_ip_headers = [
        "X-Forwarded-For"
        "RemoteAddr"
        "X-Real-IP"
      ];
    };

    acl.rule_sets = [
      # Grant Authenticated Access
      {
        rules = [
          {
            field = "x-host";
            regexp = ".*";
          }
        ];
        allow = ["@_authenticated"];
      }
      # Grant Tailscale (IPv4)
      {
        rules =
          [
            {
              field = "x-real-ip";
              regexp = "^100.64.";
            }
          ]
          ++ gateHostRules;
        allow = ["@_anonymous"];
      }
      # Grant Tailscale (IPv6)
      {
        rules =
          [
            {
              field = "x-real-ip";
              regexp = "^fd7a:115c:a1e0";
            }
          ]
          ++ gateHostRules;
        allow = ["@_anonymous"];
      }
      # Grant Hackspace LAN (IPv4)
      {
        rules =
          [
            {
              field = "x-real-ip";
              regexp = "^10.3.";
            }
          ]
          ++ gateHostRules;
        allow = ["@_anonymous"];
      }
      # Grant Hackspace LAN (IPv6)
      {
        rules =
          [
            {
              field = "x-real-ip";
              regexp = "^2001:8b0:1d14";
            }
          ]
          ++ gateHostRules;
        allow = ["@_anonymous"];
      }
      # Grant Chris (IPv6) — **the same stopgap as the two `Chris Zen (IPv6)` rows in
      # `common/config.nix`'s `LOCAL_NETWORK`, and the third hand-written copy of those
      # prefixes** (the other is the `2a02:8010:6680::/48` row in that file's `PG_AUTH`,
      # which tracked the table only by habit and did not follow it on 2026-11-19).
      # Both /48s are here because the house is seen from both: grafton-router cannot ask
      # Zen for a different prefix delegation, so `2a02:8010:6680::/48` is permanent on
      # their side, and `2a02:8011:d000::/48` is where their traffic was measured arriving
      # from on 2026-11-19. `docs/home-side-hackspace-v6-2026-11-19.md` is the home-side
      # change after which every one of these rows gets deleted rather than kept in step.
      # A gate whose network rules are typed twice is rule 31's shape seen from the other
      # end: the copies can only disagree.
      {
        rules =
          [
            {
              field = "x-real-ip";
              regexp = "^2a02:801[01]:";
            }
          ]
          ++ gateHostRules;
        allow = ["@_anonymous"];
      }
    ];

    providers.oidc = {
      client_id = "pyBuPjaPD7xaiy8hAQpy4W02A3G0aIKyUakPtSaD";
      client_secret = readSecret "nginx_sso_client_secret";
      redirect_url = "https://login.${CONFIG.PUBLIC_DOMAIN}/login";
      issuer_name = "Leigh Hackspace";
      issuer_url = "https://${CONFIG.AUTHENTIK_DOMAIN}/application/o/nginx-login/";
    };
  }
