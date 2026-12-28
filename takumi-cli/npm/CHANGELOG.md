## @takumi-rs/cli@0.4.2

### Every package ships its license

Each npm package now has a `LICENSE` file with the MIT and Apache 2.0 terms. The packages with a native binary or WebAssembly also list the crates inside, the Geist font and the code ported from other projects, each with its notice. The CLI downloads on GitHub hold the same list, and the crates on crates.io carry both license texts.

## @takumi-rs/cli@0.2.0

### `npx @takumi-rs/cli` runs takumi without Rust

The `takumi` command is on npm as `@takumi-rs/cli`, with a prebuilt binary for macOS, Windows, and Linux on x64 and arm64.

```sh
npx @takumi-rs/cli image card.html -o card.png --width 1200 --height 630
```
