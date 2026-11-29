#!/usr/bin/env bash
# HELPER — read by `just deploy`, run on the box being deployed. Not a module, not a package.
#
# Ask the fleet's cache hub (`common/build-cache.nix`) for *this machine's own* new
# toplevel, so the switch that follows substitutes instead of compiling. Three rules this
# has to respect, which is why it is a file and not a line of shell in the recipe:
#
#   * **never a dependency.** No hub, no key, no path there — every branch ends in `exit 0`
#     except a usage error. A cache miss is the normal case, not a failure of the deploy.
#   * **never inside the switch's status.** `just deploy` confirms in the same shell
#     invocation as the switch (AGENTS rule 4), so this runs *before* it and its exit status
#     is deliberately invisible to that `&&`.
#   * **not delegation** (AGENTS rule 22): the box evaluated its own config, decided what it
#     needs, and is fetching bytes that already exist. Substitution is not building.
#
# The evaluation is the same one the switch does; `.outPath` instantiates the derivation
# without realising it, so this cannot turn a config-only switch into a compile.
#
# Usage: pull-toplevel.sh <machine>
set -uo pipefail

machine="${1:-}"
[ -n "$machine" ] || { echo "usage: pull-toplevel.sh <machine>"; exit 2; }

if ! command -v infra-cache-pull >/dev/null 2>&1; then
    echo "  cache: this box has no infra-cache-pull yet (it arrives with the switch that"
    echo "         enables common/build-cache.nix) — building as before"
    exit 0
fi

toplevel=$(nix eval --raw ".#nixosConfigurations.$machine.config.system.build.toplevel.outPath" 2>/dev/null) || {
    echo "  cache: could not evaluate this machine's toplevel; carrying on"
    exit 0
}

if [ -e "$toplevel" ]; then
    echo "  cache: toplevel already local — nothing to fetch"
    exit 0
fi

echo "  cache: asking the hub for $(basename "$toplevel")"
timeout 3600 infra-cache-pull "$toplevel" || true
exit 0
