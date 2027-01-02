## @takumi-rs/cli@0.5.0

### Render CSS animations, video, and contact sheets from the CLI

`takumi` now renders CSS `@keyframes` animations directly to `.gif`, `.apng`, and animated `.webp` (when timeline flags such as `--fps` are passed), encodes `.mp4`, `.webm`, and `.mov` through `ffmpeg`, samples any moment with `--at`, and builds labeled contact sheets with `--sheet`.

Still images and PDFs now default to the end of finite CSS animations so fade-in pages appear settled. Pass `--at 0s` to preserve the previous `0ms` frame:

```sh
# Before (rendered at 0ms)
takumi card.html -o card.png

# After (default settles finite animations; pass --at 0s for 0ms)
takumi card.html -o card.png --at 0s
```

### JPEG output blends translucent pixels over black

Semi-transparent elements and antialiased edges on a transparent canvas now blend over black when encoded as JPEG instead of keeping their unmultiplied RGB channels at full brightness. Opaque images stay on the unchanged fast path.

### Render paged documents as one image per page

- Render paginated documents as one PNG, JPEG, WebP, or SVG per page with a `%d` (or zero-padded `%03d`) placeholder in `-o`, matching the PDF layout (`@page` rules, margin boxes, `--page`, `--margin`, `--pages`, `--header`, `--footer`, `--background`, `--dpr`, and `--quality`).

  ```sh
  takumi report.html -o page-%02d.png --dpr 2
  # writes page-01.png, page-02.png, ...
  ```

### Large pages with utility classes resolve styles four times as fast

A page whose stylesheet registers many `@property` rules, as Tailwind CSS v4 writes them, no longer copies a custom property whose value stays the same. The style tree of a large page takes 97 ms instead of 388 ms. The output does not change.

### PDFs and page images show animations of headers, footers, and narrow pages at their end

The CLI draws a PDF or a page image when its CSS animations have ended. It now also counts animations in `--header` and `--footer`, and those in `@media` rules for the width between the margins.

### Broader CSS values, 2D-equivalent 3D transforms, and `clip: rect()`

Stylesheets written for browsers now parse more standard and prefixed values without warnings.

- `align-self`, `justify-self`, and `place-self` accept `auto`, `align-items` and `align-self` accept `first baseline`, and `justify-content` accepts `left` and `right`.
- Linear gradients accept side corners in either order (`to right bottom`), and `@charset` parses without a warning.
- `-webkit-sticky`, `-webkit-calc()`, `-webkit-fill-available`, `-moz-available`, and the `-webkit-` and `-moz-` forms of `min-content`, `max-content`, and `fit-content` work like their standard names.
- `translate3d()`, `translateZ(0)`, `scale3d()`, three-value `scale`, `rotateZ()`, and `matrix3d()` work whenever they equal a 2D transform without perspective or Z depth, and a zero Z scale hides the box.
- `clip: rect()` clips absolutely and fixed positioned elements, matching common screen-reader-only hide rules.

```css
/* Before: ignored, so the absolutely positioned element stayed visible */
/* After: clips the element to an empty box and hides it */
.sr-only {
  position: absolute;
  clip: rect(0, 0, 0, 0);
}
.badge {
  position: -webkit-sticky;
  justify-content: right;
  background-image: linear-gradient(to right bottom, #10b981, #2563eb);
  transform: translate3d(12px, 0, 0) rotateZ(4deg);
  scale: 1.1 1.1 1;
}
```

### PNG images encode almost three times as fast

On eight 1200x630 cards, encoding PNG takes 26 ms instead of 70 ms on one native core, and 24 ms instead of 41 ms in WebAssembly. Pixels stay the same and files are about 1% smaller. Animated PNGs that mix flat and detailed frames get up to 15% smaller. The bytes of PNG files change, also inside SVG output, and a GIF can list its colors in another order.

### Large pages render up to twice as fast from the CLI

`takumi` keeps the styles it computed while finding fonts and images, and lays out a page once for a PNG, JPEG, WebP, SVG, or `takumi paint`. A large page takes 0.9 s instead of 2.1 s. The output does not change.

### Add `takumi css` command to inspect supported CSS directly from the engine

