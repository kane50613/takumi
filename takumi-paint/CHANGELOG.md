## takumi-paint@0.12.0

### Large pages with utility classes resolve styles four times as fast

A page whose stylesheet registers many `@property` rules, as Tailwind CSS v4 writes them, no longer copies a custom property whose value stays the same. The style tree of a large page takes 97 ms instead of 388 ms. The output does not change.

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

### Large transparent WebP images take less memory

A lossy WebP with transparency takes less memory and time to decode and scale, most of all when its alpha is stored plainly, as encoders usually do. A page with a large one went from 385 ms and 417 MB to 248 ms and 104 MB. Pixels stay the same.

## takumi-paint@0.11.5

### The first render in a new process starts sooner

The JSX converter loads only when a document uses JSX, and the CommonJS build of `takumi-pdf` no longer starts the ES module loader. The first PDF of a new Node process is ready about 6 ms sooner from CommonJS and 1 ms sooner from an ES module.

## takumi-paint@0.11.4

### Frosted glass and backdrop filters render faster

`filter: blur()` and `backdrop-filter` chains now run faster on both single-threaded and multi-threaded native renders. Upright elements produce byte-identical pixels, while a rotated `backdrop-filter` element samples what is behind it with a difference of at most 1 per channel.

### Read text from each inline fragment

A custom rendering backend reads the text of a run from `TextFragment::text()`, including generated ellipses and hyphens. The byte ranges from `clusters()` are relative to that string instead of the whole paragraph. The stable API in `takumi::prelude` is unchanged.

### Migration

`TextItem::text_range`, `FragmentItems::text()`, and `PaintedInline::text()` are gone.

```diff
-let text = &items.text()[run.text_range.clone()];
+let text = run.text();
```

## takumi-paint@0.11.3

### Unknown style object names log a warning

When a React `style` object contains a property name takumi does not support, such as `bakgroundColor` or `msrgin`, the render now warns once telling you to check its spelling. The `unsupported-css` warning matches the code used for stylesheets. Vendor-prefixed names, inert properties such as `cursor`, and entries set to `""` or `false` stay quiet.

```tsx
await render(<div style={{ bakgroundColor: "red" }} />, { width: 100, height: 50 });

// Before: no warning
// After:  takumi: ignored the property `bakgroundColor` in a `style` object, since takumi does not support it. Check its spelling.
```

### Fonts name the source that could not be read

When a font fails to decode, the error identifies it by name, URL, or byte length. URLs from `fonts` and `fontFromUrl` omit credentials, queries, and fragments. Data URLs are labeled `data URL` with the byte length when available.

```ts
await renderer.registerFont({ name: "MyFont", data: badBytes });

// Before: Error: Unsupported font format
// After:  Error: Unsupported font format (MyFont, 2 bytes)
```

### Faster, lower-memory JPEG photo rendering

Rendering a large JPEG photo onto a smaller card takes less time and much less memory, with identical pixels. On x86-64 Linux, drawing a 5.8 MB detailed 4000×3000 photo at 1200×900 drops from 65 ms to 49 ms (and from 58 ms to 40 ms in WebAssembly at 500×375). Peak heap memory for a 4000×3000 photo drops from 79 MB to 34 MB on one thread and 40 MB across eight threads.

## takumi-paint@0.11.2

### Bytes passed as the document throw an error

A `Buffer` or `Uint8Array` was drawn as its byte values, and an `ArrayBuffer` as `[object ArrayBuffer]`. All three now throw a `TypeError` that says to decode the bytes first.

```ts
const html = await readFile("card.html");

// Before: draws "60100105118…". After: throws a TypeError
await render(html);

// Decode the bytes first
await render(html.toString("utf8"));
```

### Scaled photos render much faster

Scaling large PNG and JPEG photos down to card size takes far less time on both native and WebAssembly. On a 2400x1600 photo scaled to 1200x800, a full native render drops from 24 ms to 16 ms for PNG and from 33 ms to 19 ms for JPEG, and the same render in WebAssembly drops from 35 ms to 23 ms for PNG and from 43 ms to 31 ms for JPEG.

Opaque pixels of the photos we measured stay within 1 of 255 per channel of earlier versions. Edges that are almost transparent can change more in their stored color, and some that came out in a wrong color are right now. Update any stored checksums of rendered images that scale bitmaps.

### Projects with `skipLibCheck: false` type check again

`takumi-paint` and `takumi-js/wasm` under `nodenext` no longer get type errors from the published declarations, and `@takumi-rs/helpers` no longer needs `@types/node`.

## takumi-paint@0.11.0

### Elements that match the same rules share one list of them

Such elements now take less memory. A render holds at most 33,554,432 rules across its different lists. Elements past that keep only their own styles, with a warning.

### Image limits account for the work each filter does

A raster image can now use 4,294,967,296 units of drawing work, twice the previous allowance. Backgrounds and offscreen layers count toward the total. SVG convolution and noise filters count their samples. CSS and SVG blurs count the pixels written at each resolution.

A render that exceeds the allowance returns `TooManyPixels`. The largest output image still has 67,108,864 pixels.

