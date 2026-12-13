---
packages:
  takumi-core: patch
  takumi: patch
  takumi-js: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
  takumi-paint: patch
---

# `<style>`, `<script>`, `<head>`, `<meta>`, and `<link>` count as siblings, as in the DOM

These elements now stay in the tree as hidden, empty elements, instead of leaving it. A selector that counts siblings matches as Chromium does: in `<style>…</style><p>a</p><p>b</p>`, `p:nth-child(2)` is the first paragraph, and `style + p` matches it. They stay hidden whatever `presets` a Rust caller passes to `FromHtmlOptions`, since they never draw.

The `th` element's default `text-align` is the `-internal-center` value its preset names, which gives way to a parent's `text-align` as in Chromium. A Rust caller whose own preset sets `text-align: center` on `th` now gets plain `center`.
