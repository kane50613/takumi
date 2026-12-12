---
packages:
  takumi-js: major
  "@takumi-rs/wasm": major
  takumi-pdf: major
  takumi-paint: major
---

# Vercel Edge is no longer a target

The `edge-light` export conditions are removed, so a Next.js route with `runtime = "edge"` no longer resolves takumi's WebAssembly build. Next.js 16.3 removes `runtime = "edge"`, and Vercel recommends Node.js functions, where takumi renders with the native binding.

#### Migration

```diff
- export const runtime = "edge";
+ export const runtime = "nodejs";
```

List `@takumi-rs/core` in `serverExternalPackages`, as the [Next.js guide](https://takumi.kane.tw/docs/frameworks/nextjs) shows.
