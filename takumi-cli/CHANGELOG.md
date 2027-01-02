## takumi-cli@0.5.0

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

## takumi-cli@0.4.11

### Clearer hints for relative font paths, uncovered PDF characters, and root paths

A relative path in `fonts` now explains that a string is fetched as a URL.

```js
await render(card, { fonts: ["./fonts/Brand.woff2"] });
// Before: the error of `fetch`
// After: Cannot fetch relative font path "./fonts/Brand.woff2". Pass a full http(s) URL, or read the file and pass its bytes in { data }.
```

`PdfError::UncoveredCharacters` now mentions setting `uncoveredText` to `"placeholder"` or `"blank"`. In `takumi-cli`, a denied path directly under `/` or a drive root now explains that a leading `/` resolves from the filesystem root instead of suggesting `--allow-read /`.

## takumi-cli@0.4.4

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

### Write PDFs to a file or stream in Rust

Use `takumi_pdf::render_to` to send a PDF to any `std::io::Write`. It sends each page as soon as it is finished. The pages look the same, but object numbers and file IDs can change.

### Migration

`render` still returns a `Vec<u8>`. To write to an open file, pass it directly. If you match on every `PdfError` variant, handle `PdfError::Io` for write failures.

```diff
- let bytes = takumi_pdf::render(options)?;
- file.write_all(&bytes)?;
+ takumi_pdf::render_to(options, &mut file)?;
```

### Even dithering behind text

With `dithering: "ordered-bayer"`, the gradient behind an inline element now dithers on the same pixel grid as the rest of the picture, wherever the element sits. Without dithering, such a gradient can differ by one colour step at a few pixels.

### `..` after a symlink names the directory other programs name

In a path such as `link/..`, `takumi` now follows the symlink before it steps up, as Unix does. Windows still steps up by name.

### `--selector` keeps only the element it names

`takumi image --selector` on an inline element with `position: relative` wrote the whole block around it. It now writes the box of the element.

### Long PDFs render faster on machines with more than one core

The native binding and the CLI now compress finished pages on other cores while the next pages are laid out. The file is the same byte for byte. Rust users can turn this on with the new `rayon` feature of `takumi-pdf`.

### The background of `<body>` covers the whole picture

The background of `<html>` now covers the whole image. If `<html>` has no background, Takumi uses the background of `<body>` unless either element has CSS containment. It used to stop at the element's box, so a `<body>` with a margin, rounded corners, or little content left the rest of the image transparent.

In a paged PDF it covers the area inside the margins of every page. A gradient or an image takes its size and position from the box of `<html>` and repeats from there.

Node trees and JSX without `<html>` or `<body>` render as before.

If you draw a scene with `takumi-core` yourself, handle the new `ChunkPart::Canvas`, which paints this background. `BoxPainter::of_canvas` prepares it.

## takumi-cli@0.4.2

### The `--allow-read` hint can be pasted as it is

When a document reads a file outside its directory, the CLI suggests an `--allow-read` or `--root` flag. A directory with a space or another special character in its name is now quoted for your shell.

### Every package ships its license

Each npm package now has a `LICENSE` file with the MIT and Apache 2.0 terms. The packages with a native binary or WebAssembly also list the crates inside, the Geist font and the code ported from other projects, each with its notice. The CLI downloads on GitHub hold the same list, and the crates on crates.io carry both license texts.

## takumi-cli@0.4.0

### A list item's marker stays on the page the item starts on

A list item that continued on another page had its bullet or number beside the first line of its last page. In a long document it could show on the first page and again on the last. It now shows once, beside the first line of the item.

### The Rust crates need Rust 1.101

The minimum was 1.91. Run `rustup update stable` before you upgrade. If you cannot, stay on the Takumi version you use now. The npm packages and the prebuilt CLI binaries need no Rust.

### Make PDF/A, PDF/UA and invoice files from the command line

`takumi pdf` takes `--standard`, `--attach`, `--creation-date` and `--no-tagged`, and reads the title, language and metadata from the document's `<title>`, `<html lang>` and `<meta>` elements.

```sh
takumi pdf invoice.html -o invoice.pdf --standard 3b --creation-date 2026-08-06 \
  --attach "invoice.xml;mimeType=text/xml;description=Invoice 1042;relationship=alternative"
```

