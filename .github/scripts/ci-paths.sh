#!/usr/bin/env bash
# Compare the merge commit to its first parent. A rename must check the old path too.
set -euo pipefail

docs=false
rust=true
packages=true
if [[ "$GITHUB_EVENT_NAME" == pull_request ]]; then
  test "$(git rev-parse HEAD^1)" = "$BASE_SHA"
  git diff --no-renames --name-only -z "$BASE_SHA" HEAD > "$RUNNER_TEMP/changed-paths"
  rust=false
  packages=false
  while IFS= read -r -d '' path; do
    case "$path" in
      docs/*) docs=true; continue ;;
      README.md|CONTRIBUTING.md|CODE_OF_CONDUCT.md|SECURITY.md) continue ;;
    esac
    packages=true
    # Rust includes the TypeScript headers with include_str!. Build scripts and lockfiles also rebuild.
    case "$path" in
      */dts-header.d.ts) rust=true ;;
      .tegami/*.md) ;;
      *)
        if [[ ! "$path" =~ ^(takumi-(bindings-js|helpers|image-response|js|napi|paint|pdf-js|wasm)|example|e2e)/.*\.[cm]?[jt]sx?$ ]]; then
          rust=true
        fi
        ;;
    esac
  done < "$RUNNER_TEMP/changed-paths"
fi

skip=()
if [[ "$rust" == false ]]; then
  skip+=(clippy check-crates test-rust test-wpt)
fi
if [[ "$packages" == false ]]; then
  skip+=(test-js test-bundlers test-pdf-bundlers test-pdf-native test-wasm check-packaging)
fi

echo "docs=$docs"
echo "rust=$rust"
echo "skip=$(jq -cn '$ARGS.positional' --args "${skip[@]}")"