### Warnings for skipped selectors and SVG content

A nested selector that is too large, and SVG content past one of the SVG limits, are still left out. Each now reports a warning.

### The lists in the styles of a document can take 256 MiB

An element whose style differs from its parent's can have its own copy of lists such as `box-shadow`, `filter` or `grid-template-columns`. When the copies of a document take more than 256 MiB, the elements after that are drawn without styles, with a warning.

### A render that needs too much layout work returns an error

Each layout pass and each page may make 10,000 layout calls plus 4,096 for each box. A render that needs more now returns a layout error.

### Long documents warn when drawings reach a limit

Text and SVG drawings share four million paint commands per document. Each use counts, even when the drawing comes from the cache. The renderer skips work that exceeds the limit and reports a warning.

## takumi-paint@0.10.0

### WebAssembly starts faster in Node.js

`takumi-pdf` and `takumi-paint` no longer load Node.js's HTTP client to start their WebAssembly module, and `@takumi-rs/helpers` builds its `Intl.Segmenter` on first use.

### Smaller WebAssembly files

Browsers and edge functions download less:

| Package           | Before, with Brotli | After    |
| ----------------- | ------------------- | -------- |
| `@takumi-rs/wasm` | 1,425 KB            | 1,184 KB |
| `takumi-pdf`      | 1,531 KB            | 1,236 KB |
| `takumi-paint`    | 1,078 KB            | 998 KB   |

### Animated text strokes stop at zero width

When an easing curve overshoots, Takumi now clamps negative `-webkit-text-stroke-width` values to `0px`.

### An empty `src` in an HTML string gives a warning

`<img src="">` in an HTML string used to leave out the image without a word. It now logs the warning a node tree already got: "left out the image of an `<img>`, since its `src` is empty." An `<img>` without a `src` stays silent.

The selector `img[src]` now matches such an image too, as in a browser. Its size does not change.

### CSS rule objects can nest up to 75 levels

The outermost rule counts as the first level. Each rule in `rules` and each keyframe in `steps` counts as one more. Deeper objects now return an error that names the limit.

### The first picture in a Node.js process is ready sooner

Importing a renderer opens fewer files, and a font passed as bytes takes less time in the first render that uses it.

When you pass bytes or a compiled `WebAssembly.Module` to `@takumi-rs/wasm`, `init()` no longer loads Node.js's HTTP client. With either input, you can call `initSync()` while `init()` is pending. Renderers you create after `initSync()` keep working when `init()` finishes.

### Collect warnings from one render with `onWarning`

Pass `onWarning` to a render or `ImageResponse` to receive each warning as a `TakumiWarning` with a code and a message. Concurrent renders each get their own warnings. Omit the callback to keep using `console.warn`.

```ts
import { render, type TakumiWarning } from "takumi-js";

const html = '<div style="colr: red">Hello</div>';

// Before
await render(html);

// After
const warnings: TakumiWarning[] = [];
await render(html, { onWarning: (warning) => warnings.push(warning) });
// warnings[0]?.code is "unsupported-css"
```

### Migration

`RenderOptions::warnings` in the Rust backends holds the warnings of one document. The entry points keep their signatures. Clones of a `Warnings` share one list, so keep one before the render takes the options.

```rust
let warnings = options.document.warnings.clone();
let pdf = takumi_pdf::render(options)?;
for warning in warnings.take() {
  eprintln!("{warning}");
}
```

`render_animation`, `write_animation` and `parse_html` take a list as their last argument. A standalone `BoxStyle` owns a fresh list. Call `context.resources.warnings().take()` to read it or pass an existing list with `.warnings(warnings.clone())`.

For an animated image, replace `frame_at_time_covering(time, width, height, scaling)` with `sample(time, width, height, scaling, None, warnings).0`. The second tuple item gives the time of the next frame.

### WebAssembly renderers stop after a trap

If a WebAssembly call traps, the first call reports the original error. Later calls on that instance explain how to start again. Reload the page to load the module again. On Cloudflare Workers, the module loads again when the platform starts a new isolate. A new renderer in the same module still shares the failed instance.

Ordinary errors, such as an invalid font, leave the renderer ready for the next call.

### Use the same JSX and font options for PDF and paint

Pass a promise for your font list directly to `fonts`. The `jsx` option also applies to PDF headers, footers, and page overrides. Pass `signal` to cancel `paint()` or `measure()` even after preparing a document. To download images from `graphemeImages` or `loadFallbacks`, use `prepare()`.

```ts
// Before
await render(invoice, { fonts: await fonts });

// After
const options = { fonts, jsx: { tailwindClassesProperty: "classes" } };
await render(invoice, options);
await paint(invoice, options);
```

### Warn when no font provides `monospace`

Takumi warns when a font stack you wrote reaches `monospace` and no font provides it. A direct `@takumi-rs/core` or `@takumi-rs/wasm` render checks this only with `loadFallbacks` or `loadFallbackFonts`. Rust callers read the missing families from `RenderNeeds::unresolved_families`. The default style of elements such as `<code>` and `<pre>` does not warn. It also stops warning about missing named families after the first available family. For example, `'Geist Mono', Courier, monospace` produces no warnings when Geist Mono is available. Assign the keyword to a fixed-width font to clear the warning. Registering a font again with `generic` now assigns it too.