`takumi css` lists every supported CSS property, at-rule, selector, unit, and function directly from `takumi-core`'s own style tables, answers single-property and prefix queries (`takumi css box-shadow`, `takumi css grid`, `takumi css backdrop-blur`), and emits structured JSON with `--json`.

```sh
takumi css box-shadow
takumi css --json
```

Unsupported-property warnings in the CLI now point to `takumi css <name>` and name the nearest supported property when one is known. Rust users can read the same catalog through `takumi-core`'s opt-in `css-catalog` feature.

### Ship generated `CSS.md` support reference in npm packages

`@takumi-rs/core`, `@takumi-rs/wasm`, `takumi-js`, and `@takumi-rs/cli` now ship a compact, generated `CSS.md` that lists every supported CSS property and sums up at-rules, selectors, units, and functions. It is generated from the tables that parse your CSS. Each package's `README.md` and exported style type doc comments (`Declarations`, `StyleRule`, `CssInput`, `NodeMetadata`) link to the reference.

### Warn about CSS that is not supported without blaming its spelling

A real property that Takumi does not draw yet no longer comes with advice about its spelling.

```css
.title {
  writing-mode: vertical-rl;
}
/* Before: ignored the property `writing-mode` …, since takumi does not support it. Check its spelling. */
/* After:  ignored the property `writing-mode` …, since takumi does not support it. */
```

Values that change nothing stay silent, such as `border-image: none`, `zoom: 1`, `background-attachment: scroll`, and `text-rendering: optimizeLegibility`. So does `scrollbar-color`. A missing generic font such as `sans-serif` is not blamed on the name, and a missing monospaced font has a message of its own.

### Large and repeating backgrounds draw only what is visible

Pages with large gradient or blended backgrounds, or with tiny repeating tiles, render faster and use less memory. One wide page went from 8.6 s and 816 MB to 0.44 s and 56 MB. Pixels stay the same.

### Pages with more than 1,024 files render with a warning

The CLI tries up to 1,024 files for a page, skips the rest, and names each in a warning. Before, the whole render failed. A file above 32 MiB, or 256 MiB in total, still ends the render.

### One command for every format, and web pages as input

`takumi <input> -o <output>` renders every format, and the extension of the output picks it. The `image` and `pdf` commands are gone.

- The input can be an `http://` or `https://` address. takumi draws the HTML the server sends and runs no scripts. A local file may fetch public addresses with `--allow-net`.
- A file outside the readable directories is skipped with a warning. It ended the command with exit code 3 before.
- `takumi paint` prints to standard output without `-o`.
- An `.svg` input is as wide as the SVG says and has no margin around it.
- An input such as `.tsx`, `.md`, or `.css` is an error that says what takumi reads. Its text was drawn before.

### Migration

```diff
- takumi image card.html -o card.png
- takumi pdf invoice.html -o invoice.pdf
+ takumi card.html -o card.png
+ takumi invoice.html -o invoice.pdf
```

### Sequence multi-scene films in one HTML file with `data-start` and `data-duration`

Elements carrying `data-start` or `data-duration` now live in layout only during their `[start, end)` window and run a local clock starting at `0` when they enter. Scenes chain automatically in document order when `data-start` is omitted, or reference another element's `id` with an optional offset such as `data-start="intro - 0.5"` for overlaps. Styles, fonts, and persistent untimed layers stay in one HTML document across the CLI (`.mp4`, `.webm`, `.mov`, `.gif`, `.apng`, `.webp`, `--sheet`, `--at`), Node (`@takumi-rs/core`), and Rust. Timed elements are not in the WebAssembly build (`@takumi-rs/wasm`) yet.

```html
<section id="plain" data-duration="3.4">…</section>
<section id="forest" data-start="plain - 0.6" data-duration="4">…</section>
<div class="train"></div>
```

```sh
takumi climb.html -o climb.mp4
```

### Large transparent WebP images take less memory

A lossy WebP with transparency takes less memory and time to decode and scale, most of all when its alpha is stored plainly, as encoders usually do. A page with a large one went from 385 ms and 417 MB to 248 ms and 104 MB. Pixels stay the same.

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
