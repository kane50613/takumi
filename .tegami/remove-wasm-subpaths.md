---
packages:
  "@takumi-rs/wasm": major
---

# `@takumi-rs/wasm/vite` and `@takumi-rs/wasm/no-bundler` are removed

`@takumi-rs/wasm/no-bundler` exported the same module as `@takumi-rs/wasm`, and `@takumi-rs/wasm/vite` resolved the WebAssembly binary the way `@takumi-rs/wasm/auto` does. Import from those instead.

#### Migration

```diff
- import init, { Renderer } from "@takumi-rs/wasm/no-bundler";
+ import init, { Renderer } from "@takumi-rs/wasm";

- import module from "@takumi-rs/wasm/vite";
+ import module from "@takumi-rs/wasm/auto";
```