```ts
// Before
const fonts = [{ data }];

// After
const fonts = [{ data, generic: "monospace" }];
```

### A refused redirect is reported under the URL you asked for

When `allowUrl` refuses a redirect, or a redirect leads to an address that cannot be fetched, the error now names the URL the render asked for. Renders that wait for the same download share that error.

### WebAssembly renderers keep a smaller cache by default

The default `cache.maxBytes` drops from 128 MiB to 32 MiB per WebAssembly renderer. This leaves more memory for drawing on workers with limited memory. If you reuse many large images or fonts, the renderer may have to load them again sooner. Native renderers still default to 128 MiB. Your own `cache.maxBytes` setting still takes precedence.

### A deeply nested `calc()` no longer overrides a valid width

If a `calc()` expression without variables nests more than 75 levels deep, Takumi ignores the declaration and lists it in `ignoredDeclarations`. For example, a preceding `width: 10px` now stays at 10px instead of reverting to `auto`.

### Renderers keep fewer copies of one-off documents

When you render different documents from HTML or JSON strings in succession, the renderer now releases each parsed tree after drawing it. Preparing a document first still lets the next render use that tree. If you draw the same document repeatedly, the renderer keeps its parsed tree for reuse.

### Keep text and links on the right PDF page

A page break in a table could repeat text and its link on the next page. A floated `<input>` inside a block nested in an inline element could also lose its value at a page break. Both now appear once on the page where they belong.

An ellipsis now uses the line’s text style, even when the first inline box is hidden. In `takumi-paint`, a hyphen added at a line break has no `cluster` because it has no character in the run’s source text.

### Migration

In `takumi-core`, replace the deprecated SVG aliases with the types shared by SVG and CSS.

```diff
- use takumi_core::resources::image::{SvgLineCap, SvgLineJoin, SvgSpreadMethod};
+ use takumi_core::style::{LineCap, LineJoin};
+ use takumi_core::paint::SpreadMethod;
```

### A lower limit for nested tables in WebAssembly

In WebAssembly, tables nested more than about 64 levels now return the "too deep" error, and other boxes keep the limit of 192 levels. Native renders use a stack of 16 MiB (`RENDER_STACK_SIZE`), and in Node.js a render returns an error when its render workers cannot start.

### JSX sends less data for repeated elements

When the bindings send a node tree as JSON, each built-in preset travels as its tag name. A table with hundreds of cells sends `"td"` for each cell instead of repeating the same declarations. `fromJsx` still returns the declarations, and custom presets keep their values.

### Font downloads take only the documented `images` options

Fonts and `@font-face` files download with the `fetch`, `timeout`, `maxBytes` and `allowUrl` of `images`. Other properties of that object stay out of the font request.

### Set image decode limits per renderer

Set `imageLimits` on a `Renderer`, `PdfRenderer`, or `Painter` to skip large images, shorten animations, or accept panoramas wider than 8,192 pixels. Single-frame GIFs follow the same limits as still PNGs and JPEGs. Rust callers can pass `ImageLimits` to `CacheOptions::builder().image_limits(...)`.

```ts
// Before
const renderer = new Renderer();

// After
const renderer = new Renderer({
  imageLimits: { maxDimension: 12000, maxPixels: 24_000_000, maxAnimationFrames: 30 },
});
```

### The background of `<body>` covers the whole picture

The background of `<html>` now covers the whole image. If `<html>` has no background, Takumi uses the background of `<body>` unless either element has CSS containment. It used to stop at the element's box, so a `<body>` with a margin, rounded corners, or little content left the rest of the image transparent.

In a paged PDF it covers the area inside the margins of every page. A gradient or an image takes its size and position from the box of `<html>` and repeats from there.

Node trees and JSX without `<html>` or `<body>` render as before.

If you draw a scene with `takumi-core` yourself, handle the new `ChunkPart::Canvas`, which paints this background. `BoxPainter::of_canvas` prepares it.

### Fonts with `cache: "none"` leave every renderer

A document can be prepared by one renderer and rendered by another. A font with `cache: "none"` stayed in the renderer that prepared it. Now both let it go once the render settles, and the next render that lists the font loads it with its own loader. A document that nobody renders lets its fonts go when it is garbage collected.

## takumi-paint@0.9.3

### Keep Next.js routes small

A Node.js route that imports `takumi-pdf/next` no longer packs the whole project when Next.js builds it with Turbopack. Such a route could pass the size limit of the host and fail to deploy.

## takumi-paint@0.9.2

### Every package ships its license

Each npm package now has a `LICENSE` file with the MIT and Apache 2.0 terms. The packages with a native binary or WebAssembly also list the crates inside, the Geist font and the code ported from other projects, each with its notice. The CLI downloads on GitHub hold the same list, and the crates on crates.io carry both license texts.

### Smaller WebAssembly files

The WASM files of `takumi-pdf` and `takumi-paint` are smaller. The output is unchanged.

