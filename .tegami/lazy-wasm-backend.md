---
packages:
  takumi-js: patch
---

# A native-only deployment can leave out `@takumi-rs/wasm`

`takumi-js` loads its WebAssembly glue only when it renders with WebAssembly: when you pass a `module`, or inside a WebContainer. Before, loading `takumi-js` on Node.js or Bun always imported `@takumi-rs/wasm`. A deployment that left the package out of its trace, such as a Next.js standalone build in Docker, failed on its first render with `Cannot find package '@takumi-rs/wasm'`.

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
