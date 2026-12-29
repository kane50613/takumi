#!/bin/sh
# Prints the id of the run holding <artifact> for the newest commit of $BASE_REF that has one, from
# its own run or, as a newer merge replaces a waiting run, from the pull request that made it.
# Usage: base-run.sh <artifact name>
set -eu

repo="repos/$GITHUB_REPOSITORY"
builds=$(gh api "$repo/actions/artifacts?name=$1&per_page=100" \
  -q '.artifacts[] | select(.expired | not) | "\(.workflow_run.head_sha) \(.workflow_run.id)"')
commits=$(gh api "$repo/commits?sha=$BASE_REF&per_page=20" -q '.[].sha')

for commit in $commits; do
  merged=$(gh api "$repo/commits/$commit/pulls" \
    -q ".[] | select(.merge_commit_sha == \"$commit\") | .head.sha")

  for head in $commit $merged; do
    run=$(echo "$builds" | awk -v head="$head" '$1 == head { print $2; exit }')

    if [ -n "$run" ]; then
      echo "$run"
      exit 0
    fi
  done
done