### Renders with bitmaps read the styles once

A render given or fetching PNG, JPEG, WebP or GIF images resolved the styles a second time, and WASM copied every image for it. Only SVG images need that now.

The first render also loads the renderer and runs your components at the same time.

### `RenderNeeds` lists the font files

The type now has `fontFiles` and `loadedFontFiles`, which the value already had.

### An option with a wrong name is reported

`takumi-pdf` and `takumi-paint` now print a warning for an option they do not have, and suggest one whose name is close. The option is still ignored.

```ts
await render(html, { heder: "Draft" });

// Before
// Nothing was printed, and the PDF had no header.

// After
// takumi: ignored the option `heder`, since `render` has no option of that name. Did you mean `header`?
```

## takumi-paint@0.9.1

### `tabular-nums` works with the built-in font

Columns of numbers now line up without loading a font. The built-in Geist had lost its tabular digits when it was cut down to Latin, so `font-variant-numeric: tabular-nums` changed nothing.

## takumi-paint@0.9.0

### A text run's `lineHeight` reports the `line-height` you set

A run's `lineHeight` now gives the line height its box uses, so an exporter that rebuilds text boxes spaces lines as the layout did. Before, it gave the font's ascent plus descent, whatever `line-height` said.

```tsx
const tree = await paint(<h1 style={{ fontSize: 64, lineHeight: 1.2 }}>Title</h1>, { width: 800 });
// Before: run.lineHeight === 83, Geist's ascent plus descent at 64px
// After: run.lineHeight === 76.796875, 64px × 1.2
```

### Smaller WebAssembly downloads for image, PDF, and paint rendering

The WebAssembly packages now use JavaScript's `String` methods and `Intl.Segmenter` for `text-transform`, `line-break: anywhere`, justification, and grapheme images. If your runtime uses older Unicode data than Takumi, case conversion and word or grapheme boundaries may differ for newer characters.

### `<hr>`, `hidden`, `<dialog>`, and list `type` draw as in Chrome

HTML and JSX now follow Chrome in these places:

- `<hr>` draws a line. It took up space but drew nothing.
- An element with `hidden` and a `<dialog>` without `open` draw nothing, except `hidden="until-found"`, which draws as before. An open `<dialog>` is a framed box over the content.
- `type` on `<ol>`, `<ul>`, and `<li>` picks the marker, such as `<ol type="a">`.
- `<var>` is italic. In HTML, `<strike>`, `<tt>`, and `<nobr>` have their styles too.

An `<hr>` you styled with only `height` and `background` gains a 1px border on each side, as it has in Chrome. Add `border: 0` to remove it.

### `prepare()` in `takumi-pdf` and `takumi-paint` takes `loadFallbacks`

TypeScript now accepts `loadFallbacks` in the options of `prepare()`. It already worked at runtime, so you can draw emoji as images without a color font.

```ts
import { defaultFallbacks, prepare, render } from "takumi-pdf";

const pdf = await render(await prepare("<p>Launch 🚀</p>", { loadFallbacks: defaultFallbacks() }));
```

### Checkboxes, radio buttons, `<progress>`, and `<meter>` draw

These took up no space and drew nothing. They now draw as Chrome's light theme does, as vector shapes, from HTML and JSX. JSX `defaultChecked` checks the box.

- `checked`, `disabled`, and `accent-color` change a checkbox or radio button. `appearance: none` leaves your own CSS box.
- `<progress>` reads `value` and `max`, and draws an indeterminate bar at its start. `<meter>` also reads `min`, `low`, `high`, and `optimum`.
- `appearance`, `accent-color`, and the `appearance-none`, `appearance-auto`, and `accent-*` utilities are new.
- The content inside `<progress>` and `<meter>` is hidden, as in browsers that support them.
- A translucent stroke, such as a translucent `circle` list marker, keeps its alpha in PDF.

### `overflow: auto`, `word-wrap`, and `position: sticky` work

- `overflow: auto` and `scroll` clip like `hidden`. No scrollbar is drawn. They were ignored, so the content spilled out of the box.
- `word-wrap` is read as `overflow-wrap`, the property it was renamed to.
- `position: sticky` keeps the box where it lays out and holds the absolute boxes inside it. `top` and the other offsets do nothing.
- `min-width` and `min-height` accept `min-content`, `max-content`, `fit-content`, and `stretch`, as `width` and `height` do.
- In a table that names a height, a percentage-height box with `overflow: auto` or `scroll` takes its `min-height` while the rows are sized.
- A wrapped inline span with `background-clip: text` no longer paints the glyphs of one line with the background of the next.

The Tailwind classes `overflow-auto`, `overflow-scroll`, and `sticky` work too.

A box with a fixed height and `overflow: auto` now cuts off what does not fit. Set `overflow: visible` to keep it.

## takumi-paint@0.8.2

### Fractional sizes and times render instead of throwing

`width`, `height`, `timeMs`, `fps`, and a scene's `durationMs` now round a fractional number to the nearest integer, so a size computed as `width * devicePixelRatio` renders. A `quality` above 100 renders at 100. A value that cannot fit, such as a negative `width`, throws an error that names the option.

