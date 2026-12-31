---
packages:
  takumi-js: patch
  takumi-pdf: patch
  "@takumi-rs/helpers": patch
---

# The first render in a new process starts sooner

The JSX converter and the WebAssembly glue of `takumi-pdf` now load only when a render uses them. The first PDF of a new Node process is ready about 6 ms sooner from CommonJS and 2 ms sooner from an ES module.
