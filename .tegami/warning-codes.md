---
packages:
  takumi-core: minor
---

# Collect the warnings of one render

`takumi_core::diagnostics::collect` runs a render and returns its output together with its warnings. Each warning has a code, such as `missing-image`, so an application can act on it without reading the message. Renders on other threads keep their own warnings.

```rust
let (image, warnings) = diagnostics::collect(|| render(options));

for warning in &warnings {
  eprintln!("{}: {warning}", warning.code().as_str());
}
```

Without a collector, warnings go to the logger as before.