```ts
await render(node, { width: 333.5, height: 175.2, timeMs: 33.33 });
// Before: throws "invalid type: floating point `333.5`, expected u32"
// After: renders 334 by 175 pixels at 33 ms

await render(node, { width: -1, height: 8 });
// Before: throws "invalid value: integer `-1`, expected u32"
// After: throws "`width` must be a number from 0 to 4294967295, got -1"
```

## takumi-paint@0.8.1

### An image that cannot be decoded no longer fails the render

When an image's bytes are not an image takumi can decode, such as an HTML error page a server sends with status 200, the render now leaves that image out and warns instead of rejecting. This holds whatever `images.throwOnError` says, as a browser draws a broken image and still renders the page.

```ts
// Before: rejects with "An error occurred while decoding the image data: the image format is not supported"
// After: renders without the image, and warns "Failed to decode the image https://example.com/a.png, so it is left out: …"
await render(<img src="https://example.com/a.png" />, { images: { fetch } });
```

## takumi-paint@0.8.0

### Render dark mode with the `colorScheme` option

`render()`, `renderSvg()`, `measure()`, `renderAnimation()`, and `paint()` take a `colorScheme` option, `"light"` by default or `"dark"`. Under `"dark"`, `@media (prefers-color-scheme: dark)` matches, and `light-dark()` takes its second colour on elements whose `color-scheme` lists `dark`, as the CLI's `--color-scheme dark` already did.

```ts
const card = await render(page, { width: 1200, height: 630, colorScheme: "dark" });
```

### One `loadFallbacks` hook loads fonts and images for text no font draws

`loadFallbacks` replaces `loadFallbackFonts`. A render calls it once with the graphemes no loaded font draws, each marked `emoji` or `text`, and it returns fonts to load and images to draw in their place:

```tsx
await render(<div>Ship it 🚀 出貨</div>, {
  loadFallbacks: async (fallbacks) => {
    const text = fallbacks
      .filter(({ type }) => type === "text")
      .map(({ grapheme }) => grapheme)
      .join("");
    const fonts = await googleFonts({ families: ["Noto Sans TC"], text });

    return [
      ...fonts.map((font) => ({ type: "font", font })),
      ...fallbacks
        .filter(({ type }) => type === "emoji")
        .map(({ grapheme }) => ({
          type: "image",
          grapheme,
          src: `https://example.com/emoji/${grapheme}.svg`,
        })),
    ];
  },
});
```

- `defaultFallbacks({ emoji })` returns the hook that draws each emoji as an image from an emoji set. `takumi-js` builds its `emoji` option on it, so a `loadFallbacks` of your own replaces the emoji images unless it calls `defaultFallbacks()` too.
- A renderer from `@takumi-rs/core`, `@takumi-rs/wasm`, `takumi-pdf`, or `takumi-paint` draws emoji as images when its `prepare()` takes `loadFallbacks: defaultFallbacks()`.
- The missing-character warning now points to `loadFallbacks`.
- In Rust, `RenderNeeds::fallbacks` lists each grapheme no font draws as a `Fallback`, `Emoji` or `Text`.

`loadFallbackFonts` still works and is deprecated.

### Migration

```diff
- loadFallbackFonts: (characters) => googleFonts({ families: ["Noto Sans JP"], text: characters.join("") }),
+ loadFallbacks: async (fallbacks) => {
+   const text = fallbacks
+     .filter(({ type }) => type === "text")
+     .map(({ grapheme }) => grapheme)
+     .join("");
+
+   return (await googleFonts({ families: ["Noto Sans JP"], text })).map((font) => ({ type: "font", font }));
+ },
```

### Nitro, Webpack, and Web Worker builds load takumi without extra setup

Nitro's `node-server` and `bun` presets now use the native backend instead of inlining the wasm as base64, and the browser and Vite entries of `takumi-pdf` and `takumi-paint` no longer use top-level `await`, so they load in classic Web Workers and pass Vite's `optimizeDeps`.

- `takumi-js` picks the native backend before `unwasm` on Node and Bun. WebContainer still falls back to wasm at runtime, and edge runtimes such as `edge-light` and `workerd` still pick wasm.
- The browser and Vite entries of `takumi-pdf` and `takumi-paint` start loading the wasm on import and wait for it on the first call that needs it.
- The Bun entries of `takumi-pdf`, `takumi-paint`, and `@takumi-rs/wasm` read the wasm synchronously.
- Webpack builds for the browser bundle `takumi-pdf`, `takumi-paint`, and `@takumi-rs/wasm` without a Vite-only `?url` import that Webpack cannot resolve.

### `graphemeImages` draws a grapheme as an image of your own

The new `graphemeImages` option maps a grapheme to the image drawn in its place, whatever the fonts draw. It takes the same shape as satori's option of that name, so satori code carries over. The `src` can be a URL, a `data:` URI, or SVG markup.

```tsx
await render(<div>Ship it 🚀</div>, {
  graphemeImages: { "🚀": "https://example.com/rocket.svg" },
});
```

The image draws one em tall and keeps its aspect ratio, with 0.1em of space before it, 0.05em after it, and its bottom 0.1em below the baseline. Shadows and `background-clip: text` take its alpha. In PDF, an SVG image casts no blurred `text-shadow`.

In Rust, the option builders take `grapheme_images`, a `GraphemeImages` collected from `(grapheme, src)` pairs.

## takumi-paint@0.7.3

### takumi-pdf and takumi-paint run under `nitro dev` and in Nuxt builds without config

Two setups no longer fail:

- `nitro dev` used to fail with `Cannot find module .../pkg/takumi_pdf_wasm_bg.js`.
- A Nuxt production server used to fail with `ERR_MODULE_NOT_FOUND` for `bundlers/node.mjs`.

Remove the workaround if you added one. Both still work if you keep them.

```diff
 // nitro.config.ts
 export default defineConfig({
-  noExternals: ["takumi-pdf"],
 });

 // nuxt.config.ts
 export default defineNuxtConfig({
-  nitro: {
-    externals: { traceInclude: ["node_modules/takumi-pdf/bundlers/node.mjs"] },
-  },
 });
