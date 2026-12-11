# DATA — plain attrset read by `import`; not a module, defines no options.
# Every name the **front door** (`gw`) answers, and what it does with it.
#
# This is the front door's half of `docs/router-front-door-migration.md`: the router
# terminates TLS, holds the certificate, runs the `nginx-sso` gate and `anubis`, decides
# which network may have which name, and routes by SNI. What it does **not** do is know
# anything about the apps. So a row says exactly two things — *where this name goes* and
# *what the door requires before it goes there* — and every fact about the application
# behind an origin stays on the box that runs it.
#
# ## The two kinds of row, and why both exist
#
#   * `upstream = "origin"` — the name is served by **that box's origin nginx**
#     (`common/nginx/origin-vhost.nix`), which keeps its `proxy_pass`, its extra locations,
#     its `.well-known` rewrites and its static roots, and holds no certificate, no gate
#     and no network ACL. Used for the apps whose web config is app-shaped rather than
#     one-line-shaped: `matrix` (three locations plus the client-discovery well-knowns),
#     `element` (a built SPA served from a store path), `ha` (an auth endpoint with an
#     injected `sub_filter` redirect), `ai` (per-location routing with a file root),
#     `mattermost`, `outline`, `doors`. Moving those here would mean transcribing each
#     app's nginx into a row — one more place two boxes can disagree about an app, which
#     is the bug this migration exists to remove.
#   * `upstream = "http://10.3.1.32:4200"` — the door proxies **directly** to the box that
#     runs the app. This is every name whose upstream is not the origin box, and it is a
#     row precisely because it *is* one line: an address, and the client-facing limits the
#     door has to apply because it is the box holding the client's connection.
#
#   * `upstream = "local"` — served by this box itself, with no upstream at all: the
#     `bar` canary page, and `login` (the gate, which is `127.0.0.1:8082` *here*).
#
# ## What the door owns, and why each field is here and not on the origin
#
# `bodySize`, `timeouts`, `proxyBuffering`, `websockets` are **client-facing limits**: a
# 2 GiB upload is refused by whichever box applies the limit first, and a WebSocket
# upgrade is lost by whichever box forgets `Connection: upgrade`. That box is the door, so
# the door has them. Several are also on the origin (the same value, applied again on the
# internal hop); that duplication is deliberate and cheap, and the alternative — an origin
# silently capping a limit it no longer owns — is the drift this file is meant to end.
#
# `acl` is the network half of "who may have this name", and it is a **vhost** decision,
# not the router's nftables decision: `"lan"` is `CONFIG.LOCAL_NETWORK`, `"router"` is
# reachable from the front door alone, `"none"` is the public internet. The last place
# `$remote_addr` still names the client is this box, which is why the ACL is *here*.
#
# `sso` and `anubis` are the two gates the network has one of each. Both talk to a
# loopback listener on this box, which is the security fix hidden inside the move: the
# gate's auth endpoint answers `*:8082` on services1 today and decides LAN-or-tailnet from
# an `X-Real-IP` field only our nginx sets honestly (finding 4 of the migration doc).
#
# Fields (all optional except `upstream`, unless the row serves a `page`):
#   upstream   "origin" | a proxy_pass URL (address, never a name — see below)
#   acl        "lan" (default for *.int) | "none" (default for public) | "router"
#   sso        front with the nginx-sso auth_request + the 401→login redirect
#   anubis     proxy through the anubis instance on this box, whose TARGET becomes this
#              row's `upstream` — which is why the row names the app and not the socket
#   websockets proxyWebsockets
#   bodySize   client_max_body_size ("2048M")
#   timeouts   proxy_{connect,send,read}_timeout + send_timeout ("3600s")
#   proxyBuffering        proxy_buffering on/off
#   proxyHeaderBuffers    bigger proxy_buffer_size for upstreams with fat headers
#   serverAliases  other names this one row answers (one server block, one ACL — the public
#                  door names are aliases of their `*.int` twins and inherit that row's acl)
#   lanToken   inject the status-dashboard LAN token (dashboard names only)
#   strataBearer   inject the Strata engine key, overwriting the client's Authorization
#   llmApiKeyGate  refuse a request whose own `Authorization` is not the engine key — the
#                  one field that makes an open row in front of the inference router safe
#   llmApiKeyOpen  paths a `llmApiKeyGate` row lets through unkeyed (`"/"`, `/state`) — the
#                  page, not the API. Refused below on a row that is not gated, on an entry
#                  that is not an absolute path, and on any entry naming an engine path.
#   page       a page this box serves itself ("bar")
#   note       why the row is shaped like this, when it is not obvious
#
# **Every upstream is an address, never a name.** dnsmasq runs on this box: an nginx that
# resolves its own upstreams at startup is asking the service it is starting to start
# itself, and a front door that waits on its own DNS is a boot-order loop with no timeout.
# Read the addresses from `common/hosts.nix` rather than typing them.
{hosts}: let
  # filestore's upload cap, mirrored from machines/services1/services/filestore.nix's
  # `maxUploadBytes` (2 GiB). It has to be here because the door refuses the body first:
  # a 900 MiB upload that only the origin knew about would die at nginx's 1 MiB default.
  filestoreBodySize = "2048M";

  # The paths the inference router answers *in the OpenAI dialect* — the ones behind
  # `llmApiKeyGate` on `llm.leighhack.org`, because each is a GPU cycle or a card switch
  # and the hub injects the engine key on the way out (`docs/llm-hub.md` §4). The list is
  # `crates/llm-hub/src/main.rs`'s route table; a prefix test rather than an enumeration
  # so `/v1/embeddings` added tomorrow is inside it before anyone writes the check.
  isEnginePath = path:
    builtins.match "(/v1|/models|/props)(/.*)?" path != null;

  # `llmApiKeyOpen` checked where the table is read, not where it is rendered: the
  # renderer is `machines/gw/http.nix`, which only an eval of `gw` reaches, and
  # `just check-eval` — the router's own gate — evaluates no machine. Every consumer of
  # this file (`common/nginx/front-door.nix`, `common/check-llm-hub-endpoints.nix`,
  # `common/check-llm-plans.nix`, `machines/gw/int-dns.nix`) imports it, so a refusal
  # here is a guard that runs in every place the table is read (`docs/llm-hub.md` §5's
  # three-entry-point rule, in the other direction).
  #
  # Three refusals, all of the one danger the field creates — an unkeyed hole in a gated
  # row: an exception on a row that has no gate is a field that means nothing; an entry
  # that is not absolute cannot be rendered as the exact-match `location = /path` the
  # renderer builds (a bare `models` is not a path); and an engine path here would open
  # the paid surface this row exists to close, one edit away from a free path to every
  # card on the network.
  checkRow = name: row:
    if row ? llmApiKeyOpen && !(row.llmApiKeyGate or false)
    then
      throw ''
        common/front-door.nix: ${name} sets llmApiKeyOpen without llmApiKeyGate. The
        exception list is an exception *to the gate*; on an ungated row it says nothing,
        and the next reader would trust a field that does nothing.''
    else if builtins.any (p: builtins.substring 0 1 p != "/") (row.llmApiKeyOpen or [])
    then
      throw ''
        common/front-door.nix: ${name} has a non-absolute entry in llmApiKeyOpen. The
        renderer turns an entry into the exact-match `location = /path`, so a bare
        `models` is not a path and the refusal belongs here rather than in a generated
        config that answers nothing.''
    else if builtins.any isEnginePath (row.llmApiKeyOpen or [])
    then
      throw ''
        common/front-door.nix: ${name} names an engine path in llmApiKeyOpen. The gate
        exists because the inference router holds no LLM credential and injects the
        engine key downstream, so /v1..., /models... and /props are a GPU cycle or a card
        switch on the public name; open the page (/ and /state) instead.''
    else row;

  # Every row, checked, and checked *now*: `mapAttrs` is lazy, so `checkRow`'s `throw` on
  # a row nothing reads would sit there unevaluated — `common/check-llm-hub-endpoints.nix`
  # reads the four `*.int` names the hub dials, never `llm.leighhack.org`, and a first
  # mutation test of this guard printed `ok` for exactly that reason. A guard that has not
  # run is not a guard (`docs/nix-dev-workflow.md`), so the `filter` below is the forcing:
  # testing one predicate per row evaluates every `checkRow` thunk, and evaluating that
  # thunk *is* the check. `builtins.length` alone would force only the list's spine.
  checkNames = names: let
    checked = builtins.mapAttrs checkRow names;
    forced = builtins.length (
      builtins.filter (row: row ? llmApiKeyOpen) (builtins.attrValues checked)
    );
  in
    builtins.seq forced checked;
