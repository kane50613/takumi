#!/bin/bash
# Builds every fuzz target into $OUT, with its dictionary and seeds. CI and OSS-Fuzz both call it.
set -euo pipefail
cd "$(dirname "$0")"

# A nightly from the environment would win over rust-toolchain.toml.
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
    # Files in two folders can share a name; curated seeds below are added per target.
    git -C .. ls-files -z "*.$extension" ":!fuzz/seeds" | (cd .. && xargs -0r cp --backup=numbered -t "$files")
  done
  if [[ -d "seeds/$target" ]]; then
    cp --backup=numbered -t "$files" "seeds/$target"/*
  fi
  zip -qrj "$OUT/${target}_seed_corpus.zip" "$files"
  rm -rf "$files"
}
seeds html html
seeds font ttf otf ttc woff woff2
seeds image png jpg jpeg gif webp svg
seeds coverage
seeds stroke