```

## takumi-paint@0.7.0

### Reuse downloaded bytes across renders, and load Google Fonts for known text

Renderers now keep the images, `@font-face` files, and font URLs they download in a 32 MiB store keyed by URL, so a later render skips the download. A render that passes its own `fetch` skips the store, since that `fetch` may send credentials.

```ts
import { googleFonts } from "takumi-js/helpers";

const fonts = googleFonts({ families: ["Noto Sans JP"], text: "東京の夜景" });
```

- `googleFonts` takes `text` to load one file holding just those characters.
- A font in a render's `fonts` list takes `cache: "none"`, which drops the font once the render settles. `googleFonts` sets it on every subset through `cacheMode: "none"`.
- Under the default `"auto"`, a `googleFonts` subset loaded for `text` drops once its render settles too, since another render rarely asks for the same characters. Range subsets and other fonts stay as before.
- `CacheMode` names the `"auto" | "none"` policy that images and fonts share. `ImageCacheMode` stays as a deprecated alias.

### Migration

`images.fetchCache` is deprecated, since renders keep their downloads without it.

```diff
- await renderer.render(node, { images: { fetchCache } });
+ await renderer.render(node);
```

### `unregisterFont` leaves the built-in Geist in place

`unregisterFont` now removes only the fonts you registered. Before, unregistering `Geist` also removed the built-in Geist, so text that no registered font covered drew nothing.

```ts
// @takumi-rs/core and @takumi-rs/wasm. Use `new Painter()` in takumi-paint and `new PdfRenderer()` in takumi-pdf.
const renderer = new Renderer();

// Before: true, and the built-in Geist is gone
// After: false, since no registered font is named Geist
renderer.unregisterFont({ name: "Geist" });
```

### See what a renderer's cache holds

`Renderer`, `PdfRenderer`, and `Painter` have `cacheStats()`, which reports the bytes the pool holds and how lookups of each kind went.

```ts
const { memory, images } = renderer.cacheStats();
console.log(memory.current, memory.high);
console.log(images.hits, images.misses, images.evictions);
```

`takumi-js` exports `cacheStats` for the renderer that `render` and the other functions share. It returns `undefined` until the first render creates that renderer. In Rust, `Cache::stats` does the same for a `Cache`.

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

### Download fonts listed as URLs with the render's fetch options

A URL string in a render's `fonts` list now downloads with the `fetch`, `allowUrl`, `timeout`, `maxBytes`, and `signal` the render's images use, so `allowUrl` refuses it too.

```tsx
await render(<div>Hello</div>, {
  width: 1200,
  height: 630,
  fonts: ["https://fonts.example.com/Brand.woff2"],
  images: { allowUrl: (url) => url.startsWith("https://cdn.example.com/") },
});
// Before: downloads the font
// After: rejects with "URL blocked by allowUrl policy: https://fonts.example.com/Brand.woff2"
```

### A style value Takumi cannot read is ignored instead of failing the render

A node's `style` object now drops a declaration whose value is invalid, such as a negative `height`, and renders the rest, as a browser does with a `style` attribute. Where a render used to reject, `console.warn` now prints the same message after `takumi: ignoring`, and in Rust the message is a `log` warning under the `takumi::style` target.

### Every renderer takes its cache size in one `cache` option

`Renderer`, `PdfRenderer`, and `Painter` take a `cache` option. Its `maxBytes`, 128 MiB by default, is one pool for everything a renderer reuses. Setting `images`, `glyphs`, or `fonts` to `"none"` keeps none of that kind. The options apply when the renderer is created.

```ts
const renderer = new Renderer({
  cache: {
    maxBytes: 256 * 1024 * 1024,
    glyphs: "none",
  },
});
```

### Migration

`cacheMaxBytes`, `fontCacheMaxBytes`, and `FontCacheOptions` are deprecated. In `@takumi-rs/core` and `@takumi-rs/wasm`, `setGlyphCacheMaxBytes` is deprecated, and only `0` still changes anything.

```diff
- setGlyphCacheMaxBytes(0);
- const renderer = new Renderer({ cacheMaxBytes: 64 * 1024 * 1024 });
+ const renderer = new Renderer({ cache: { maxBytes: 64 * 1024 * 1024, glyphs: "none" } });

  // types
