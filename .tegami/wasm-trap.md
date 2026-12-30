---
packages:
  "@takumi-rs/wasm": minor
  takumi-pdf: minor
  takumi-paint: minor
---

# WebAssembly renderers stop after a trap

If a WebAssembly call traps, the first call reports the original error. Later calls on that instance explain how to start again. Reload the page to load the module again. On Cloudflare Workers, the module loads again when the platform starts a new isolate. A new renderer in the same module still shares the failed instance.

Ordinary errors, such as an invalid font, leave the renderer ready for the next call.
