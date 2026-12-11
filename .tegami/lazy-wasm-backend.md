---
packages:
  takumi-js: patch
---

# A native-only deployment can leave out `@takumi-rs/wasm`

A deployment on Node.js or Bun that renders on the native backend now works without `@takumi-rs/wasm` in its trace, such as a Next.js standalone build in Docker. Before, loading `takumi-js` always imported the package, and the first render failed with `Cannot find package '@takumi-rs/wasm'`.

`takumi-js` now loads its WebAssembly glue only when it renders with WebAssembly:

- when you pass a `module`
- inside a WebContainer

```ts title="next.config.ts"
const config: NextConfig = {
  output: "standalone",
  serverExternalPackages: ["@takumi-rs/core"],
  // Leaves @takumi-rs/wasm out of the standalone trace.
  outputFileTracingExcludes: { "*": ["node_modules/@takumi-rs/wasm/**"] },
};
```

```diff
- GET /og → 500: Cannot find package '@takumi-rs/wasm'
+ GET /og → 200: the image renders on the native backend
```