### `<hr>`, `hidden`, `<dialog>`, and list `type` draw as in Chrome

HTML and JSX now follow Chrome in these places:

- `<hr>` draws a line. It took up space but drew nothing.
- An element with `hidden` and a `<dialog>` without `open` draw nothing, except `hidden="until-found"`, which draws as before. An open `<dialog>` is a framed box over the content.
- `type` on `<ol>`, `<ul>`, and `<li>` picks the marker, such as `<ol type="a">`.
- `<var>` is italic. In HTML, `<strike>`, `<tt>`, and `<nobr>` have their styles too.

An `<hr>` you styled with only `height` and `background` gains a 1px border on each side, as it has in Chrome. Add `border: 0` to remove it.

### Checkboxes, radio buttons, `<progress>`, and `<meter>` draw

These took up no space and drew nothing. They now draw as Chrome's light theme does, as vector shapes, from HTML and JSX. JSX `defaultChecked` checks the box.

- `checked`, `disabled`, and `accent-color` change a checkbox or radio button. `appearance: none` leaves your own CSS box.
- `<progress>` reads `value` and `max`, and draws an indeterminate bar at its start. `<meter>` also reads `min`, `low`, `high`, and `optimum`.
- `appearance`, `accent-color`, and the `appearance-none`, `appearance-auto`, and `accent-*` utilities are new.
- The content inside `<progress>` and `<meter>` is hidden, as in browsers that support them.
- A translucent stroke, such as a translucent `circle` list marker, keeps its alpha in PDF.

### Render a PDF past the characters no font draws

`takumi pdf --uncovered-text placeholder` draws the font's placeholder glyph, most often an empty box, for a character no font draws, and `blank` leaves its space empty. The default, `error`, still fails the render and names the characters.

```sh
takumi pdf comment.html -o comment.pdf --uncovered-text placeholder
```

### `overflow: auto`, `word-wrap`, and `position: sticky` work

- `overflow: auto` and `scroll` clip like `hidden`. No scrollbar is drawn. They were ignored, so the content spilled out of the box.
- `word-wrap` is read as `overflow-wrap`, the property it was renamed to.
- `position: sticky` keeps the box where it lays out and holds the absolute boxes inside it. `top` and the other offsets do nothing.
- `min-width` and `min-height` accept `min-content`, `max-content`, `fit-content`, and `stretch`, as `width` and `height` do.
- In a table that names a height, a percentage-height box with `overflow: auto` or `scroll` takes its `min-height` while the rows are sized.
- A wrapped inline span with `background-clip: text` no longer paints the glyphs of one line with the background of the next.

The Tailwind classes `overflow-auto`, `overflow-scroll`, and `sticky` work too.

A box with a fixed height and `overflow: auto` now cuts off what does not fit. Set `overflow: visible` to keep it.

## takumi-cli@0.3.0

### `takumi pdf --page` takes every ISO A and B size

CSS names only A3 to A5, B4, and B5, so `--page A1` failed and a poster needed its size in millimetres. `--page` now also takes A0 to A10 and B0 to B10, with `landscape` or `portrait`.

```diff
- takumi pdf poster.html -o poster.pdf --page "594mm 841mm"
+ takumi pdf poster.html -o poster.pdf --page A1
```

## takumi-cli@0.2.0

### `takumi` errors say how to fix more mistakes

- An image too tall for the canvas names the most height the width and `--dpr` allow.
- An HTML file that holds binary data says it is not HTML, where it suggested converting its encoding. A UTF-16 file is named as UTF-16, with an `iconv` command that converts it.
- `--page` and `--margin` values takumi does not read come with examples of the values it does.
- `--selector` names an inline element without a background or border only when one matches, and otherwise says no element matches.

```diff
  $ takumi image tall.html -o tall.png
- error: the image would be 0px tall or over 64 megapixels at the content's height. Pass `--height`.
+ error: the image would be 0px tall or over 64 megapixels at the content's height, which at 1200px wide and `--dpr 1` allows at most 55924px. Pass `--height`.
```

### `takumi paint` keeps the break between wrapped lines

