---
packages:
  takumi-core: minor
---

# Reuse a rendered scene until its next image changes

`ImageSource::render_in_context` samples an image using the host's clock and scaling mode. After painting, `RenderContext::valid_until_ms()` gives the exclusive end of the current frame in scene time. It returns `u64::MAX` for a still scene and `0` when the render reads the clock directly.

```rust
let image = source.render_in_context(width, height, &context)?;
let valid_until = context.valid_until_ms();
```
