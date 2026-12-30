#!/bin/sh
# Only pushes to the base branch build release artifacts. A merged PR can have
# a quick binding under the same name, even when its commit is on the base branch.
# Usage: base-run.sh <artifact name>
set -eu

repo="repos/$GITHUB_REPOSITORY"
runs=$(gh api -X GET "$repo/actions/workflows/ci.yml/runs" \
  -f branch="$BASE_REF" -f event=push -f per_page=20 -q '.workflow_runs[].id')

for run in $runs; do
  count=$(gh api "$repo/actions/runs/$run/artifacts?name=$1" \
    -q '[.artifacts[] | select(.expired | not)] | length')

  if [ "$count" -gt 0 ]; then
    echo "$run"
    exit 0
  fi
done
