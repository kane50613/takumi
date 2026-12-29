#!/bin/sh
# Prints the id of the run holding <artifact> for the newest commit of $BASE_REF that has one, from
# its own run or, as a newer merge replaces a waiting run, from the pull request that made it. That
# build can lack commits merged since the pull request was last updated.
# Usage: base-run.sh <artifact name>
set -eu

repo="repos/$GITHUB_REPOSITORY"
commits=$(gh api -X GET "$repo/commits" -f sha="$BASE_REF" -f per_page=20 -q '.[].sha')

for commit in $commits; do
  merged=$(gh api "$repo/commits/$commit/pulls" \
    -q ".[] | select(.merge_commit_sha == \"$commit\") | .head.sha")

  for head in $commit $merged; do
    runs=$(gh api "$repo/actions/runs?head_sha=$head" \
      -q ".workflow_runs[] | select(.head_repository.full_name == \"$GITHUB_REPOSITORY\") | .id")

    for run in $runs; do
      count=$(gh api "$repo/actions/runs/$run/artifacts?name=$1" \
        -q '[.artifacts[] | select(.expired | not)] | length')

      if [ "$count" -gt 0 ]; then
        echo "$run"
        exit 0
      fi
    done
  done
done
