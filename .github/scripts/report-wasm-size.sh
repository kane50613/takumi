#!/bin/sh
# Appends the raw, gzip, and brotli sizes of a wasm build to the job summary, with the change from
# the same artifact of the PR base branch's latest successful run.
# Fails when the raw size grows by more than MAX_DELTA_BYTES, unless the PR has the size-justified label.
# Usage: report-wasm-size.sh <label> <wasm path> <artifact name>
set -eu

label=$1
wasm=$2
artifact=$3

raw=$(wc -c < "$wasm")
gz=$(gzip -9 -c "$wasm" | wc -c)
br=$(brotli -q 11 -c "$wasm" | wc -c)
base_raw=""
base_gz=""
base_br=""
missing=""

if [ -n "${BASE_REF:-}" ]; then
  base="$RUNNER_TEMP/base-$artifact"
  run=$(gh run list -R "$GITHUB_REPOSITORY" --workflow ci.yml --branch "$BASE_REF" --status success -L 1 --json databaseId -q '.[0].databaseId') || {
    echo "::error::$label could not look up the latest successful $BASE_REF run, so the size gate could not run."
    exit 1
  }

  if [ -z "$run" ]; then
    echo "::warning::$label has no successful $BASE_REF run to compare with, so the size gate was not applied"
  # Every module of one artifact reads the same download, which `gh run download` refuses to
  # write over.
  elif [ ! -d "$base" ] && ! gh run download "$run" -R "$GITHUB_REPOSITORY" -n "$artifact" -D "$base" > /dev/null 2>&1; then
    missing=1
  elif [ -f "$base/$wasm" ]; then
    base_raw=$(wc -c < "$base/$wasm")
    base_gz=$(gzip -9 -c "$base/$wasm" | wc -c)
    base_br=$(brotli -q 11 -c "$base/$wasm" | wc -c)
  else
    echo "::notice::$label is new in this PR, so $BASE_REF has no size to compare it with"
  fi
fi

{
  echo "| $label | bytes | MiB | change from \`${BASE_REF:-base}\` |"
  echo "| --- | ---: | ---: | ---: |"
  awk -v raw="$raw" -v gz="$gz" -v br="$br" -v base_raw="$base_raw" -v base_gz="$base_gz" -v base_br="$base_br" 'BEGIN {
    printf "| raw | %d | %.2f | %s |\n", raw, raw / 1048576, delta(raw, base_raw)
    printf "| gzip | %d | %.2f | %s |\n", gz, gz / 1048576, delta(gz, base_gz)
    printf "| brotli | %d | %.2f | %s |\n", br, br / 1048576, delta(br, base_br)
  }
  function delta(now, before) {
    if (before == "") return "n/a"
    return sprintf("%+d (%+.2f%%)", now - before, 100 * (now - before) / before)
  }'
} >> "$GITHUB_STEP_SUMMARY"

if [ -n "$base_raw" ] && [ -n "${MAX_DELTA_BYTES:-}" ] && [ $((raw - base_raw)) -gt "$MAX_DELTA_BYTES" ]; then
  # Read live so adding the label and re-running the job is enough.
  if gh pr view "$PR_NUMBER" -R "$GITHUB_REPOSITORY" --json labels -q '.labels[].name' | grep -qx size-justified; then
    echo "::notice::$label grew by $((raw - base_raw)) bytes, allowed by the size-justified label"
  else
    echo "::error::$label grew by $((raw - base_raw)) bytes, over the $MAX_DELTA_BYTES limit. Shrink it or add the size-justified label."
    exit 1
  fi
fi

if [ -n "$missing" ]; then
  echo "::error::$label has a base run but its $artifact artifact could not be read, so the size gate could not run."
  exit 1
fi