A text that wrapped onto several lines used to print with its lines run together, so `Takumi CLI, tested by an agent` wrapped after `tested` printed as `"Takumi CLI, testedby an agent"`. Each line break now prints as `\n`.

```diff
- text p 8,8 284x82 "Takumi CLI, testedby an agent" Geist 32px #000000
+ text p 8,8 284x82 "Takumi CLI, tested\nby an agent" Geist 32px #000000
```

### `takumi` names standard input, `--font`, and a missing directory in what it prints

`--log info` names standard input for `-`, where it printed the URL of the working directory. A `--font` file that is missing or not a font fails with an error that starts with the flag. An output in a directory that does not exist names that directory.

```diff
  $ cat card.html | takumi image - -o card.png --log info
- [     0.0ms] input: read file:///home/me/site/, 198 bytes
+ [     0.0ms] input: read standard input, 198 bytes

  $ takumi image card.html -o card.png --font nope.ttf
- error: nope.ttf: No such file or directory (os error 2)
+ error: `--font nope.ttf`: No such file or directory (os error 2)

  $ takumi image card.html -o out/card.png
- error: out/card.png: No such file or directory (os error 2)
+ error: out/card.png: the directory out does not exist. Create it before writing there.
```

`takumi image --help` and `takumi pdf --help` also name the tab-separated columns `--list-resources` prints.

### `@media (prefers-color-scheme)` matches, and `takumi --color-scheme dark` renders the dark variant

`prefers-color-scheme` used to match nothing. It now matches `light` by default, and `dark` when the viewport asks for it, so a page that keeps its dark colors in a `prefers-color-scheme: dark` rule renders them.

```sh
takumi image email.html -o email-dark.png --width 600 --color-scheme dark
```

```rust
let viewport = Viewport::new((600, 400)).with_color_scheme(ColorScheme::Dark);
```

- `takumi image` and `takumi paint` take `--color-scheme light` or `dark`.
- In Rust, `Viewport::with_color_scheme` sets it, and `ColorScheme` is in the prelude. `Viewport` gains the `color_scheme` field, so a `Viewport { .. }` literal needs it. `Viewport::new` and its `with_*` methods need no change.
- A rule under `prefers-color-scheme: light` now applies by default, as in a browser.
- `light-dark()` still takes its first color.

### Migration

A `Viewport` struct literal names the new field, unless it copies the rest with `..`:

```diff
  let viewport = Viewport {
    size: (1200, 630).into(),
    font_size: 16.0,
    device_pixel_ratio: 1.0,
    media_target: MediaTarget::Screen,
    unit_reference: None,
+   color_scheme: ColorScheme::Light,
  };
```

### Text fields and `--list-resources` no longer warn of a missing font

A page with a text `<input>` warned that no face is loaded for `Arial`, since the default style of a text field named it, so `--deny-warnings` failed on any page with one. The default style now names `system-ui`, which draws in the same font when no Arial is loaded. `takumi --list-resources` no longer warns that an `@font-face` family is missing either.

```diff
  $ takumi image signup.html -o signup.png --deny-warnings
- warning: no face is loaded for font-family "Arial", so text falls back to the next family that has one. Load the font, or check the name in font-family.
```

### `cargo binstall takumi-cli` installs a prebuilt binary

Each takumi-cli release on GitHub now carries a binary for macOS, Windows, and Linux, each on x64 and arm64, so `cargo binstall` installs takumi in seconds instead of building it. The Linux binary is statically linked and runs on both glibc and musl.

```sh
cargo binstall takumi-cli
```

### `takumi paint` marks a box the canvas cuts off

A node that crosses an edge of the canvas now ends with `cut off at the <side> edge`, or names each edge it crosses. Before, only a node wholly past an edge was marked, as `offscreen`.

```diff
- box div#cta 1100,600 200x60 background #4338ca
+ box div#cta 1100,600 200x60 background #4338ca cut off at the right and bottom edges
```

### `takumi image --help` describes `--selector` and `--color-scheme` as they behave

`--selector` now says it takes a lone class such as `.card`. `--color-scheme` now says `light-dark()` always takes its first color, whatever the scheme.

### `takumi image --selector` renders one element at its own size

`--selector` keeps only the first element it matches and crops the image to that element's box, so a card or a slide renders without the page around it.

