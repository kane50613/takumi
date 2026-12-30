# takumi threat model

takumi renders HTML, JSX, CSS and Tailwind classes to PNG, JPEG, WebP, GIF, SVG and PDF, without a browser. It is a Rust library with bindings for Node.js (`@takumi-rs/core`), WebAssembly (`@takumi-rs/wasm`, `takumi-pdf`) and a command line program (`takumi-cli`). A common use is a public web server that draws social cards, invoices or reports from data its users send.

## Where untrusted input enters

Treat these as written by an attacker:

- Images: PNG, APNG, JPEG, GIF, WebP and SVG, as bytes or `data:` URLs.
- Fonts: TTF, OTF, WOFF and WOFF2, including variable and color fonts.
- HTML, inline SVG, style sheets, inline styles and Tailwind classes.
- Text, in any script.

The code that calls takumi is trusted. So are its options: output size, quality, `allowUrl`, `fetch`, limits, and the directories it grants to the command line program.

## What matters most

1. Our own readers in `takumi-core/src/resources`: `png_reader.rs`, `webp_reader`, `image_decoder/jpeg`, the GIF reader, `font/woff.rs` and `font/woff2.rs`.
2. Fonts after they load: `takumi-core/src/fonts`, and `takumi-pdf/src/subsetter`, which writes part of the font into a PDF.
3. `unsafe` blocks, mostly SIMD, and the safe functions that call them.
4. The parsers in `takumi-core/src/html`, `takumi-core/src/style` and `takumi-core/src/svg`.
5. Layout and drawing: `takumi-core/src/layout`, `takumi-raster`, `takumi-svg` and `takumi-pdf`.
6. The bindings in `takumi-napi`, `takumi-wasm` and `takumi-bindings-common`: buffers, lifetimes and threads between JavaScript and Rust.
7. What JavaScript fetches, in `takumi-helpers/src/fetch*`: URLs and redirects that get past `allowUrl`, and one render reading another's cached files.
8. `takumi-cli`: a document that reads a file outside the directories it was granted, or reaches the network.

`docs`, `example`, `e2e`, `scripts` and test code are out of scope. Bugs in dependencies are in scope when input reaches them through takumi. `skrifa`, `read-fonts` and `harfrust` come from our own forks, named in `Cargo.toml`.

## How we rate severity

- Critical: running code, or writing outside a buffer, from any input above.
- High: reading memory or files the input should not see, output that holds another render's data, and memory errors that only crash.
- High: a small file, up to about 1 MB, that takes gigabytes of memory or never finishes at an ordinary output size.
- Medium: a panic, abort or stack overflow. In a server it can end the process.
- Medium: time or memory that grows much faster than the input, but ends within a minute.
- Low: anything that needs unusual options from the trusted caller.

Work that grows in step with the input, the output size or the number of pages is expected. Without `allowUrl`, takumi fetches every URL in the markup. This is documented, so it is not a finding on its own. Wrong pixels alone are not a security bug.

## How to exercise it

The checkout is `/src`, built with debug assertions and overflow checks.

- `cargo test --locked --offline -- --skip wpt_reftests` runs the Rust tests. The skipped tests need a separate checkout.
- `target/debug/takumi --help` lists what the command line program draws. It is the shortest way from a file to a picture or PDF.
- `cd takumi-napi && bun test` runs the Node.js binding.
- `cargo +nightly fuzz run <target> --fuzz-dir fuzz` runs the targets in `fuzz/fuzz_targets`. Start them from the files in `assets` and `takumi/tests`, since an empty corpus barely gets past the file headers.

Please send the smallest input that shows the problem, and the call that draws it. Group findings with one cause into one report.
