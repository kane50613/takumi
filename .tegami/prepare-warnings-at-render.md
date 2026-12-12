---
packages:
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-pdf: minor
  takumi-paint: minor
---

# A prepared source's warnings print when it renders

A renderer's `prepare()` holds the warnings it finds, such as characters no font draws or an image that failed to load, and the first render of the prepared source prints them with its own. Before, `prepare()` printed them itself, apart from the render they belong to.