```sh
takumi image page.html -o pricing.png --selector .pricing-card
```

- It takes a type, `#id`, and `.class` written together, such as `section.pricing-card`.
- It writes PNG, JPEG, or WebP. An SVG output with `--selector` exits with code `2`.
- No match fails with `no element matches`.
- In Rust, `Bitmap::crop` is now public, and returns `None` for an empty region or one that does not fit the bitmap.

```rust
let bitmap = Bitmap::from_raw(320, 256, vec![0; 320 * 256 * 4]).ok_or("invalid bitmap data")?;
let card = bitmap.crop(40, 120, 280, 136).ok_or("the card lies outside the image")?;
```

## takumi-cli@0.1.0

### The paint tree lists the CSS a render dropped

A declaration or at-rule that takumi drops no longer vanishes without a trace. The paint tree lists each one once, with its property and value as written, why takumi dropped it, and where it was written. The image stays the same.

```ts
const tree = await paint(html, { width: 600, height: 200 });

console.log(tree.ignoredDeclarations);
// [{ property: "writing-mode", value: "vertical-rl", reason: "unknown-property", origin: "style-attribute" }]
```

- `reason` is `unknown-property`, `invalid-value`, or `unknown-at-rule`.
- `origin` is `style-attribute`, `style-sheet`, or `style-object`.
- `takumi paint` prints the list under `ignored`, and its JSON output holds it as `ignoredDeclarations`.
- `needs()` in `@takumi-rs/core`, `@takumi-rs/wasm`, and `takumi-pdf` returns the same list as `ignoredDeclarations`.
- In Rust, `RenderNeeds::ignored_declarations` and `PaintDocument::ignored_declarations` hold the same list, and `StyleSheet::ignored_declarations` holds what one style sheet dropped.

### `takumi completions` writes a shell completion script

`takumi completions <shell>` writes a script that completes takumi's commands, flags, and their values when you press Tab. It supports `bash`, `zsh`, `fish`, `powershell`, and `elvish`. In bash, zsh, and fish, `--root` and `--allow-read` complete only directories.

```sh
mkdir -p ~/.zfunc
takumi completions zsh > ~/.zfunc/_takumi
# Then add `fpath+=~/.zfunc` before `compinit` in ~/.zshrc
```

`takumi completions --help` lists where each shell reads the script.

### The `takumi` command line is on crates.io

`takumi` renders an HTML file to a PNG, JPEG, WebP, SVG, or PDF from the command line. A document reads only the directories you grant, and never the network.

```sh
cargo install --locked takumi-cli
takumi image card.html -o card.png
takumi pdf report.html -o report.pdf
```

### `takumi paint` writes what a render draws, as text or JSON

`takumi paint` prints one line for each box, text, and image of a document, with where it lands and what fills it. A line also says when its node lies off the canvas, has no area, or draws nothing, and the elements that `opacity: 0` hides follow the outline.

```sh
$ takumi paint card.html -o - --width 300 --height 100
canvas 300x100
box html 0,0 300x121
  box body 0,0 300x121
    box div#card 0,0 300x100 background #0f172a clips-overflow
      box h1.title.big 0,0 300x41
        text h1.title.big 0,0 300x41 "Hello" Geist 700 32px #ffffff
      box div.ghost 900,0 20x20 background #ff0000 offscreen past the right edge
not painted
  section opacity: 0
```

- `--detail drawables` adds each thing a node draws.
- `--detail full` adds the paint order as well, and in JSON every glyph.
- `--format json`, or an output that ends in `.json`, writes the paint tree that takumi-paint returns.

### `takumi image` warns of the characters no font draws

`takumi image` used to draw an empty box for a character no loaded font draws, without a word. It now prints a warning that names each one.

```sh
$ takumi image hello.html -o hello.png
warning: no font draws 你 (U+4F60), 好 (U+597D), so each shows as an empty box. Pass a font that does with `--font`, or check the `font-family` of that text.
```

The rest of the command line says more when something is off:

- `--list-resources` lists a file that is not there as `missing`, where it said `blocked`. Scripts that read the status column see the new value.
- `--margin` and `--page` refuse a number without a unit, such as `--margin 5`.
- An error that `--font`, `--root`, or `takumi pdf` fixes now names that flag or command, such as "`takumi image` writes images, but the output ends in `.pdf`. Use `takumi pdf`."

