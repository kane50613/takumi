---
packages:
  takumi-js: patch
---

# The error for a missing native package says what to do

When `@takumi-rs/core` cannot be loaded, the error now names the two usual causes and links to the page with the fix for each bundler and platform.

```txt
// Before
Failed to load the native @takumi-rs/core backend. On a runtime without the native addon, pass a `module` (a WASM binary) to render with the WASM backend instead.

// After
Failed to load the native @takumi-rs/core backend. Keep @takumi-rs/core out of the bundle and install its package for this platform, see https://takumi.kane.tw/docs/troubleshooting#cannot-find-native-binding. On a runtime without the native addon, pass a `module` (a WASM binary) to render with the WASM backend instead.
```