in {
  # The origin box. One address, read once, so `upstream = "origin"` cannot mean two
  # things on two boxes.
  originHost = hosts.services1;

  # The cert this door terminates with, and the SAN set it has to carry. Deliberately
  # **not** the union of what services1's cert happened to include: `*.ai.int` cannot even
  # be resolved (this box is authoritative for `int.leighhack.org` and no two-label name is
  # in `common/int-dns.nix`) and `*.test` is served by nothing, and every extra SAN is
  # another `_acme-challenge` TXT to win at every renewal for 60 days.
  #
  # Three apex+wildcard pairs, therefore three TXT names, and each pair is **one** TXT
  # shared by two domains — the race in the migration doc's findings. `dnsResolver` names
  # the resolvers; `--dns.propagation.wait` is what stops us losing the race.
  #
  # **No `int.leighhack.org`, and that is not an oversight**: the first deploy listed it and
  # Let's Encrypt refused the order —
  #
  #   400 :: urn:ietf:params:acme:error:malformed :: Error creating new order :: Domain name
  #   "int.leighhack.org" is redundant with a wildcard domain in the same request.
  #
  # `*.leighhack.org` matches every single-label name under the zone, so the apex one level
  # down is *redundant* to the CA rather than belt-and-braces. Services1's cert looks like it
  # does the same thing and does not: `leighhack.org` is not matched by `*.leighhack.org` (a
  # wildcard never matches the label it sits under), so that pair is legal. Nothing serves
  # the bare `int.leighhack.org` over TLS and every `legacy` name in `common/int-dns.nix` is
  # a single label under it, so the wildcard covers them and the apex costs nothing.
  certDomains = [
    "leighhack.org"
    "*.leighhack.org"
    "*.ai.leighhack.org"
    "*.int.leighhack.org"
  ];

  names = checkNames {
    # ---------------------------------------------------------------------------
    # Served by this box itself.
    # ---------------------------------------------------------------------------

    # The DNS canary. It has no upstream on purpose: a 200 from it is proof of the record,
    # dnsmasq, this nginx, this certificate and this ACL and nothing else, and the page
    # says which box answered — the question an operator actually has while both doors
    # exist.
    "bar.int.leighhack.org" = {
      page = "bar";
    };

    # The router's own dashboard (machines/gw/network-status.nix). Reachable from the
    # router itself via `lo`, so the JSON API keeps its one-address firewall rule.
    #
    # `lanToken` is what makes its one *write* verb work: `POST /api/wake/<name>`
    # requires the `X-Status-Token` header injected below, the same credential
    # `status-dashboard`'s `POST /api/restart/<unit>` already demands.  The read API
    # stays unauthenticated (the `lan` ACL is the access control); a verb that
    # changes another box's state is not, and this is the only way to prove a
    # request came through the door rather than from a page in the browser —
    # `crates/network-status/src/wake.rs` owns the check and §8 owns the decision.
    "network-info.int.leighhack.org" = {
      upstream = "http://${hosts.router}:8091";
      lanToken = true;
    };

    # The gate. `login` is a front-door name (it is in `common/int-dns.nix`'s `names`), so
    # once `*.int` answers here the gate has to be here too — a login flow served by a box
    # that no longer answers the name is the incoherence the front-door move exists to
    # remove. `127.0.0.1` is *this* box by definition: the `nginx-sso` unit runs here
    # (machines/gw/http.nix), so the OIDC callback is loopback again and the gate's listener
    # may finally be loopback. Public, because anyone who is not signed in must reach it.
    "login.int.leighhack.org" = {
      upstream = "http://127.0.0.1:8082";
      serverAliases = ["login.leighhack.org"];
      acl = "none";
      proxyHeaderBuffers = true; # the SSO cookie exceeds nginx's 4k header buffer
    };

    # The bot gate. The row names the **app** — the librespeed container, published on the
    # origin box's wildcard 8004 — and `anubis = true` makes nginx talk to the gate's socket
    # here instead, anubis's TARGET being set from this address. Moving the gate moves the
    # socket, and `users.users.nginx.extraGroups = [ anubis ]` moves with it or every
    # request through it is a 502 (services1's comment on that line names unix socket
    # permissions as the reason it exists).
    "speed.leighhack.org" = {
      upstream = "http://${hosts.services1}:8004";
      anubis = true;
      websockets = true;
      bodySize = "100M";
    };

    # ---------------------------------------------------------------------------
    # Direct rows: the door proxies to the box that runs the app.
    # ---------------------------------------------------------------------------

    # aibox (7 direct rows, counting strata-aibox; the `ai.*` pair below are origin rows
    # whose vhost is on services1 and whose upstream is llama-server on *this* box).
    # services3 has exactly one direct row (`strata-services3.int`), and it is listed with the
    # inference names below rather than in a block of its own.
    "alexandria.int.leighhack.org" = {
      upstream = "http://${hosts.aibox}:4200";
      websockets = true;
      bodySize = "1024M";
      timeouts = "3600s";
      proxyBuffering = false;
      note = "book uploads + audio generation that outlives a default read timeout";
    };
    "ai.int.leighhack.org" = {
      upstream = "origin";
      bodySize = "1024M";
      timeouts = "3600s";
      note = ''
        multi-location (an image-upload path and a `/srv/ai-resources` file root), so it is
        an origin row: the routing stays with the app (machines/services1/ai.nix)'';
    };
    "ai.leighhack.org" = {
      upstream = "origin";
      acl = "none";
      sso = true;
      bodySize = "1024M";
      timeouts = "3600s";
      note = ''
        gated, and easy to miss: `machines/services1/ai.nix` builds it with `lib.mkMerge` of
        an `mkSSOVirtualHost` over an `mkIntVhost`, so the gate is not visible at the vhost
        literal. The rendered-config comparison caught it (`GATE ai.leighhack.org
        services1=sso door=`) — deploying the row without `sso` would have put aibox's
        inference endpoint on the internet with no login, which is the one class of mistake
        this migration must not make.'';
    };
    "mcp.int.leighhack.org" = {
      upstream = "http://${hosts.aibox}:8000";
      websockets = true;
    };
    "whisper.int.leighhack.org" = {
      upstream = "http://${hosts.aibox}:8083";
      websockets = true;
      timeouts = "3600s";
      note = "WebSocket sessions sit idle while a model thinks";
    };
    "frigate-monitor.int.leighhack.org" = {
      upstream = "http://${hosts.aibox}:8090";
    };
    "aibox-status.int.leighhack.org" = {
      upstream = "http://${hosts.aibox}:8088";
      lanToken = true;
    };
    "immich.leighhack.org" = {
      upstream = "http://${hosts.aibox}:2283";
      websockets = true;
      bodySize = "50000M";
      timeouts = "600s";
      note = ''
        the row that used to be built with the *internal* vhost helper and `acl = ""`
        (finding: `immich.leighhack.org` is a public name wearing an internal vhost). The
        row says what it is: public, big uploads, WebSockets.'';
    };
    # The second Strata engine, on aibox's Radeon iGPU (machines/aibox/strata.nix):
    # the full 125B IQ2_XS, where `strata-services2` below is services2's Coder IQ1_M on the
    # RTX 3060.  Two names because there are two engines with different models; the
    # engine is reached on :8080 with an address, not a name, like every row here
    # (dnsmasq runs on this box and nginx must not ask it to start itself).
    #
    # `strataBearer = true` because the engine has an `api_key` and the key is one
    # secret (`strata_api_key`, shared by all three Strata engines by necessity — the
    # door injects one header): the name is LAN-only, so a client on the LAN should not
    # have to hold the inference key to use it, and taking the injected Bearer away
    # would 401 every request rather than open anything.  The engine's own
    # `allowed_hosts` (machines/aibox/strata.nix) lists this name, because nginx
    # forwards the client's Host header upstream.
    # Magnitude, the second engine on services2's one card (`machines/services2/magnitude.nix`),
    # and the row this box's inference default is served under since 2026-12-08.
    #
    # The port is the app's own (`magnitude serve` listens on 10100; `/inference/v1` is the
    # OpenAI dialect, `/inference/anthropic` the Anthropic one). The upstream is an address
    # for the same reason as every other row here.
    #
    # `strataBearer` and not a key of its own: with `network.enabled` Magnitude requires a
    # Bearer, and the key this row injects is the fleet's one engine key — the app's
    # `~/.magnitude/config.json` is set to the same secret at start. A second key here would
    # 401 every request through the door and read as a dead engine. The app's
    # `network.allowedHosts` names this Host, because nginx forwards the client's Host header.
    #
    # Timeouts are the row: a 150K-token prompt is a 216 s read before the first token
    # (measured), and SSE must not be buffered or the read never arrives.
    "magnitude.int.leighhack.org" = {
      # **The path is part of the upstream, and it is not decoration.** Magnitude serves its
      # OpenAI dialect at `/inference/v1` — its `/v1/models` is the app's landing page and
      # answers 403 (`{"error": …}`, measured 2026-12-08). nginx replaces the matched prefix
      # when `proxy_pass` has a URI, so `location /` + `proxy_pass http://host:10100/inference/`
      # turns the `/v1/…` every client here speaks into Magnitude's `/inference/v1/…`, once,
      # for the router, the hub, pi and a human with curl alike. The trailing slash is what
      # makes it a replacement rather than an append.
      upstream = "http://${hosts.services2}:10100/inference/";
      bodySize = "1024M";
      timeouts = "3600s";
      proxyBuffering = false;
      strataBearer = true;
      note = ''
        Magnitude 0.3.24 (pinned since 2026-12-10) serving Qwen4-35B-A3B NVFP4; `/props` is a
        403 on this engine, so the window and the thinking flag come from `/v1/models`
        (`context_length`, `reasoning.default_enabled`). Read `machines/services2/magnitude.nix`
        before touching the unit: the driver shim in it is what keeps the engine on the GPU instead of
        silently on the CPU.'';
    };

    # The Magnitude residency & speed page (`machines/services2/magnitude-monitor.nix`) — the
    # second `*.int` name of rule 14, kept off `magnitude.int` above because that one is the
    # inference proxy the agent dials and this one is a render loopback on 127.0.0.1:8214.
    #
    # `strataBearer` is off because the monitor holds no key and serves no engine API: it
    # reads the instance token from `/proc/<pid>/environ` on the box at ask time and prints
    # nothing secret, so the door forwards no credential and a default `lan` ACL is the row.
    "magnitude-status.int.leighhack.org" = {
      upstream = "http://${hosts.services2}:8214";
      note = ''
        Expert-bank residency (host/device slots, `diskBytes`) and per-request decode with the
        SSD-bytes-per-token column that answers whether a request reached the drive at all; the
        number that settled the "is RAM actually being used" question. Rendered from a timer's
        read, so each block carries the minute it was asked.'';
    };

    "strata-aibox.int.leighhack.org" = {
      upstream = "http://${hosts.aibox}:8080";
      bodySize = "1024M";
      timeouts = "3600s";
      proxyBuffering = false;
      strataBearer = true;
      note = ''
        first token can take minutes (the engine reads ~40 GB and fills its tiers), so
        the timeouts are the row and SSE must not be buffered; 1024M because a chat
        request carrying a base64 picture or a long transcript is not a 1 MiB body.'';
    };

    # services3's **Strata** engine (CUDA 12.8 / sm_61, GTX 1080 Ti), serving the
    # same Coder IQ1_M pack as `strata-services2.int` — `machines/services3/strata.nix`. It
    # replaced services3's llama.cpp on 2026-11-21 (that module is parked; its door
    # row, `llama.int.leighhack.org`, went with it — a name that 502s is worse than
    # no name). LAN-only by the default `acl`, and `strataBearer = true` for the
    # same reason `strata-aibox.int` has it: the engine holds `strata_api_key`, and one
    # door header serves every Strata engine, so the LAN name should not make a
    # browser client hold the key. The engine's own `allowed_hosts`
    # (machines/services3/strata.nix) lists this name because nginx forwards the
    # client's Host header upstream.
    "strata-services3.int.leighhack.org" = {
      upstream = "http://${hosts.services3}:8080";
      bodySize = "1024M";
      timeouts = "3600s";
      proxyBuffering = false;
      strataBearer = true;
      note = ''
        first token can take minutes on this card — it is Pascal, with ~4x less VRAM
        than the card the engine was tuned on, so the expert arena is read across
        RAM/SSD tiers before the first token. SSE must not be buffered and the
        timeouts are the row; 1024M because a chat body carrying a transcript is not
        1 MiB.'';
    };

    # The fleet's only **CPU-served** engine: services4 has no usable GPU (a `10de:0a65`
    # GT218 on `nouveau` takes no layer), so ~3.8 tok/s comes out of 12 Haswell-E threads
    # at a 1.5625 bpw quant of a ~56B-param MoE. It is a `direct` row like the other
    # inference names, and `strataBearer` is what lets `llm-hub` — which holds no LLM
    # credential of its own (rule 31) — ask it through the door. llama.cpp ignores the
    # injected key; the row is the guard's contract, not an auth requirement here.
    # `timeouts`/`proxyBuffering` are the row because a 64-token completion on this box
    # can sit at 260 ms/token, and SSE must not be buffered.
    "qwen4.int.leighhack.org" = {
      upstream = "http://${hosts.services4}:8093";
      bodySize = "1024M";
      timeouts = "3600s";
      proxyBuffering = false;
      strataBearer = true;
      note = ''
        llama.cpp, CPU-only, on the box `machines/services4/README.md` rules out for
        everything else; `machines/services4/llm-qwen4.nix`. 8k ctx, and the weights
        are off-store in /var/lib/qwen4 (a 21.3 GB download never inside a switch).'';
    };

    # The nightly network agent's page (`machines/services4/night-warden.nix`, port 8094).
    # `sso = true` is the whole point: nginx-sso puts `X-WEBAUTH-User` on the request
    # after the Authentik forward-auth, which is exactly the identity
    # `crates/night-warden/src/serve.rs::identity` reads, so a person opens this name in a
    # browser and logs in once rather than holding `X-Warden-Token`. The raw
    # `${hosts.services4}:8094` origin stays token-gated on purpose — it is the un-facaded
    # backend and the `X-Warden-Token` fallback for a box or a script, not the human door.
    # `acl` is the default `lan` for a `*.int` name: a page that states facts about other
    # boxes, which nobody wants on the public internet.
    "night-warden.int.leighhack.org" = {
      upstream = "http://${hosts.services4}:8094";
      sso = true;
    };

    # The nightly investigator's page (`machines/services1/services/night-audit.nix`, port 8099).
    # A **direct row** like `night-warden` above, not an `origin` one: since the front door moved to
    # `gw` there is no other box to mean by `origin`, and this crate's server binds `0.0.0.0` on
    # services1 with `IPAddressAllow` over the LAN networks, so the door reaches it directly.
    #
    # `sso = true` because the page has a person reader: nginx-sso puts `X-WEBAUTH-User` on the
    # request after the Authentik forward-auth, which is what
    # `crates/night-audit/src/serve.rs::identity` now accepts alongside the crate's own token —
    # and *before* that change every request but `/health` answered 401, because `common_web`
    # lower-cases header keys on the way in and the old lookup asked for the mixed-case spelling.
    # An unauthenticated request is sent to `login.leighhack.org` by the door's `error_page`, so a
    # browser logs in once rather than holding the token. The raw `${hosts.services1}:8099` origin
    # stays token-gated on purpose — it is the un-facaded backend, and the `X-Audit-Token` path for
    # a box or a script, not the human door.
    #
    # `acl` is the default `lan` for a `*.int` name: the page states facts about *other* boxes,
    # which nobody wants on the public internet, and it has no write route — it investigates, and
    # it does not act because somebody asked the page.
    "night-audit.int.leighhack.org" = {
      upstream = "http://${hosts.services1}:8099";
      sso = true;
      note = ''
        direct row to services1's 8099, gated by nginx-sso; the raw address stays token-gated'';
    };

    # The 10.3.1.30 VM (5).
    "access-api.int.leighhack.org" = {
      upstream = "http://10.3.1.30:8083";
      acl = "none";
      note = "public today via its DO record; the door keeps the ACL off it rather than widening a rule";
    };
    "api.int.leighhack.org" = {
      # services1 since 2026-11-16 (was the `apps1` VM). The Space API is this space's public
      # machine-readable presence: the door logged 7,939 external /space.json requests in 40 h
      # from spacer-fetch, Maps of Making, mapall.space, SpacePush, HackerspacesGlobe and the
      # hackerspace news feed, plus 448 /events.ics subscriptions. Of everything the door serves,
      # this is the row with an audience off the network, so it is the row least allowed to be
      # off-flake.  `docs/home-assistant-on-services1-2026-11-16.md`.
      upstream = "http://10.3.1.20:8081";
      serverAliases = ["api.leighhack.org"];
      acl = "none";
    };
    "jenkins.int.leighhack.org" = {
      upstream = "http://10.3.1.30:8082";
    };
    "user-tweaker.int.leighhack.org" = {
      upstream = "http://10.3.1.30:8084";
      serverAliases = ["user-tweaker.leighhack.org"];
    };
    "ha.int.leighhack.org" = {
      upstream = "origin";
      websockets = true;
      note = ''
        two locations, one of them an /auth/authorize rewrite with an injected
        `sub_filter` meta-refresh for the authentik round-trip — app-shaped, so it is an
        origin row and stays in machines/services1/http.nix'';
    };

    # The other single-box appliances.
    "id.int.leighhack.org" = {
      upstream = "origin"; # the authentik stack on services1, since the 2026-10-28 cutover
      serverAliases = [
        "id.leighhack.org"
        "authentik.int.leighhack.org"
      ];
      websockets = true;
      proxyBuffering = false;
      acl = "none";
      note = ''
        An origin rather than a one-line proxy because the app is loopback-bound on the box
        that runs it (`127.0.0.1:9000` behind that box's nginx) and because both hops need
        the websocket upgrade and unbuffered responses to be set twice for either to mean
        anything.  `acl = "none"` is not an oversight: `id.leighhack.org` is a public name
        and the IdP has always answered the internet on it — that is how members off-site
        sign in.

        `authentik.int` stays in `common/int-dns.nix`'s `exempt`, and keeps answering with
        10.3.1.36, and that address is no longer a second box: it moved onto services1 as a
        second interface address when the appliance was retired, because the switch logins'
        `radius-server host 10.3.1.36` and the LDAP clients' `ldaps://authentik.int.leighhack.org`
        could not be reconfigured. Read the consequence precisely, because it is easy to
        overstate in both directions: `authentik.int` resolves to **services1**, so the door
        is *bypassed* for that name and **nothing serves HTTPS on it** (measured with curl
        on 2026-10-28, and equally true of the appliance before the cutover — it answered
        web on :9000 only). The alias below is what the door would serve a request that
        arrived with that `Host`; getting there means the DNS answer changes, which is the
        open item in `docs/follow-ups.md`. What *is* true since the cutover is that both
        answers are one machine: HTTPS for `id.int` here, LDAPS and RADIUS on the bare
        address. docs/authentik-container-migration.md'';
    };
    "monster.int.leighhack.org" = {
      upstream = "https://10.3.1.11:8006"; # Proxmox
      websockets = true;
      acl = "none";
      note = "deliberately not LAN-ACL'd (it was `acl = \"\"` before the move); reachable from the tailnet ranges either way";
    };
    "truenas.int.leighhack.org" = {
      upstream = "https://10.3.1.6:443";
      websockets = true;
    };
    "firewall.int.leighhack.org" = {
      upstream = "http://${hosts.router}:60443";
      note = ''
        a **dead upstream, carried forward on purpose**. Nothing has listened on
        10.3.1.1:60443 since the retired appliance's admin UI was deliberately not
        reopened (the migration doc's first finding), so this vhost is a 502 today and is
        a 502 here. Moving it unchanged is the point: the migration changes no answer, and
        a name that stops resolving fails more confusingly than one that answers wrong.
        Delete it and its `common/int-dns.nix` row in the change that decides 60443 is
        never coming back — `docs/follow-ups.md`.'';
    };

    # services2 (2 + strata's public name).
    "services2-status.int.leighhack.org" = {
      upstream = "http://${hosts.services2}:8088";
      lanToken = true;
    };
    "strata-services2.int.leighhack.org" = {
      upstream = "http://${hosts.services2}:8080";
      bodySize = "1024M";
      timeouts = "3600s";
      proxyBuffering = false;
      strataBearer = true;
      note = "the LAN name gets the engine key injected; the public one forwards the client's own Authorization";
    };
    "strata.leighhack.org" = {
      upstream = "http://${hosts.services2}:8080";
      bodySize = "1024M";
      timeouts = "3600s";
      proxyBuffering = false;
      acl = "none";
    };

    # A non-box: the yunohost appliance at 10.3.1.39, behind three names.
    "webhooks.leighhack.org" = {
      upstream = "https://10.3.1.39:443";
      timeouts = "300";
      acl = "none";
    };
    "web-test.leighhack.org" = {
      upstream = "https://10.3.1.39:443";
      acl = "none";
    };
    "retro.leighhack.org" = {
      upstream = "https://10.3.1.39:443";
      acl = "none";
      note = ''
        `forceSSL = false` on services1 (it was the one public vhost that answered plain
        HTTP). The door terminates, so it answers HTTPS and redirects the HTTP hop; that
        is a behaviour change, and it is the intended shape of a front door rather than an
        accident of this move.'';
    };

    # SSO-gated upstreams that are not on the origin box.
    "voron.leighhack.org" = {
      upstream = "http://10.3.2.50"; # the Voron LCD/streaming box on CS_VLAN
      sso = true;
      bodySize = "1024M";
      timeouts = "3600";
    };
    # A second Voron box on CS_VLAN, added 2026-11-23 — same shape as `voron` above: a
    # public name, the gate in front of it, port 80 implied. Two facts to know before
    # trusting it. **10.3.2.110 is inside VLAN 226's dynamic pool** (`common/vlans.nix`:
    # 10.3.2.100–253), so this row pins an address dnsmasq may hand to another device on a
    # future lease; the durable form is a `common/dns-records.nix` row with the device's
    # MAC, the way `voron` (10.3.2.50) has one.
    #
    # `websockets` is not optional here and its absence is not a silent degradation: Mainsail
    # talks to Moonraker on `/websocket`, and without the upgrade headers the door forwards a
    # plain GET, the box's own nginx passes an *empty* `Upgrade` upstream, and aiohttp answers
    # `400 Can "Upgrade" only to "WebSocket".` — a page that renders and a printer that never
    # updates, with nothing in the door's log but a 400. Measured both ways on 2026-11-23:
    # `curl --http1.1` straight at 10.3.2.110 gives 101 and Moonraker's notifications, the same
    # request through the door gave the 400 until this line was added. (`voron` above predates
    # that measurement and has no `websockets`, so the same fault is untested, not absent —
    # `docs/follow-ups.md`.)
    "pete-voron.leighhack.org" = {
      upstream = "http://10.3.2.110";
      sso = true;
      websockets = true;
    };
    "frigate.leighhack.org" = {
      upstream = "http://${hosts.services1}:5000";
      sso = true;
      note = ''
        the *frigate* container publishes 5000 on services1's wildcard address, so this is
        a direct row to a port rather than an origin row through port 80 — and the reason
        the origin-reachability rule in `machines/gw/firewall.nix` has to name 5000 and not
        just 80/443.'';
    };
    "frigate.int.leighhack.org" = {
      upstream = "http://${hosts.services1}:5000";
      websockets = true;
    };

    # ---------------------------------------------------------------------------
    # Origin rows: services1 keeps the vhost, the door keeps the name.
    # ---------------------------------------------------------------------------

    "filestore.int.leighhack.org" = {
      upstream = "origin";
      bodySize = filestoreBodySize;
    };
    # The same file browser from outside the LAN (added 2026-11-28).  A **row of its
    # own rather than a `serverAliases` entry on the `*.int` row above**, because the
    # ACL is per server block and the two names need different ones: `.int` takes the
    # `lan` default (only the building may have it), this one takes the public default
    # and nothing else.  One row each is also what makes that visible — an alias
    # inherits its row's `acl` and would have opened the internal name too.
    #
    # **No `sso = true`, and that is deliberate rather than an oversight** — the gate
    # is the convention on every other public name here (`frigate`, `ai`,
    # `zigbee2mqtt`, the two Vorons).  filestore runs its own authentik login, and the
    # door's gate rewrites a 401: `sso` installs `error_page 401 = @error401`, which
    # turns the app's "no session yet" JSON answer into a 302 to
    # `login.leighhack.org`.  The SPA decides to log in by watching for that 401
    # (`frontend/src/api.rs`, and `ui.rs` redirects to `/auth/login` on it), so behind
    # the gate the SPA never sees the signal, gets a redirect chain on a `fetch`, and
    # the app cannot start its own login.  The gate is also the *wider* of the two:
    # its rules are by host and source address (`common/nginx-sso-config.nix`), so it
    # asks only that a client has an account, while the app's gate is the `Infra`
    # group.  What protects the public name is the app's OIDC, and the app is bound to
    # loopback with `CONFIG.ROUTER_ONLY` on its vhost, so nothing reaches it except
    # through this box.
    #
    # Two halves this row cannot state, and both have to be true or login 400s:
    # the app must know this name's callback URI (`FILESTORE_REDIRECT_URIS` in
    # `crates/filestore/src/main.rs`, whose default carries both names), and
    # authentik's provider must have it registered as a **strict** redirect URI
    # (`docs/authentik-oidc-notes.md`, the filestore row).
    "filestore.leighhack.org" = {
      upstream = "origin";
      bodySize = filestoreBodySize;
      note = "public twin of filestore.int: same origin, no LAN ACL, and gated by the app's own authentik login rather than by `sso` — see the block above";
    };
    "gocardless.int.leighhack.org" = {
      upstream = "origin";
    };
    "gatus.int.leighhack.org" = {
      upstream = "origin";
    };
    "grafana.int.leighhack.org" = {
      upstream = "origin";
      websockets = true;
    };
    "prometheus.int.leighhack.org" = {
      upstream = "origin";
    };
    "services1-status.int.leighhack.org" = {
      upstream = "origin";
      note = "the LAN token header is injected by the origin, where the dashboard runs";
    };
    "switch.int.leighhack.org" = {
      upstream = "origin";
      note = ''
        the switch configurator. Its trust in `X-WEBAUTH-USER` used to rest on binding
        loopback — measured on services1, `127.0.0.1:8097`, so it still does: the only
        path to that socket is this box → origin → socket. Do not "helpfully" republish
        it on a routable address; see `crates/switch-gui/src/routes.rs`.'';
    };
    "unifi-admin.int.leighhack.org" = {
      upstream = "origin";
      websockets = true;
      timeouts = "3600s";
      note = "the UniFi OS appliance UI on 127.0.0.1:11443";
    };
    "zigbee2mqtt.int.leighhack.org" = {
      upstream = "origin";
      websockets = true;
    };
    # The voice assistant's gateway.  `origin` because the socket it fronts is
    # loopback-only by design (`voice-assistant.nix` refuses any other bind), so the
    # door cannot reach it directly — and the page that calls it is on
    # `whisper.int.leighhack.org`, which is why the row exists at all: a phone must be
    # able to dial it over HTTPS.  No `sso`: the answers it gives are the same ones the
    # Slack bot gives in a public channel, and a login in front of a voice request is a
    # microphone that never gets to speak.  The timeouts are the origin's own business
    # (`machines/services1/services/voice-assistant.nix` sets 300 s there); the door's
    # defaults would cut a slow model off mid-turn and the page would report a network
    # error rather than a slow answer, which is a lie about which thing is slow.
    # The inference inventory. `origin` because the socket it fronts is loopback-only
    # by design (`machines/services1/services/llm-hub.nix` refuses any other bind), and
    # LAN by the `*.int` default, which is the whole ACL question for this page: it
    # publishes nothing the engines do not publish to any LAN client that can dial them,
    # but it is a *list* of what to dial, and the model ids on it come from
    # `/v1/models` rather than from anything written here (rule 31).
    # The inference router. **`direct`, not `origin`**: the socket it fronts is loopback-only
    # by design (`machines/gw/llm-hub.nix` refuses any other bind), and on this box an `origin`
    # row would be nginx proxying to itself by name — a request that leaves the door and comes
    # back to the same server block, one edit of `common/int-dns.nix` away from a loop. This is
    # the mirror of the migration's general rule: `origin` means "some other box's nginx", and
    # since the router moved onto the door there is no other box to mean.
    #
    # The timeouts and the body limit are the completion path's, not the page's, and both come
    # from measurements rather than from a guess: an agent prompt is routinely over the 1 MiB
    # default, and an answer from a box that had to load a model first takes minutes (55 s cold
    # on services2, `machines/services2/strata.nix`). Cutting either turns a slow model into a
    # network error, which is a lie about which thing is slow — the argument `voice.int`'s row
    # makes for the same reason one layer up.
    "llm.int.leighhack.org" = {
      upstream = "http://127.0.0.1:8197";
      bodySize = "64M";
      timeouts = "3600s";
      proxyBuffering = false;
    };

    # The public twin of `llm.int` above, added 2026-12-12. Same upstream, same limits,
    # same socket — the router is the same process either way, because the two rows are
    # one row that says *who may have the name* twice. `acl = "none"` is the whole
    # difference: the LAN row takes the `*.int` default and this one opts out, so the
    # world may dial it.
    #
    # **`llmApiKeyGate = true`, and why it is not optional.** The hub holds no LLM
    # credential of its own (AGENTS.md rule 31, `docs/llm-hub.md` §4): it reaches every
    # engine *via* the door's `*.int` rows, which inject `strataBearer`, so the engine
    # gets the key whatever a client sent. That makes `llm.int` safe — the LAN ACL is the
    # gate — and makes a public row **unsafe by construction**: an open name in front of
    # a socket that injects a credential is a free path to every card on the network, and
    # the client's `Authorization` is ignored on the way in. So the gate is at the door,
    # which is the box holding the client's connection (`acl`'s own argument, one field
    # up), and it compares the header the client *did* send against the secret rather
    # than injecting anything. A row without it would 401 nothing and serve the world.
    #
    # The key is `strata_api_key`, the one secret the engines already hold — measured
    # 2026-12-12 on services2: `Authorization: Bearer <that secret>` answers **200** on
    # `http://10.3.1.21:8080/v1/models` and no header answers **401**, so the public
    # endpoint is gated by the same credential the LAN path injects, and a client here
    # holds a credential where a LAN client holds none. Rule 13: the value is never
    # printed, only the path it is read from.
    #
    # **The page is open; the API is not** (`llmApiKeyOpen`, added 2026-12-13). The gate
    # above covers the whole vhost, so `GET /` answered the same 401 as a completion —
    # which makes the page, the one thing on this name that publishes nothing the
    # engines do not publish to any LAN client (`llm.int`'s own argument for existing),
    # unreadable by the members it is written for. So the four informational paths are
    # rendered as their own exact-match locations, and everything else keeps the `if`.
    # Exact (`location = /state`) rather than prefix (`location /state`) is the load-
    # bearing half: a prefix `/models` would quietly match `/models/load`, and `/v1` is
    # not on the list at all, so a route `crates/llm-hub` grows tomorrow lands behind
    # the gate by default. The four are what `handle()` answers before it reaches the
    # router — `/`, `/index.html`, `/state`, `/health` — and `checkRow` above refuses an
    # entry naming `/v1...`, `/models...` or `/props`, so the list cannot drift onto the
    # paid surface by accident.
    #
    # The record exists: `llm.leighhack.org` is a hand-added CNAME → `nginx.leighhack.org`
    # (`docs/router-and-dns.md`, "DigitalOcean zone leighhack.org", added 2026-12-07 and
    # verified propagating), and the cert needed no work because `*.leighhack.org` already
    # covers it — so the row and the name are both halves of the pair now.
    "llm.leighhack.org" = {
      upstream = "http://127.0.0.1:8197";
      acl = "none";
      bodySize = "64M";
      timeouts = "3600s";
      proxyBuffering = false;
      llmApiKeyGate = true;
      llmApiKeyOpen = ["/" "/index.html" "/state" "/health"];
      note = ''
        the public inference endpoint: same socket, same limits, open ACL, and the one
        field that makes it safe — `llmApiKeyGate`, because the hub injects the engine
        key downstream and holds none of its own; `llmApiKeyOpen` is the page's four
        paths, which the gate lets through because none of them reaches an engine'';
    };
    "voice.int.leighhack.org" = {
      upstream = "origin";
      timeouts = "300s";
      bodySize = "900k";
      note = "one voice turn is up to 150 s (the ask budget); 900k so the door refuses a long recording with a 413 before the app drops the socket (common_web::MAX_BODY_BYTES)";
    };
    "zigbee2mqtt.leighhack.org" = {
      upstream = "origin";
      sso = true;
    };
    # door-entry: one vhost pair today, each with its public name as an *alias*. Both are
    # **open on services1 today — no `LOCAL_NETWORK` on either block** (measured: 0 `allow`
    # lines), which is what lets the door hardware and members' phones dial it from outside
    # the LAN. `acl = "none"` is that fact, written down: the first draft of this table let
    # these two rows take the `*.int` default and would have locked the doors out, and the
    # only reason it is not in production is that the rendered configs were diffed by name
    # against services1's live `/etc/nginx/nginx.conf` before anything was deployed.
    "doors.int.leighhack.org" = {
      upstream = "origin";
      serverAliases = ["doors.leighhack.org"];
      acl = "none";
    };
    "api-doors.int.leighhack.org" = {
      upstream = "origin";
      serverAliases = ["api-doors.leighhack.org"];
      acl = "none";
    };
    "retro.int.leighhack.org" = {
      upstream = "origin";
      note = ''
        `root = /sas-16tb/ds-downloads/Retro` — a directory that exists because services1
        mounts the NAS, and the router deliberately mounts nothing. This is the row that
        makes the filesystem root stay where the mount is: the door only needs the name
        (the reason the origin design keeps the filesystem root where the mount is). Was
        plain HTTP; the door answers HTTPS.'';
    };
    "robot.ai.leighhack.org" = {
      upstream = "origin";
      acl = "none";
      note = "a static file root on services1 (/srv/ai-resources/resources/robot)";
    };
    "matrix.leighhack.org" = {
      upstream = "origin";
      websockets = true;
      # No `bodySize`/`timeouts` here, and the three rows below likewise: services1 sets none
      # on these four, and the first draft of this table invented 1024M/100M for them because
      # they are "obviously upload-heavy apps". The rendered comparison flagged it as drift.
      # A door that is more generous than its origin changes nothing (the origin still caps
      # the hop) and teaches the next reader nothing true, so the table says what services1
      # says and stops.
      note = "three synapse locations plus the client-discovery well-knowns: app-shaped, so an origin row";
    };
    "element.leighhack.org" = {
      upstream = "origin";
      note = "a built SPA (pkgs.element-web) served from a store path on the origin box";
    };
    "mattermost.leighhack.org" = {
      upstream = "origin";
      websockets = true;
    };
    "outline.leighhack.org" = {
      upstream = "origin";
    };
    "headplane.leighhack.org" = {
      upstream = "http://127.0.0.1:8086";
      websockets = true;
      note = "the headscale admin UI, kept as its own name; the daemons moved here with the front door";
    };
    "tailscale.leighhack.org" = {
      upstream = "http://127.0.0.1:8085";
      websockets = true;
      # headscale's own console. Two paths, which is why the row carries `locations`: the
      # root is headscale's 404 page and redirects to the admin UI, and `/admin` is
      # headplane on 8086. Everything else (the control protocol's `/key`, `/register`,
      # `/machine/...`) stays on 8085 — pointing the whole name at headplane would leave
      # every tailnet node unable to register.
      locations = {
        # `= /` rather than `/`: an exact match redirects the root, while every other
        # path (including `/key` and `/machine/...`) keeps the default proxy to 8085.
        "= /" = {
          extraConfig = ''
            rewrite ^/$ https://tailscale.leighhack.org/admin permanent;
          '';
        };
        "/admin" = {
          proxyPass = "http://127.0.0.1:8086";
          recommendedProxySettings = true;
          proxyWebsockets = true;
        };
      };
      note = "headscale's control server + `/admin` (headplane) — the name its OIDC issuer URLs point at; the daemons moved here with the front door";
    };
  };
}
