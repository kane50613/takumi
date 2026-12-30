#!/bin/bash
# Builds what OSS-Fuzz runs into $OUT. projects/takumi of google/oss-fuzz only calls this path, so everything else
# can change here: targets, dictionaries, seeds, the toolchain and system packages.
# https://google.github.io/oss-fuzz/getting-started/new-project-guide/#buildsh
set -euo pipefail
cd "$(dirname "$0")"

# The image sets its own nightly, which would win over rust-toolchain.toml.
unset RUSTUP_TOOLCHAIN
rustup toolchain install

# AddressSanitizer refuses the static libc of musl, the default of a prebuilt `cargo fuzz`.
triple=x86_64-unknown-linux-gnu
cargo fuzz build -O --debug-assertions --fuzz-dir . --target "$triple"
for target in fuzz_targets/*.rs; do
  cp "target/$triple/release/$(basename "$target" .rs)" "$OUT/"
done
cp dictionaries/*.dict "$OUT/"

# seeds <target> <extension>...: packs the files of the repository a target starts from.
seeds() {
  local target=$1 extension files
  files=$(mktemp -d)
  shift
  for extension; do
    # Files in two folders can share a name.
    git -C .. ls-files -z "*.$extension" | (cd .. && xargs -0r cp --backup=numbered -t "$files")
  done
  zip -qrj "$OUT/${target}_seed_corpus.zip" "$files"
}
seeds html html
seeds font ttf otf ttc woff woff2
seeds image png jpg jpeg gif webp svg
