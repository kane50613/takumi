---
packages:
  takumi-core: minor
  takumi: minor
  "@takumi-rs/core": patch
---

# A tree nested as deep as the limit renders natively

A document nested about 200 levels or deeper crashed the Node.js process, since each level of layout and paint takes about 10 KB of stack and the render threads had 2 MiB. They now have 8 MiB, enough for the 512 levels the nesting limit allows, and a deeper document fails with the limit's error.

Rust callers that render on their own threads can size them with `RENDER_STACK_SIZE`, which `takumi::prelude` exports:

```rust
use std::thread::Builder;
use takumi::{prelude::*, render};

let image = Builder::new()
  .stack_size(RENDER_STACK_SIZE)
  .spawn(move || {
    let options = RenderOptions::builder()
      .viewport(viewport)
      .fonts(&fonts)
      .node(node)
      .build();

    render(options)
  })?
  .join();
```

WebAssembly still runs out of stack at about 300 levels, since its frames run on the JavaScript engine's own stack, which a library cannot enlarge. It fails with an error rather than ending the process.
