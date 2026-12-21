---
packages:
  takumi-js: major
  "@takumi-rs/wasm": major
  takumi-pdf: major
  takumi-paint: major
---

# Vercel Edge is no longer a target

Takumi no longer supports Vercel Edge, and its packages drop the `edge-light` export conditions. Vercel recommends Node.js functions over Edge, where `takumi-js` renders with the native binding.

#### Migration

Remove the `runtime` export, since Node.js is the default runtime. Cache Components accepts no `runtime` export at all.

```diff
- export const runtime = "edge";
```

With `takumi-js`, list `@takumi-rs/core` in `serverExternalPackages`, as the [Next.js guide](https://takumi.kane.tw/docs/frameworks/nextjs) shows.
