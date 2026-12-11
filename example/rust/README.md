# Render an image in Rust

[`src/main.rs`](./src/main.rs) registers a font, builds a text node, renders a 1200 × 630 image, and writes it as a lossless WebP.

## Run

```bash
cd example/rust
cargo run
```

The program writes `output.webp` to the current directory.

## Fonts

Takumi does not load system fonts. The example embeds Geist with `include_bytes!` and registers it through `Fonts` and `FontResource` before rendering text.

See the [`takumi` crate README](../../takumi/README.md#example) for the rest of the rendering API.
