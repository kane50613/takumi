#!/bin/sh
# Appends the raw, gzip, and brotli sizes of a wasm module or native binary to the job summary, with the change from
# the same artifact of the PR base branch's latest build.
# Fails when the raw size grows by more than MAX_DELTA_BYTES, or the gzipped size by more than MAX_DELTA_GZIP_BYTES,
# unless the PR has the size-justified label,
# and when it grows a gzipped file past the one in the latest npm release of PUBLISHED_PACKAGE.
# Fails as well when the raw size passes CEILING_BYTES.
# BROTLI_QUALITY lowers the effort for a file that takes a minute at 11.
# Usage: report-binary-size.sh <label> <file path> <artifact name>
set -eu

label=$1
file=$2
artifact=$3

raw=$(wc -c < "$file")
gz=$(gzip -9 -c "$file" | wc -c)
br=$(brotli -q "${BROTLI_QUALITY:-11}" -c "$file" | wc -c)
base_raw=""
base_gz=""
base_br=""
missing=""

# Downloads the base artifact, which now and then fails for no lasting reason.
download() {
  for wait in 5 20 0; do
    rm -rf "$base"
    gh run download "$run" -R "$GITHUB_REPOSITORY" -n "$artifact" -D "$base" && return
    sleep "$wait"
  done
  return 1
}

if [ -n "${BASE_REF:-}" ]; then
  base="$RUNNER_TEMP/base-$artifact"
  run=$("$(dirname "$0")/base-run.sh" "$artifact") || {
    echo "::error::$label could not look up the latest $BASE_REF build, so the size gate could not run."
    exit 1
  }

  if [ -z "$run" ]; then
    echo "::warning::$label has no $BASE_REF build to compare with, so the size gate was not applied"
  elif download && [ -f "$base/$file" ]; then
    base_raw=$(wc -c < "$base/$file")
    base_gz=$(gzip -9 -c "$base/$file" | wc -c)
    base_br=$(brotli -q "${BROTLI_QUALITY:-11}" -c "$base/$file" | wc -c)
  else
    missing=1
  fi
fi

# Small steps under the limit above still add up, so the last release is the ceiling.
published_gz=""
if [ -n "${PUBLISHED_PACKAGE:-}" ] && [ -n "$base_gz" ] && [ "$gz" -gt "$base_gz" ]; then
  published="$RUNNER_TEMP/published-$artifact"
  mkdir -p "$published"
  npm pack "$PUBLISHED_PACKAGE@latest" --silent --pack-destination "$published" > /dev/null
  tar -xzf "$published"/*.tgz -C "$published"
  published_gz=$(gzip -9 -c "$published/package/$file" | wc -c)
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

problem=""
if [ -n "$base_raw" ] && [ -n "${MAX_DELTA_BYTES:-}" ] && [ $((raw - base_raw)) -gt "$MAX_DELTA_BYTES" ]; then
  problem="$label grew by $((raw - base_raw)) bytes, over the $MAX_DELTA_BYTES limit."
elif [ -n "$base_gz" ] && [ -n "${MAX_DELTA_GZIP_BYTES:-}" ] && [ $((gz - base_gz)) -gt "$MAX_DELTA_GZIP_BYTES" ]; then
  problem="$label grew by $((gz - base_gz)) gzipped bytes, over the $MAX_DELTA_GZIP_BYTES limit."
elif [ -n "$published_gz" ] && [ "$gz" -gt "$published_gz" ]; then
  problem="$label is $((gz - published_gz)) gzipped bytes larger than the latest release."
fi

if [ -n "$problem" ]; then
  # Read live so adding the label and re-running the job is enough.
  if gh pr view "$PR_NUMBER" -R "$GITHUB_REPOSITORY" --json labels -q '.labels[].name' | grep -qx size-justified; then
    echo "::notice::$problem The size-justified label allows it."
  else
    echo "::error::$problem Shrink it or add the size-justified label."
    exit 1
  fi
fi

if [ -n "${CEILING_BYTES:-}" ] && [ "$raw" -gt "$CEILING_BYTES" ]; then
  echo "::error::$label is $raw bytes, over the $CEILING_BYTES ceiling"
  exit 1
fi

if [ -n "$missing" ]; then
  echo "::error::$label has a base run but its $artifact artifact could not be read, so the size gate could not run."
  exit 1
fi
