---
packages:
  takumi-core: patch
  takumi: patch
  takumi-pdf: patch
  takumi-paint: patch
  takumi-cli: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  "@takumi-rs/cli": patch
---

# Make unsupported CSS and generic font warnings accurate

- Real CSS properties that Takumi does not support yet keep the standard unsupported-property message without suggesting a spelling mistake. Unrecognized property names keep the spelling hint.
- No-op resets on unsupported CSS properties (such as `border-image: none`, `will-change: auto`, `zoom: 1`, `background-attachment: scroll`, and `text-rendering: optimizeLegibility`) and non-visual properties like `scrollbar-color` no longer emit warnings.
- Generic font families (`serif`, `sans-serif`, `system-ui`, `monospace`, `ui-monospace`) no longer suggest checking `font-family` spelling. Requesting `monospace` or `ui-monospace` without a loaded monospaced font prints one clear message.