```diff
  $ takumi image page.html --list-resources
- image	blocked	file:///site/gone.png	…
+ image	missing	file:///site/gone.png	…
```

In the `takumi` crate, `uncovered_characters` returns the characters no registered font draws for a render, each once.

```rust
let missing: Vec<char> = takumi::uncovered_characters(options)?;

if !missing.is_empty() {
  eprintln!("no font draws {missing:?}");
}
```

### `takumi pdf` takes a whole HTML file as a header or footer

A `--header` or `--footer` file that opens with a doctype or `<html>` now fills the band with its body's content, as Chromium does with a header template. Before, the file brought its body's margin into the band.

- A page and its header that both write `<img src="logo.png">` for different files now each draw their own image.
- `takumi pdf --pages 1,-` is refused with "`-` names no page. Write a page on at least one side of `-`."
- An empty `url()` in a style sheet loads nothing.
- `takumi image --dpr` with an `.svg` output is an error, since an SVG has no pixels to scale.

In Rust, `FromHtmlOptions::fragment` parses a source as a fragment even when it opens with a doctype or `<html>`, dropping its `html`, `head`, and `body` tags.

```rust
let options = FromHtmlOptions::builder().fragment(true).build();
// The node is the <p> alone
let node = parse_html("<!doctype html><html><body><p>hi</p></body></html>", options)?.node;
```

### `takumi` loads the `@import` rules of a `<style media>` element

The `takumi` command used to drop the `@import` rules of a `<style>` element with a `media` attribute. It now loads them and applies them under that media, as Chrome does.

```html
<style media="print">
  @import "print.css";
</style>
```

- `ParsedHtml::styles` lists each non-empty CSS `<style>` element in the HTML namespace that applies, so not one inside an inline `<svg>`, with its `text` and `media` apart. That is every untitled one, plus the titled ones in the preferred style sheet set.
- `StyleElement::css` returns the text inside the `@media` rule that `ParsedHtml::css` holds.

### `takumi` warns of unsupported properties, and `--deny-warnings` fails on any warning

A declaration whose property takumi does not support, such as a misspelled one, now prints a warning with its line and column. `--deny-warnings` turns any warning into a failure that exits with `1` and writes no output.

```sh
$ takumi image card.html -o card.png --deny-warnings
warning: ignored the property `widht` at line 1, column 7 of its style sheet or `style` attribute, since takumi does not support it. Check its spelling.
error: `--deny-warnings` is set and the command raised 1 warning, so it wrote nothing. Fix each one, or drop the flag to write the output anyway.
```

Properties that cannot change a render, such as `cursor`, raise no warning and show only under `--log debug`.

### `--log` prints what a render did

`--log info` prints a line to standard error for each stage of a render, with the time since the command began.

```sh
$ takumi image card.html -o card.png --log info
[     0.2ms] input: read file:///site/card.html, 198 bytes
[     1.4ms] stylesheet: style sheets loaded: 0
[     3.6ms] resource: images loaded: 0
[     8.2ms] render: rendered 1464 bytes
[     8.2ms] output: writing card.png
```

`--log debug` adds a line for:

- each resource loaded
- each page, and why it ended
- the CSS the parser dropped
- each font family or image the render found missing

### `takumi upgrade` finds a Windows install and keeps a crates.io install on crates.io

On Windows, `takumi upgrade` now recognizes a takumi that `cargo install` put there, and gives you the command to finish the upgrade yourself. A takumi installed from crates.io reinstalls from crates.io, even when Cargo has another default registry.

```sh
$ takumi upgrade --dry-run
# Before
cargo install --locked takumi-cli --root /opt/takumi
# After
cargo install --locked --registry crates-io takumi-cli --root /opt/takumi
```

- On Windows, `takumi upgrade` no longer says takumi was not installed with `cargo install`.
- On Windows, it does not upgrade takumi itself, since Windows cannot replace a running program. It fails with "Windows cannot replace takumi while it runs. Run `cargo install …` in PowerShell once this command exits." Every command it prints there is quoted for PowerShell.
- A printed command leaves out the password in a Git URL, and the user name too unless the URL uses SSH.
