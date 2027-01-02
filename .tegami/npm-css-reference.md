---
packages:
  takumi-js: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  "@takumi-rs/cli": patch
  "@takumi-rs/helpers": patch
---

# Ship generated `CSS.md` support reference in npm packages

`@takumi-rs/core`, `@takumi-rs/wasm`, `takumi-js`, and `@takumi-rs/cli` now ship a compact, generated `CSS.md` listing every supported CSS property, at-rule, selector, unit, and function directly from `takumi-core`. Each package's `README.md` and exported style type doc comments (`Declarations`, `StyleRule`, `CssInput`, `NodeMetadata`) link to `CSS.md`.

`scripts/generate-css-docs.mts --check` runs in CI to fail when `CSS.md` drifts from the engine, and native `.node` and `.wasm` binaries grow by 0 bytes.