- let options: FontCacheOptions;
+ let options: RendererOptions;
```

### Renders warn about what they could not draw, and load fonts for missing characters

A render now warns when it goes without a character's glyph, a font family, an optional font, or an image under `images.throwOnError: false`. Each warning prints through `console.warn` as `takumi: <message>`, the same form as the warnings for unsupported CSS, every time a render raises it. To collect the warnings somewhere else, wrap `console.warn`.

```txt
takumi: No font draws "世界". Add a font that covers them to `fonts`, or return one from `loadFallbackFonts`.
```

- `prepare()` prints the warnings it finds, and a later render of the prepared source warns only about a font that fails when it loads again.
- A `render()` without `prepare()` checks glyphs and families only when it passes `loadFallbackFonts`.
- `loadFallbackFonts(characters)` runs once when characters have no font, and the fonts it returns load with the render.
- In Rust, `RenderNeeds` has `missing_characters` and `unresolved_families`, and is now `#[non_exhaustive]`.

### takumi-pdf and takumi-paint read their WebAssembly in Vite dev SSR from a package inside the root

With `ssr.noExternal`, the Vite dev server serves the WebAssembly binary from the package's own `pkg/` folder, and the first server render failed with `Unable to locate Takumi WASM asset for SSR`. The loaders now look there too, as `@takumi-rs/wasm` already does.

### A font one render lists no longer changes another render

Each render now draws with the fonts its own `fonts` list names and the fonts `registerFont` registered. Before, a renderer kept using the fonts earlier renders had listed, so the same request could come out differently.

```ts
await renderer.render(html, { fonts: [brandRegular] });
await renderer.render(html, { fonts: [brandBold] });
await renderer.render(html, { fonts: [brandRegular] });
// Before: the third render draws Brand with the bold face the second one listed
// After: the third render matches the first
```

A family that only another render listed now falls back to the next family. List the font in this render, or register it with `registerFont`.

The options types of `@takumi-rs/core` and `@takumi-rs/wasm` no longer list `failedFontFiles`, a field only the renderer itself sets.

### Evict fonts one file at a time from the renderer's cache

Font files that renders load now share the renderer's `maxBytes` pool and leave it one file at a time, least recently used first. A family that keeps gaining files, such as one Google Fonts `text=` subset per title, now stays within `maxBytes`. A render keeps the fonts it uses until it finishes, and fonts from `registerFont` still stay. With `cache.fonts` set to `"none"`, each file goes as soon as the last render using it finishes.

```ts
const renderer = new Renderer({ cache: { fonts: "none" } });
```

`fontCacheMaxBytes` no longer bounds the fonts apart. A value of `0` still keeps none, as `"none"` does.

Among equally matching faces of one family, the one listed last now wins every time.

### Render without a font that fails to load when the font is optional

A font in a render's `fonts` list takes `optional: true`. When an optional font fails to download, `allowUrl` refuses it, or its bytes do not decode, the render goes on without it instead of rejecting.

```tsx
await render(<div style={{ fontFamily: "Brand, Inter" }}>Hello</div>, {
  width: 1200,
  height: 630,
  fonts: [
    fontFromUrl("https://example.com/Inter.woff2"),
    fontFromUrl("https://cdn.example.com/Brand.woff2", { optional: true }),
  ],
});
```

## takumi-paint@0.6.0

### `PaintTree.free()` releases a tree's font files and glyph outlines

A paint tree keeps its font files and glyph outlines in WebAssembly memory until garbage collection releases them, which can take a while after many paints. `tree.free()`, or a `using` declaration, releases them right away. Calling it again does nothing, and the painter and other trees stay usable. Reading the files of a freed tree throws `The paint tree was freed`.

### A `unicodeRange` subset without a glyph falls back to the next family again

A font in `fonts` whose `unicodeRange` claims a character it has no glyph for now hands that character on to the next family in the stack, as a browser does and as 0.18 did. Before, the render left the next family's subset unloaded. The PDF render then failed with "No registered font covers". That error now reads "No font the text can use draws", and suggests checking each font's `unicodeRange` and the `font-family` stack, because a registered font can have the glyph and still be out of reach.

### A `using` block frees a renderer

`Renderer`, `PdfRenderer` and `Painter` implement `Symbol.dispose`, so `using renderer = new Renderer()` frees the renderer's WebAssembly memory when the block ends, as calling `free()` does.

### `prepare` downloads the fonts `@font-face` rules load

An `@font-face` rule in `css` or a `<style>` element now loads its font in `prepare`, `render`, and `ImageResponse`. A `src` that fails to download falls back to the next one.

## takumi-paint@0.5.0

### `PdfRenderer` and `Painter` prepare a document too

