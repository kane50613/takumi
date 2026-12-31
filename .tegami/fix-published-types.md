---
packages:
  "@takumi-rs/bindings-js": patch
  "@takumi-rs/helpers": patch
  "@takumi-rs/wasm": patch
  takumi-js: patch
  takumi-paint: patch
---

# Projects with `skipLibCheck: false` type check again

`takumi-paint` and `takumi-js/wasm` under `nodenext` no longer get type errors from the published declarations, and `@takumi-rs/helpers` no longer needs `@types/node`.
