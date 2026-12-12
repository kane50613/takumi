---
packages:
  takumi-js: major
  "@takumi-rs/wasm": major
  takumi-pdf: major
  takumi-paint: major
---

# Vercel Edge is no longer a target

The `edge-light` export conditions are removed, so a Next.js route with `runtime = "edge"` no longer resolves takumi's WebAssembly build. Vercel recommends Node.js functions over Edge, and takumi renders there with the native binding.

#### Migration

Remove the `runtime` export, since Node.js is the default runtime. Cache Components accepts no `runtime` export at all.

```diff
- export const runtime = "edge";
```

With `takumi-js`, list `@takumi-rs/core` in `serverExternalPackages`, as the [Next.js guide](https://takumi.kane.tw/docs/frameworks/nextjs) shows. `takumi-pdf/next` loads its WebAssembly binary on Node.js and needs no entry.
