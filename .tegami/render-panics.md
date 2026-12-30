---
packages:
  "@takumi-rs/core": patch
---

# A panic in a render rejects its promise

A panic on a worker thread ended the whole process. It now rejects the promise of the call that caused it. A panic inside a Rust destructor still ends the process.

```ts
await renderer.render(node).catch((error) => console.error(error.message));

// Before
// The process aborted.

// After
// panicked: <message>
```
