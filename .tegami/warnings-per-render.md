---
packages:
  takumi-js: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
  takumi-paint: patch
---

# Each render prints its own warnings, and takumi-paint prints them too

A render now prints the `takumi:` warnings it gave once it settles, since the native code hands them back with its output instead of logging them process-wide. `takumi-paint` used to print none, such as an unsupported CSS property, and now prints them as the other packages do. A `console.warn` that throws still leaves the render alone.