`PdfRenderer.prepare` and `Painter.prepare`, and the shared `prepare` each package exports, fetch the images a document draws and load the font subsets its text uses, a PDF's header, footer, and page bands included. `render`, `measure`, and `paint` take the prepared document, a PDF with only file options such as `metadata` and `pdfa`.

### Render on Nitro's `bun` preset instead of failing

Nitro's `bun` preset used to answer every request with a 500 and `ENOENT ... _libs/@takumi-rs/[object WebAssembly.Module]`. The WASM packages now load their binary through unwasm there, as they do on other Nitro presets.

### Parse HTML strings in Rust in every renderer

`takumi-paint` and `takumi-pdf` take HTML strings as `@takumi-rs/core` and `@takumi-rs/wasm` do, and `takumi-pdf` takes them for header and footer bands too. A `renderAnimation` scene can be an HTML string, its `<style>` rules applying to the animation. With `emoji: "from-font"`, `takumi-js` hands HTML to the renderer instead of parsing it in JavaScript.

### Font subsets load as a browser loads them

When `fonts` holds `unicodeRange` subsets, as `googleFonts` returns, a render now loads only the subsets that font matching reaches for each character, through that text's own font stack, weight, and style. With `font-family: Inter, "Noto Sans JP"`, Latin text no longer loads Noto Sans JP's Latin subset, and a bold subset loads only when bold text uses it.

The text comes from the styled tree, so a subset needed only by a stylesheet's generated content, a list marker, `text-transform`, the `text` elements of an SVG image, or a `takumi-pdf` page counter now loads. `collectCodepoints`, `LIST_MARKER_CHARACTERS`, and `subsetFonts` are deprecated.

### `takumi-pdf` and `takumi-paint` drop their deprecated options

`takumi-pdf` no longer takes `stylesheets`. Pass CSS through `css`, which takes one string or a list. The `subsetOf` and `subsetRank` font fields are gone from both packages. Register each subset under its family `name` with its `unicodeRange`.

## takumi-paint@0.4.4

### Faster renderer initialization

Renderers now load the bundled variable Geist font without decompressing WOFF2 or copying its bytes. Custom WOFF2 fonts remain supported.

## takumi-paint@0.4.0

### Bound render fonts with `fontCacheMaxBytes`

Past this cap in decoded font bytes, a renderer releases the least recently used fonts that renders' `fonts` lists loaded, and a later render loads them again. Fonts from `registerFont` stay, and a running render keeps the fonts it started with. The wasm `Renderer` now passes its options, such as `cacheMaxBytes`, to the native renderer.

### Release fonts a renderer no longer needs

`unregisterFont({ name })` removes a family with all its `unicodeRange` subsets, and `clearFonts()` goes back to the bundled fallback font. A later render that lists a released font registers it again. In Rust, use `Fonts::unregister_family`.

## takumi-paint@0.3.0

### Read a run's outlines one glyph at a time

`TextRun.outline()` is now `outlines()`, which returns each glyph's outline as SVG path data in the order of `glyphs`, with `null` for a glyph the run's color does not fill. A renderer can draw, animate, or hit-test each letter on its own. Replace `run.outline()` with `run.outlines().join("")`. In Rust, `PaintTree::run_outline` is now `run_outlines`.

### Map each glyph of a paint tree back to its text

A `Glyph` now has `cluster`: where its cluster starts in the run's `text`, in UTF-16 code units. Glyphs of one cluster share it, so a renderer can split a run into words or animate it a letter at a time without guessing from glyph positions.

### Write a paint tree to JSON

`JSON.stringify(tree)` now writes a versioned `SerializedPaintTree`: the tree's nodes, steps, and effects by index, and every glyph's outline. A tree painted on a server can be handed to a browser or a worker as plain data. Font files are left out.

## takumi-paint@0.2.0

### Register font subsets with `unicodeRange`

A font now takes `unicodeRange`, the codepoint ranges its `@font-face` declares. It serves only those codepoints, as in Chrome, so each subset of a family registers under the same `name`:

```ts
const fonts = [
  { name: "Inter", data: latin, unicodeRange: [[0x0000, 0x00ff]] },
  { name: "Inter", data: cyrillic, unicodeRange: [[0x0400, 0x045f]] },
];
```

`googleFonts` returns its subsets this way. `subsetOf` and `subsetRank` are deprecated: `subsetOf` now only sets the family name, and `subsetRank` does nothing. In Rust, use `FontResource::unicode_range`.

## takumi-paint@0.1.1

### Write glyph outlines only when a run asks for them

`paint()` no longer writes every run's outline up front. `run.outline()` builds it when called. A 2,000-section document paints 3 times faster in about a third of the memory.

In Rust, `TextRun::outline` is replaced by `PaintTree::run_outline(node, run)`.

### Keep less memory for each painted tree

A painted tree no longer keeps a second copy of itself in WebAssembly memory. Keeping several large trees at once takes about a third less memory.

## takumi-paint@0.1.0

### Get what to draw from JSX, HTML, or a node tree

`paint()` lays out the input and returns a `PaintTree` instead of pixels. `nodes` lists each box, text run and image with its CSS resolved. `steps` lists what to draw, in paint order.
