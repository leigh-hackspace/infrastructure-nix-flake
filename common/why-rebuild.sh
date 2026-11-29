#!/usr/bin/env bash
# HELPER — read by `just why-rebuild`, run on one box. Not a module, not a package.
#
# "Why did that deploy take 20 minutes?" has no answer in the build log: nix prints no
# timestamps. The store DB does — every path carries a registration time and a deriver — so
# the question is answerable after the fact, and one number answers most of it:
#
#   **rebuilt-not-new** = outputs registered in the window whose `.drv` has been in the
#   store for more than an hour. The derivation was a cache hit; the *output* was not in the
#   store any more. That is the garbage collector eating the build cache, and
#   `nix.settings.keep-outputs` is the fix (`common/nix-gc.nix` has the measurement).
#
# Read-only: `nix path-info` and nothing else. Needs root only because the nix DB is read
# through the daemon on a multi-user install.
#
# Usage: why-rebuild.sh "<since, as date -d understands>"
set -uo pipefail

since="${1:-1 hour ago}"
from=$(date -d "$since" +%s) || { echo "why-rebuild: cannot parse '$since'"; exit 2; }
json=$(mktemp)
trap 'rm -f "$json"' EXIT

if ! sudo -n nix path-info --all --json > "$json" 2>/dev/null; then
    echo "why-rebuild: needs `sudo -n nix path-info --all --json` to work on this box"
    exit 1
fi

echo "  since: $(date -d "@$from" '+%Y-%m-%d %H:%M')  ($(hostname))"
jq -r --argjson a "$from" '
    to_entries | map(select(.value.registrationTime >= $a)) | length
  ' "$json" | sed 's/^/  paths registered in the window:                /'

echo "  split by origin:"
jq -r --argjson a "$from" '
    to_entries | map(select(.value.registrationTime >= $a))
    | group_by(if .value.deriver != null then "built here" else "copied in" end)
    | map("    \(length)  \(.[0] | if .value.deriver != null then "built here" else "copied in" end)") | .[]
  ' "$json"

# The headline: same derivation, output gone. A `.drv` older than its output by more than an
# hour cannot have been produced by this build, so the work was already done here once.
jq -r --argjson a "$from" '
    to_entries as $all
    | ($all | map(select(.value.deriver != null))
           | map({key: .key, value: .value.registrationTime}) | from_entries) as $drvTimes
    | ($all | map(select(.value.registrationTime >= $a and .value.deriver != null))) as $built
    | ($built | map(select(($drvTimes[.value.deriver] // .value.registrationTime) < (.value.registrationTime - 3600)))) as $rebuilds
    | "  rebuilt-not-new (derivation was already here):   \($rebuilds | length) of \($built | length) built paths",
      "    of which dependency-layer (cargo-/vendor/-deps): \($rebuilds | map(select(.key | test("cargo-|vendor-|-deps"))) | length)",
      "    bytes they account for:                          \((($rebuilds | map(.value.narSize // 0) | add) // 0) / 1048576 | floor) MB"
  ' "$json"

echo "  the eight biggest things built in the window:"
jq -r --argjson a "$from" '
    to_entries | map(select(.value.registrationTime >= $a and .value.deriver != null))
    | sort_by(-.value.narSize) | .[0:8][]
    | "    \(((.value.narSize // 0)/1048576)|floor)MB  \(.key | sub("/nix/store/[a-z0-9]{32,40}-"; ""))"
  ' "$json"

echo "  what the collector would take next (read-only dry run):"
if sudo -n nix-store --gc --print-dead 2>/dev/null > /tmp/why-rebuild-dead; then
    awk 'END {printf "    %d path(s) dead now, %d of them dependency-layer\n", NR, dead}
         /cargo-|vendor-|-deps/ {dead++}' /tmp/why-rebuild-dead
    sudo -n nix-store --option keep-outputs true --gc --print-dead 2>/dev/null \
        | awk 'END {printf "    with keep-outputs=true: %d dead (this is the one-line fix)\n", NR}'
    rm -f /tmp/why-rebuild-dead
else
    echo "    (nix-store --gc --print-dead unavailable)"
fi
