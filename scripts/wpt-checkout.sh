#!/bin/sh
# Checks out the web-platform-tests that takumi/tests/wpt_reftests.rs runs into $WPT_ROOT, or
# target/wpt, at the revision and paths in takumi/tests/wpt-checkout.txt, and stamps the checkout with them.
set -eu

root="$(cd "$(dirname "$0")/.." && pwd)"
dir="${WPT_ROOT:-$root/target/wpt}"
# The data file's entries one a line, without comments: the revision, then the paths.
spec="$(sed 's/#.*//' "$root/takumi/tests/wpt-checkout.txt" | tr -s ' \t\r\n' '\n' | sed '/^$/d')"
revision="$(printf '%s\n' "$spec" | sed -n 1p)"
paths="$(printf '%s\n' "$spec" | sed 1d)"
stamp="$dir/.takumi-paths"

if [ "$(git -C "$dir" rev-parse HEAD 2>/dev/null)" = "$revision" ] \
  && [ "$(cat "$stamp" 2>/dev/null)" = "$spec" ] \
  && git -C "$dir" diff --quiet HEAD --; then
  exit 0
fi

mkdir -p "$dir"
git -C "$dir" init -q
git -C "$dir" remote remove origin 2>/dev/null || true
git -C "$dir" remote add origin https://github.com/web-platform-tests/wpt.git
# Re-adding the remote drops the partial clone settings, without which Git cannot fetch the blobs
# a wider path list needs.
git -C "$dir" config remote.origin.promisor true
git -C "$dir" config remote.origin.partialclonefilter blob:none
# shellcheck disable=SC2086 # The paths split on purpose.
git -C "$dir" sparse-checkout set $paths
git -C "$dir" fetch -q --depth 1 --filter=blob:none origin "$revision"
git -C "$dir" checkout -q --force FETCH_HEAD
test -d "$dir/css/css-inline" || { echo "wpt-checkout: $dir/css is missing after checkout" >&2; exit 1; }
printf '%s\n' "$spec" > "$stamp"
