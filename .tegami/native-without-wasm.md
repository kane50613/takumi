---
packages:
  takumi-js: patch
---

# Native deployments no longer ship the WebAssembly file

A Node.js or Bun server that renders with the native addon also carried `takumi_wasm_bg.wasm`. Bundlers and file tracers, such as the one Next.js and Vercel use, followed the fallback for WebContainers to it. A traced deployment is now 4 MB smaller. WebContainers find the file in `node_modules` when they need it.
