## @takumi-rs/cli@0.4.4

### Animated text strokes stop at zero width

When an easing curve overshoots, Takumi now clamps negative `-webkit-text-stroke-width` values to `0px`.

### An empty `src` in an HTML string gives a warning

`<img src="">` in an HTML string used to leave out the image without a word. It now logs the warning a node tree already got: "left out the image of an `<img>`, since its `src` is empty." An `<img>` without a `src` stays silent.

The selector `img[src]` now matches such an image too, as in a browser. Its size does not change.

### The CLI warns once about a sheet it cannot load

A style sheet that several `@import` rules name gave a warning for each of them. It is now reported once, and a document with many such rules takes less memory.

### The CLI decodes an image at the size it draws

`takumi` decoded every image of a document at its full size before the render. It now decodes a bitmap when it is drawn and at that size, as the Node.js and WebAssembly packages do. A page with many large images takes less time and memory.

### The CLI renders deeply nested documents on Windows

`takumi` now renders on a thread with enough stack for a document nested to the limit. The main thread of a Windows program has 1 MiB, which held about 200 nested blocks.

### A deeply nested `calc()` no longer overrides a valid width

If a `calc()` expression without variables nests more than 75 levels deep, Takumi ignores the declaration and lists it in `ignoredDeclarations`. For example, a preceding `width: 10px` now stays at 10px instead of reverting to `auto`.

### Even dithering behind text

With `dithering: "ordered-bayer"`, the gradient behind an inline element now dithers on the same pixel grid as the rest of the picture, wherever the element sits. Without dithering, such a gradient can differ by one colour step at a few pixels.

### `..` after a symlink names the directory other programs name

In a path such as `link/..`, `takumi` now follows the symlink before it steps up, as Unix does. Windows still steps up by name.

### `--selector` keeps only the element it names

`takumi image --selector` on an inline element with `position: relative` wrote the whole block around it. It now writes the box of the element.

### The background of `<body>` covers the whole picture

The background of `<html>` now covers the whole image. If `<html>` has no background, Takumi uses the background of `<body>` unless either element has CSS containment. It used to stop at the element's box, so a `<body>` with a margin, rounded corners, or little content left the rest of the image transparent.

In a paged PDF it covers the area inside the margins of every page. A gradient or an image takes its size and position from the box of `<html>` and repeats from there.

Node trees and JSX without `<html>` or `<body>` render as before.

If you draw a scene with `takumi-core` yourself, handle the new `ChunkPart::Canvas`, which paints this background. `BoxPainter::of_canvas` prepares it.

## @takumi-rs/cli@0.4.2

### Every package ships its license

Each npm package now has a `LICENSE` file with the MIT and Apache 2.0 terms. The packages with a native binary or WebAssembly also list the crates inside, the Geist font and the code ported from other projects, each with its notice. The CLI downloads on GitHub hold the same list, and the crates on crates.io carry both license texts.

## @takumi-rs/cli@0.2.0

### `npx @takumi-rs/cli` runs takumi without Rust

The `takumi` command is on npm as `@takumi-rs/cli`, with a prebuilt binary for macOS, Windows, and Linux on x64 and arm64.

```sh
npx @takumi-rs/cli image card.html -o card.png --width 1200 --height 630
```
