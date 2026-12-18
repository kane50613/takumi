---
packages:
  "@takumi-rs/wasm": patch
---

# `@takumi-rs/wasm/auto` types its default export in Node.js and Bun

Its Node.js and Bun loaders export `init` as their default, but their declarations left it out, so `import init from "@takumi-rs/wasm/auto"` from an ES module failed to typecheck under `nodenext` resolution.
