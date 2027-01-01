---
packages:
  takumi-js: patch
  takumi-pdf: patch
  takumi-paint: patch
  "@takumi-rs/helpers": patch
---

# The first render in a new process starts sooner

The JSX converter loads only when a document uses JSX, and the CommonJS build of `takumi-pdf` no longer starts the ES module loader. The first PDF of a new Node process is ready about 6 ms sooner from CommonJS and 1 ms sooner from an ES module.
