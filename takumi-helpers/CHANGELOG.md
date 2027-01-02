## @takumi-rs/helpers@2.28.0

### `defaultStyles` is deprecated, use a style sheet

The `defaultStyles` option of `jsx` and `fromJsx()` and the exported `defaultStylePresets` still work and go away in v3. Your own CSS wins over the browser defaults of an element, so a rule does the same.

### Migration

An entry replaced all defaults of an element. A rule changes only what it names. In the `base` layer, `tw` classes still win.

```diff
- await render(<Card />, {
-   jsx: {
-     defaultStyles: { ...defaultStylePresets, h1: { ...defaultStylePresets.h1, margin: 0 } },
-   },
- });
+ await render(<Card />, { css: "@layer base { h1 { margin: 0 } }" });
```

In place of `defaultStyles: false`, reset what you need, such as `@layer base { h1, h2, p, ul { margin: 0; padding: 0 } }`.

### Ship generated `CSS.md` support reference in npm packages

`@takumi-rs/core`, `@takumi-rs/wasm`, `takumi-js`, and `@takumi-rs/cli` now ship a compact, generated `CSS.md` that lists every supported CSS property and sums up at-rules, selectors, units, and functions. It is generated from the tables that parse your CSS. Each package's `README.md` and exported style type doc comments (`Declarations`, `StyleRule`, `CssInput`, `NodeMetadata`) link to the reference.

## @takumi-rs/helpers@2.27.0

### The first render in a new process starts sooner

The JSX converter loads only when a document uses JSX, and the CommonJS build of `takumi-pdf` no longer starts the ES module loader. The first PDF of a new Node process is ready about 6 ms sooner from CommonJS and 1 ms sooner from an ES module.

### Clearer hints for relative font paths, uncovered PDF characters, and root paths

A relative path in `fonts` now explains that a string is fetched as a URL.

```js
await render(card, { fonts: ["./fonts/Brand.woff2"] });
// Before: the error of `fetch`
// After: Cannot fetch relative font path "./fonts/Brand.woff2". Pass a full http(s) URL, or read the file and pass its bytes in { data }.
```

`PdfError::UncoveredCharacters` now mentions setting `uncoveredText` to `"placeholder"` or `"blank"`. In `takumi-cli`, a denied path directly under `/` or a drive root now explains that a leading `/` resolves from the filesystem root instead of suggesting `--allow-read /`.

## @takumi-rs/helpers@2.26.3

### Fonts name the source that could not be read

When a font fails to decode, the error identifies it by name, URL, or byte length. URLs from `fonts` and `fontFromUrl` omit credentials, queries, and fragments. Data URLs are labeled `data URL` with the byte length when available.

```ts
await renderer.registerFont({ name: "MyFont", data: badBytes });

// Before: Error: Unsupported font format
// After:  Error: Unsupported font format (MyFont, 2 bytes)
```

## @takumi-rs/helpers@2.26.2

### Projects with `skipLibCheck: false` type check again

`takumi-paint` and `takumi-js/wasm` under `nodenext` no longer get type errors from the published declarations, and `@takumi-rs/helpers` no longer needs `@types/node`.

## @takumi-rs/helpers@2.26.0

### `fromHtml` decodes every HTML name for an ASCII character

`fromHtml` and `fromJsx` kept names such as `&sol;`, `&period;` and `&colon;` as written, so an image `src` with one asked for a different path than the same markup passed to a `Renderer`. They now decode them.

### The downloads of a render can hold 256 MiB together

The images and `@font-face` files of one render now share a limit of 256 MiB, next to the limit of 32 MiB for each file. A render that goes past it rejects with an error that names the file. At most 16 files download at a time. When you set `images.maxBytes` above 256 MiB, all the files together can hold that much.

### `allowUrl` receives the URL as it is requested

`allowUrl` and a custom `fetch` now receive each URL the way `new URL(url).href` writes it. `https://example.com` gains its `/`, a default port is dropped, spaces become `%20`, and `..` segments are resolved. A relative path is normalized too and stays relative, so `img/../a.png` becomes `a.png`. If `allowUrl` or your `fetch` compares whole strings, write them in that form.

A renderer now asks a render's `allowUrl` before it draws with a font it kept from an earlier render, as it already does for images. It asks about the URL the file came from after redirects.

## @takumi-rs/helpers@2.25.0

### WebAssembly starts faster in Node.js

`takumi-pdf` and `takumi-paint` no longer load Node.js's HTTP client to start their WebAssembly module, and `@takumi-rs/helpers` builds its `Intl.Segmenter` on first use.

### `fromHtml` and HTML inside JSX read markup as a browser does

`fromHtml()` and HTML strings inside JSX, such as Hono elements, now go through a parser of our own, which replaces the bundled `ultrahtml`.

- Text around a comment stays together. `<p>NOT <!-- note -->READY</p>` could lose part of its text.
- The contents of `<iframe>`, `<noscript>` and `<xmp>` stay text.
- A `>` inside a quoted attribute no longer ends the tag.
- Attribute names count in any letter case, so `<IMG SRC="…">` is an image.
- A double quote inside an SVG attribute, as in `font-family='"Geist"'`, is written as `&quot;` in the image.
- Long input parses faster.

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

### A refused redirect is reported under the URL you asked for

When `allowUrl` refuses a redirect, or a redirect leads to an address that cannot be fetched, the error now names the URL the render asked for. Renders that wait for the same download share that error.

### `prepareImages` and `googleFonts` read CSS in one pass

- `prepareImages()` parses long style values faster. A closing bracket inside a quoted `url("…")` belongs to the address, and an address inside a comment is not fetched.
- `googleFonts()` with a `baseUrl` resolves relative font addresses against the stylesheet, as a browser does, also when the stylesheet was reached through a redirect.
- CSS escapes in an address are read, as in `url(my\ font.woff2)`.
- `googleFonts()` reads the `src` of a face only from its `src` descriptor, and the family name as written, also with quotes or brackets in it.

### Failed image downloads close their connection

When a server answers an image request with an error status, the connection is now released at once.

### WebAssembly renderers keep a smaller cache by default

The default `cache.maxBytes` drops from 128 MiB to 32 MiB per WebAssembly renderer. This leaves more memory for drawing on workers with limited memory. If you reuse many large images or fonts, the renderer may have to load them again sooner. Native renderers still default to 128 MiB. Your own `cache.maxBytes` setting still takes precedence.

### A cancelled `ImageResponse` stops its render

When the client leaves before the image is ready, `ImageResponse` now aborts the downloads and the render. It used to finish the image, then print "Failed to render image" or call `onError`. `ready` still rejects.

```tsx
const response = new ImageResponse(<Card />, { onError: report });

await response.body?.cancel();
// Before: the render goes on, then `report` is called
// After: the render stops, and `report` is not called
```

Images that differ only in the part after `#`, such as `icons.svg#home` and `icons.svg#search`, are now downloaded once per render. A `fetch` of your own still gets each URL as you wrote it.

### Fetch images and fonts in every Node.js 18

Fetching an image or a font failed in Node.js 18.0 to 18.16, although `@takumi-rs/helpers` and `@takumi-rs/core` support Node.js 18. Both now work from 18.0 on.

### JSX sends less data for repeated elements

When the bindings send a node tree as JSON, each built-in preset travels as its tag name. A table with hundreds of cells sends `"td"` for each cell instead of repeating the same declarations. `fromJsx` still returns the declarations, and custom presets keep their values.

### A failed image stops the other downloads

When a required image fails to download, the other downloads that only this render waits for are now cancelled.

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

### Long lists take less time to prepare

Documents with many different emoji, missing characters or font families, and a `<select multiple>` with many options, are prepared faster. Downloads that arrive in many small pieces use less memory. The resource cache now counts the bookkeeping of each small image towards its limit.

### `googleFonts` drops repeats and limits the request URL

`googleFonts()` now asks for each weight and family once, and throws an error when the request URL is longer than 8192 characters.

## @takumi-rs/helpers@2.24.2

### Every package ships its license

Each npm package now has a `LICENSE` file with the MIT and Apache 2.0 terms. The packages with a native binary or WebAssembly also list the crates inside, the Geist font and the code ported from other projects, each with its notice. The CLI downloads on GitHub hold the same list, and the crates on crates.io carry both license texts.

### Hooks, context and async components work inside an SVG

- A component inside an `<svg>` that called a hook such as `useContext` or `useMemo` threw an error. An async component there, or a child of a context provider, was left out. They now render as they do outside an SVG.
- An `<svg>` no longer gets attributes for `ref`, event handlers and `false` props, and it draws `dangerouslySetInnerHTML`.
- `{true}` as a child drew the word "true". It now draws nothing, as in React.

## @takumi-rs/helpers@2.24.0

### Spaces around a link or image URL are ignored

`<a href=" https://example.com">` now becomes a link in a PDF, and an `<img>` whose `src` starts or ends with a space or line break is now fetched. Browsers ignore this whitespace too. An image you pass in `images` still matches when its `src` carries the same whitespace.

### `<img srcset sizes>` and `<picture>` work

- An `<img>` with `srcset` draws the candidate that fits the viewport and the device pixel ratio, and only that file is downloaded. A `2x` image lays out at half its pixels.
- `<picture>` takes the first `<source>` whose `media` and `type` apply. Its `width` and `height` size the image.
- JSX and HTML strings accept an `<img>` with `srcSet` and no `src`.

`Node::image_urls` lists every candidate. `RenderNeeds::images` lists the ones a render draws.

### `<hr>`, `hidden`, `<dialog>`, and list `type` draw as in Chrome

HTML and JSX now follow Chrome in these places:

- `<hr>` draws a line. It took up space but drew nothing.
- An element with `hidden` and a `<dialog>` without `open` draw nothing, except `hidden="until-found"`, which draws as before. An open `<dialog>` is a framed box over the content.
- `type` on `<ol>`, `<ul>`, and `<li>` picks the marker, such as `<ol type="a">`.
- `<var>` is italic. In HTML, `<strike>`, `<tt>`, and `<nobr>` have their styles too.

An `<hr>` you styled with only `height` and `background` gains a 1px border on each side, as it has in Chrome. Add `border: 0` to remove it.

### Table cells in JSX center vertically, as in a browser

A cell inside `<thead>`, `<tbody>`, or `<tfoot>` now centers its content when another cell makes the row taller. HTML strings already did this. In JSX, such cells lined up on their first line of text, near the top of the row. Set `verticalAlign: "baseline"` on the cells to keep that.

### Checkboxes, radio buttons, `<progress>`, and `<meter>` draw

These took up no space and drew nothing. They now draw as Chrome's light theme does, as vector shapes, from HTML and JSX. JSX `defaultChecked` checks the box.

- `checked`, `disabled`, and `accent-color` change a checkbox or radio button. `appearance: none` leaves your own CSS box.
- `<progress>` reads `value` and `max`, and draws an indeterminate bar at its start. `<meter>` also reads `min`, `low`, `high`, and `optimum`.
- `appearance`, `accent-color`, and the `appearance-none`, `appearance-auto`, and `accent-*` utilities are new.
- The content inside `<progress>` and `<meter>` is hidden, as in browsers that support them.
- A translucent stroke, such as a translucent `circle` list marker, keeps its alpha in PDF.

### A failed download says which URL it was

An error such as `fetch failed` now ends with `fetching <url>`, and `error.cause` holds the original error. The cause is not redacted, so it can still carry credentials. This covers images, fonts and font stylesheets. Errors and warnings leave out the credentials in a URL and cut a `data:` URL short.

### Inline SVG in JSX keeps `xlinkHref` and custom properties

`<use xlinkHref="#a" />` in an inline `<svg>` now draws what it points at. It was written as `xlinkHref`, which SVG does not read. Every prop React DOM renames is now named the same way, including `xmlSpace`, `xmlLang`, `xmlnsXlink`, `tabIndex`, and `maskType`.

A custom property such as `--themeColor` in a `style` object now keeps its name. It was renamed to `--theme-color`, so `var(--themeColor)` did not resolve.

## @takumi-rs/helpers@2.23.2

### An SVG style leaves out empty values as React does

JSX converted to an SVG now skips a `style` entry whose value is `undefined`, `null`, a boolean, or an empty string, and leaves out an empty `style` attribute, as React DOM does. Before, the SVG markup carried values such as `transform:undefined`.

```tsx
<svg style={{ transform: undefined, fill: "red" }} />
// Before: <svg style="transform:undefined;fill:red">
// After: <svg style="fill:red">
```

## @takumi-rs/helpers@2.23.0

### Emoji stay text while they draw as images

`takumi-js` now draws an emoji image over the space the emoji takes in the text, instead of replacing the emoji with an `<img>` node. Lines wrap and align around the emoji like any other character. Selectors such as `:first-child` and `:empty` match the tree you wrote, and a sequence joined by `U+200D`, such as 👨‍👩‍👧, draws as one image.

- An emoji that a loaded font draws now comes from that font. Only an emoji no font draws fetches an image.
- An emoji whose image fails to fetch now falls back to the fonts instead of leaving an empty space.
- `emoji: false` fetches no emoji image. `"from-font"` still works as a deprecated name for it and prints a deprecation warning once.
- An HTML string goes to the renderer as written, whatever `emoji` says.

`extractEmojis` from `@takumi-rs/helpers/emoji` is deprecated.

### Migration

```diff
- const prepared = await renderer.prepare(extractEmojis(node, "twemoji"));
+ const prepared = await renderer.prepare(node, { loadFallbacks: defaultFallbacks() });
```

### Node trees carrying large images use about the memory of HTML

Rendering a node tree that carries large `data:` URIs, such as one from `fromHtml` or JSX, no longer peaks several times above rendering the same HTML string.

### Block elements isolate their bidi text

`div`, `p`, headings, lists, table parts, `bdi`, `output`, and the other elements HTML's rendering rules list now isolate their bidi text, as they do in Chrome. A `<bdo>` from JSX now overrides the bidi of its text as one parsed from HTML does. An element made inline by CSS keeps its text apart from the bidi ordering of the text around it.

```html
<div>
  שלום
  <section style="display: inline">abc 123</section>
  עולם
</div>
<!-- Before: the inline section's text is reordered with the Hebrew around it -->
<!-- After: it stays one isolated run -->
```

### JSX writes boolean attributes as React DOM does

`aria-*` and `data-*` props, `draggable`, `contentEditable`, and `spellCheck` keep `false` as the text `"false"` and write `true` as `"true"`, so attribute selectors match them as in the browser. `htmlFor`, `acceptCharset`, and `httpEquiv` are written as `for`, `accept-charset`, and `http-equiv`.

```tsx
<div aria-hidden={false} draggable />
// Before: `[aria-hidden]` misses it, and `[draggable="true"]` misses it
// After: both match
```

### Validate and compute lengths as Chrome does

CSS text now reads lengths the way Chrome does.

- `letter-spacing: normal` and `word-spacing: normal` set no extra spacing. `auto` is invalid for them and for `text-indent`, so the declaration is dropped.
- A negative `line-height` is invalid, also inside the `font` shorthand.
- A `font-size` calculation that comes out negative is `0px`.
- A unitless number other than `0` is no longer a length in px. `font-size: 12` and `text-indent: 5` are dropped. SVG attributes and the properties Chrome parses like them, such as `stroke-width`, `r`, and `stroke-dasharray`, still take one.
- A gradient stop takes no unitless number other than `0`. Nor does a `blur()` radius, even in an SVG `filter` attribute. A `polygon()` vertex needs both coordinates.
- `calc(10% + 2em)` computes its `em` part to px on the element that declares it, so children inherit `calc(10% + 32px)`. A percentage or calculated `line-height` computes to px against the element's own font size.
- `lh` resolves against the element's own font size and line height, not its parent's.

Numbers in a JSX style object still work. A number becomes px unless the property takes a bare number, as React writes it. The SVG serializer in `@takumi-rs/helpers` now writes `px` after a number in a `style` object, as React DOM does.

```css
.card {
  font-size: 20px;
  line-height: 1.5;
  /* Before: 24px, from the parent's 16px font */
  /* After: 30px */
  height: 1lh;
}
```

### Migration

Write a unit after a length in CSS text, such as in `font-size` or `text-indent`, since a unitless length other than `0` now drops the declaration. SVG attributes and the SVG properties listed above still take a bare number.

```diff
- font-size: 12;
+ font-size: 12px;
```

### `dir="auto"` takes one direction from its text, as in Chrome

An element with `dir="auto"`, and a `<bdi>`, now takes its `direction` and `:dir()` from the first strong character of its text. It skips `<bdi>`, `<script>`, `<style>`, `<textarea>`, and descendants with a `dir` of `ltr`, `rtl`, or `auto`. Before, each paragraph inside it took its own direction, and `:dir()` read its parent's. A tel input keeps `ltr` under an `rtl` parent.

### Element language and JSX `<select>` follow Chrome and React DOM

- An SVG element with both `xml:lang` and `lang` takes its language from `xml:lang`, in either order, as Chrome does.
- `:lang()` matches the render's `lang` option when no ancestor sets `lang`, as Chrome matches the document's language.
- `:lang()` in an inline `<svg>` reads its HTML ancestors' `lang` as written, so a malformed `lang="en_US"` matches nothing, as in Chrome.
- A JSX `<select>` with `value` or `defaultValue` marks the options it names as `selected`, as React DOM's server renderer does.

```tsx
<select defaultValue="b">
  <option value="a">A</option>
  <option value="b">B</option>
</select>
// Before: neither option has `selected`, so `option:checked` matches A
// After: B has `selected`, so `option:checked` matches B
```

### Render Hono JSX and `html` templates

`render`, `ImageResponse`, and takumi-pdf's `render` draw Hono JSX and Hono's `html` template as Hono's `c.html()` would send them.

- Context reaches its consumers, and `Suspense` and `ErrorBoundary` behave as they do in Hono.
- A JSX element whose tag is `image`, `text`, or `container`, such as an SVG `<image>`, is no longer taken for a node tree.
- The markup Hono renders is parsed as HTML in Rust, as an HTML string is, so implied end tags and comments between text parse as a browser parses them.

```tsx
/** @jsxImportSource hono/jsx */
import { Suspense } from "hono/jsx/streaming";
import { ImageResponse } from "takumi-js/response";

const Title = async () => <h1>{await getTitle()}</h1>;

new ImageResponse(
  <Suspense fallback={<h1>Loading</h1>}>
    <Title />
  </Suspense>,
);
// Before: draws the markup as text, one character per node
// After: draws the title
```

### `[dir]` and `img[src]` match elements parsed from HTML

Attribute selectors on `dir` and on an `<img>`'s `src` used to match only nodes built with JSX. `dir="auto"` in JSX also no longer fails the render.

```tsx
<div dir="auto">{name}</div>
// Before: the render fails with `unknown variant auto`
// After: it renders, with its direction taken from its text
```

### `lang` keeps the text it is written with

An element keeps its `lang` attribute as written, so `[lang]` selectors and `attr(lang)` read the same text as in a browser. A `lang` that is not a language tag takumi reads, such as `lang=""`, stays an attribute instead of being dropped or failing the render. A number `id` or `lang` in JSX is written as text, as React DOM writes it.

An empty or invalid `lang` also stops the language inherited from the parent, as in Chrome. `:lang()` takes one identifier, so `:lang(en, fr)` and `:lang("en")` drop their rule, and it never matches a malformed `lang` such as `en-`.

```html
<p lang="EN_us">Hello</p>
<!-- Before: `[lang="EN_us"]` misses it, and `attr(lang)` reads `en-US` -->
<!-- After: both read `EN_us` -->
```

## @takumi-rs/helpers@2.21.0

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

### See what a renderer's cache holds

`Renderer`, `PdfRenderer`, and `Painter` have `cacheStats()`, which reports the bytes the pool holds and how lookups of each kind went.

```ts
const { memory, images } = renderer.cacheStats();
console.log(memory.current, memory.high);
console.log(images.hits, images.misses, images.evictions);
```

`takumi-js` exports `cacheStats` for the renderer that `render` and the other functions share. It returns `undefined` until the first render creates that renderer. In Rust, `Cache::stats` does the same for a `Cache`.

### `fromJsx` renders what `StrictMode`, `Suspense`, and `Profiler` wrap

A tree wrapped in `<StrictMode>`, `<Suspense>`, or `<Profiler>` rendered nothing through `fromJsx`. So did a tree built by a JSX runtime whose fragment is not React's `Fragment`. These elements now render their children, as `<>` already did.

### JSX renders React class components

A component written as a class that extends `Component` or `PureComponent` threw `Class constructor cannot be invoked without 'new'` when rendered. It now renders as React mounts it: `defaultProps` fill missing props, `getDerivedStateFromProps` sets the first state, and `render` draws the element. This covers a class wrapped in `memo` and a class inside an inline `<svg>`.

### A JSX `<svg>` or `<img>` sized with `"100%"` or `"24px"` draws at that size

A JSX `<svg>` or `<img>` whose `width` or `height` was a string with a unit, such as `"100%"`, `"2em"`, or `"24px"`, drew nothing. It now draws at that size, as the same markup passed as HTML does.

```tsx
<div style={{ display: "flex", width: 200, height: 100 }}>
  <svg width="100%" height="50%" viewBox="0 0 2 1">
    …
  </svg>
</div>
// Before: the svg draws nothing
// After: the svg's box is 200 × 50, since a percentage resolves against the containing block
```

- An `<svg>` reads `width` and `height` as CSS lengths, such as `2em`, and ignores a negative one.
- An `<img>` reads them as HTML does, as pixels or a percentage, so `width="2em"` is 2 pixels.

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

### `preserveAspectRatio`, `clipPathUnits`, and `dominantBaseline` take effect on a JSX `<svg>`

`fromJsx` now writes each attribute of an inline `<svg>` the way React DOM writes it. Before, SVG ignored the attributes below, so `preserveAspectRatio="none"` had no effect.

```tsx
<svg viewBox="0 0 10 10" preserveAspectRatio="none">
  …
</svg>
// Before: written as preserve-aspect-ratio="none", which SVG ignores
// After: written as preserveAspectRatio="none"
```

- `preserveAspectRatio` and `clipPathUnits` stay in camelCase, as SVG spells them.
- `dominantBaseline`, `renderingIntent`, `strikethroughPosition`, `strikethroughThickness`, and `xHeight` become `dominant-baseline`, `rendering-intent`, `strikethrough-position`, `strikethrough-thickness`, and `x-height`.

### A missing emoji image no longer fails the render

When the CDN cannot serve an emoji's image, such as an emoji Twemoji does not draw, the render leaves that emoji out instead of rejecting. This covers every image from an emoji CDN, so a `takumi-js` render and a renderer's own `prepare` behave the same. `images.throwOnError` still rejects when any other image fails.

### Renders warn about what they could not draw, and load fonts for missing characters

A render now warns when it goes without a character's glyph, a font family, an optional font, or an image under `images.throwOnError: false`. Each warning prints through `console.warn` as `takumi: <message>`, the same form as the warnings for unsupported CSS, every time a render raises it. To collect the warnings somewhere else, wrap `console.warn`.

```txt
takumi: No font draws "世界". Add a font that covers them to `fonts`, or return one from `loadFallbackFonts`.
```

- `prepare()` prints the warnings it finds, and a later render of the prepared source warns only about a font that fails when it loads again.
- A `render()` without `prepare()` checks glyphs and families only when it passes `loadFallbackFonts`.
- `loadFallbackFonts(characters)` runs once when characters have no font, and the fonts it returns load with the render.
- In Rust, `RenderNeeds` has `missing_characters` and `unresolved_families`, and is now `#[non_exhaustive]`.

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

## @takumi-rs/helpers@2.20.0

### `registerFont` registers one buffer again under another name, weight, style or `unicodeRange`

Passing the same `data` buffer to `registerFont` a second time with other descriptors used to return the first registration, so the new family or weight never existed. Each set of descriptors now registers its own face, as `@font-face` rules sharing one `src` do. A lazy font's key includes its `unicodeRange` too.

## @takumi-rs/helpers@2.19.0

### `PdfRenderer` and `Painter` prepare a document too

`PdfRenderer.prepare` and `Painter.prepare`, and the shared `prepare` each package exports, fetch the images a document draws and load the font subsets its text uses, a PDF's header, footer, and page bands included. `render`, `measure`, and `paint` take the prepared document, a PDF with only file options such as `metadata` and `pdfa`.

### Emoji images download once per process

Without a `fetchCache`, every render used to download each emoji's SVG again. Emoji images from the `emoji` providers are now kept across renders in a cache of up to 8 MB per `fetch` function. Other remote images still need a `fetchCache` to be reused. The `fluent` and `fluentFlat` sets now load from a pinned commit of `shuding/fluentui-emoji-unicode`, as the other sets load from a pinned version, so a cached image cannot go stale.

### Renderers take HTML directly

`render`, `renderSvg`, `measure`, and the WASM `renderAsDataUrl` accept an HTML string in place of a node tree. The markup is parsed in Rust, and the CSS of its `<style>` elements follows the `css` option. A `<style>` with a `media` attribute applies only where its query matches. `takumi-html` adds `parse_html`, which returns that CSS with the tree. `fromHtml` from `@takumi-rs/helpers/html` is deprecated in favor of passing the string and will be removed in v3.

### `Renderer.prepare` fetches what a render needs ahead of it

`renderer.prepare(source, options)` styles an HTML string or node tree, fetches the images it draws, and loads the font subsets its text uses. `render`, `renderSvg`, and `measure` take the prepared source with only output options such as `format`. `renderer.prepareAnimation(options)` does the same for every scene of an animation, and `renderAnimation` takes its result. `prepareImages` from `@takumi-rs/helpers` is deprecated in favor of `prepare`.

`takumi-js` renders through `prepare`, so it fetches the images the styled tree draws. An image that `css`, a `<style>` element, or a `::before` rule sets now renders, an image under `display: none` is no longer fetched, and a custom `fetch` now receives relative URLs such as `/logo.png`.

### Editors flag imports from `@takumi-rs/helpers/renderer`

The entry holds glue internal to the renderer packages, which no longer import it. Its exports keep working and will be removed in v3. Import types such as `FontLoader` and `ImagesInput` from the renderer package you use.

### Font subsets load as a browser loads them

When `fonts` holds `unicodeRange` subsets, as `googleFonts` returns, a render now loads only the subsets that font matching reaches for each character, through that text's own font stack, weight, and style. With `font-family: Inter, "Noto Sans JP"`, Latin text no longer loads Noto Sans JP's Latin subset, and a bold subset loads only when bold text uses it.

The text comes from the styled tree, so a subset needed only by a stylesheet's generated content, a list marker, `text-transform`, the `text` elements of an SVG image, or a `takumi-pdf` page counter now loads. `collectCodepoints`, `LIST_MARKER_CHARACTERS`, and `subsetFonts` are deprecated.

## @takumi-rs/helpers@2.18.0

### Lay out tables with Chromium's table algorithm

Tables now follow Chromium's table layout instead of a grid approximation, so column widths, row heights, and collapsed borders match Chromium. `<col>` and `<colgroup>` size their columns and paint their backgrounds, and `visibility: collapse`, `empty-cells: hide`, and `display: inline-table` work. A `rowspan` now stops at the end of its row group.

## @takumi-rs/helpers@2.17.1

### Keep the box of an element that holds only white space

An element whose only content is white space, such as `<div style="height: 20px; background: green"> </div>`, now takes up space and paints its background and border in `fromHtml`, `fromJsx`, and `takumi-html`. It used to vanish along with its text.

## @takumi-rs/helpers@2.17.0

### Bound render fonts with `fontCacheMaxBytes`

Past this cap in decoded font bytes, a renderer releases the least recently used fonts that renders' `fonts` lists loaded, and a later render loads them again. Fonts from `registerFont` stay, and a running render keeps the fonts it started with. The wasm `Renderer` now passes its options, such as `cacheMaxBytes`, to the native renderer.

### Release fonts a renderer no longer needs

`unregisterFont({ name })` removes a family with all its `unicodeRange` subsets, and `clearFonts()` goes back to the bundled fallback font. A later render that lists a released font registers it again. In Rust, use `Fonts::unregister_family`.

## @takumi-rs/helpers@2.16.0

### Register font subsets with `unicodeRange`

A font now takes `unicodeRange`, the codepoint ranges its `@font-face` declares. It serves only those codepoints, as in Chrome, so each subset of a family registers under the same `name`:

```ts
const fonts = [
  { name: "Inter", data: latin, unicodeRange: [[0x0000, 0x00ff]] },
  { name: "Inter", data: cyrillic, unicodeRange: [[0x0400, 0x045f]] },
];
```

`googleFonts` returns its subsets this way. `subsetOf` and `subsetRank` are deprecated: `subsetOf` now only sets the family name, and `subsetRank` does nothing. In Rust, use `FontResource::unicode_range`.

## @takumi-rs/helpers@2.15.2

### Skip emoji scanning for plain text

`extractEmojis` segments text into graphemes only when it holds an `Extended_Pictographic` or `Regional_Indicator` codepoint or a keycap mark (U+20E3). A 48-card dashboard without emoji goes through it in 0.02 ms instead of 0.33 ms per render.

### Pick font subsets faster

`subsetFonts`, which every render with `fonts` runs, finds the subsets the text needs by binary search instead of checking every character against every range. With Noto Sans JP, Noto Sans TC, and Inter from Google Fonts, it takes 0.3 ms per render instead of 3.6 ms.

## @takumi-rs/helpers@2.15.0

### Repeat table headers and footers on every page, as Chrome prints them

- A `tfoot` no taller than a quarter of the page repeats below the last row on each page. The structure tree keeps one `TFoot`.
- A header or footer group repeats only with `break-inside: avoid`. The `thead` and `tfoot` presets set it, as Chrome's print stylesheet does.

## @takumi-rs/helpers@2.13.6

### Retry transient font and image requests

Retry temporary GET and HEAD failures within the existing timeout, including Google Fonts metadata and font file downloads.

### Keep Google Fonts cache entries within caller limits

Bound the default `googleFonts` CSS cache, isolate custom fetch implementations, and honor request policies on repeated calls.

### Accept custom properties in node styles

Use `Declarations` consistently for node styles, presets, and style helpers so custom properties typecheck without casts.

### Honor request policies across redirects and cache hits

Strip sensitive headers on cross-origin redirects, apply redirect method and body rules, and honor image cache readers' cancellation and timeout without aborting shared downloads.

## @takumi-rs/helpers@2.13.0

### Support the `disclosure-open` and `disclosure-closed` counter styles

`list-style-type` now accepts `disclosure-open` and `disclosure-closed`, drawing the triangles CSS Counter Styles defines. `disclosure-closed` points the way the text runs, so it flips under `direction: rtl`. Font subsetting covers all three characters.

### Enforce fetch policies on shared image cache entries

A shared `fetchCache` hit returned cached bytes without running the calling render's `allowUrl` or `maxBytes`. Cache hits now recheck both. `allowUrl` runs against the entry URL only, not the redirect hops the original fetch followed.

### Write a group of `css` entries as an object

A `css` entry can be `{ media, rules }`, `{ supports, rules }`, or `{ layer, rules }`. A layer without `rules` declares its order alone. Takumi reads each prelude with the grammar its rule takes, so it cannot close the rule and open another.

### Return `css` from `fromJsx` and `fromHtml`

Reading the old `stylesheets` field returns the same array and warns once. It no longer appears in `Object.keys` or a spread of the result.

## @takumi-rs/helpers@2.11.0

### Keep a `;` inside an inline style value

`fromHtml` and `fromStaticMarkup` split the `style` attribute on every `;`, so a value carrying one of its own lost everything after it. `style="background-image:url(data:image/png;base64,...)"` resolved to `url(data:image/png` and rendered nothing. A quoted `font-family: "Foo; Bar"` was cut the same way. Only a `;` outside `url()` and a quoted string now ends a declaration.

### Decode the numeric character references the HTML spec defines

`&#X41;` stayed literal text because the decoder matched only a lower-case `x`, while the spec accepts either case. A reference in the C1 range now resolves through the windows-1252 table the spec names, so `&#153;` renders as `™` rather than an invisible control character, and `&#0;` becomes the replacement character rather than a raw NUL.

## @takumi-rs/helpers@2.10.0

### Lay out tables on the grid algorithm

A `<table>` used to fall back to block layout, so cells stacked instead of forming columns. Table boxes now lower onto a grid whose column tracks are shared by every row. Header groups render first, footer groups last. `colspan` and `rowspan` span tracks, captions render on the side `caption-side` picks, and a row's background lands on its cells. HTML and JSX gain element presets for `table`, `thead`, `tbody`, `tfoot`, `tr`, `td`, `th`, and `caption`.

### Render HTML and CSS list markers in PDF

Paint generated list markers in PDF output, including nested, paginated, and tagged (`Lbl`) lists. Font subsetting counts the characters the predefined marker styles generate in every backend.

## @takumi-rs/helpers@2.9.2

### Treat the synthetic HTML root as a block container

Markup written in a template literal carries whitespace either side, which parsed into text roots. The synthetic root that holds them was inline, so the leading one kept a line box and pushed the content down the page. It is a block container now, the way `<body>` is, and `fromHtml` drops the whitespace roots the way the Rust crate already did.

## @takumi-rs/helpers@2.8.0

### Render fragment, memo and forwardRef children inside `<svg>`

Inline SVG silently dropped any child it could not map to a tag name. Fragments, `memo` and `forwardRef` components now serialize the same way React does.

### Draw list markers for `<ol>` and `<ul>`

List items rendered with no bullet or number. A `display: list-item` box now generates a marker: `list-style-type`, `list-style-position` and `list-style-image` pick what it draws and where it sits, and `<ol start>` and `<li value>` set the count.

## @takumi-rs/helpers@2.7.2

### Follow Unicode emoji presentation in `extractEmojis`

`extractEmojis` replaced every pictograph with a CDN image, so `‼` and `▶` came back as color emoji. Pictographs that default to text presentation now stay text, `U+FE0F` forces the emoji image, and `U+FE0E` forces the text glyph.

## @takumi-rs/helpers@2.7.1

### Collect `<head>` styles and decode character references in `fromHtml`

`fromHtml` skipped the whole `<head>` subtree, so a full document lost every `<style>` rule while the same markup as a fragment kept them. `<style>` tags inside `<head>` now land in `stylesheets` for both `fromHtml` and `fromJsx`. Text nodes also decode HTML character references, so `&nbsp;`, `&deg;` and `&#176;` render as the characters instead of the raw source.

## @takumi-rs/helpers@2.6.0

### Route shared codepoints to the subset that declares them

A Google Fonts subset encodes more than the `unicode-range` it was cut for, and the Cyrillic and Greek ones also carry the ASCII space and the Latin capitals. Selection took the first subset whose glyphs covered a character, in family-name order, so those codepoints left the Latin subset and every word split into separate runs. Subsets now rank by the range they declare, lowest first.

## @takumi-rs/helpers@2.5.8

### Raise the default fetch timeout to 30 seconds

`AbortSignal.timeout` counts wall-clock time, so a 5-second budget aborted otherwise-healthy font fetches whenever heavy synchronous work (SSG, wasm rendering) blocked the event loop past it.

## @takumi-rs/helpers@2.4.2

### Hand font and image bytes to the bindings as Uint8Array views

Fetched fonts and images flowed to the bindings as bare ArrayBuffers, which the native binding copies. Wrapping them in a Uint8Array view costs nothing and takes the zero-copy path.

## @takumi-rs/helpers@2.4.0

### Enforce allowUrl on every redirect hop

`fetchOk` with an `allowUrl` policy now follows redirects manually (capped at 5 hops) and re-checks the resolved target of each hop, so an allowed URL can no longer redirect to a blocked address. Callers without a policy keep default redirect handling.

## @takumi-rs/helpers@2.3.3

### Honour per-element white-space when collapsing inline text

Inline whitespace collapsing read the block's white-space value for every span, so a `white-space: pre` child inside a normal-collapsing parent lost its spaces and line breaks. Each span now collapses against its own value. `<br>` also carries a `white-space: pre` preset, so its line break survives.

## @takumi-rs/helpers@2.3.0

### Accept raw RGBA pixels as an image source

An image node's `src` takes `{ width, height, data, premultiplied? }` and renders the pixels without decoding; the `Bitmap` JSX helper wraps it as an `<img>`.

## @takumi-rs/helpers@2.2.0

### Support generic on googleFonts families

A family's `generic` (e.g. `"monospace"`) propagates to every loaded coverage subset, so generic stacks like `font-mono` resolve to it.

### Claim generic font families from the JS font API

Font descriptors accept `generic` (e.g. `"monospace"`), so stacks like Tailwind's `font-mono` resolve to registered fonts without naming the family.

## @takumi-rs/helpers@2.1.1

### Bundle the WebContainer fallback instead of `@takumi-rs/wasm/auto`

The node backend's fallback pulled in `auto`, whose conditions resolve against
the host bundler: Turbopack sets `module` and got Vite's `?url` import of the
binary, failing the build. It now loads `@takumi-rs/wasm/node`, which every
bundler resolves, so only `@takumi-rs/core` needs externalizing.

### Drop `preact-render-to-string`

An optional import no bundler can skip: webpack and Vite have no optional
import, so resolving it statically failed the build of every app that renders
React and never installed it. Preact trees now traverse natively. Components
calling a Preact hook no longer render — those hooks live on Preact's mangled
internals, which no dispatcher can stand in for.

### Accept `preact/compat` elements in `ReactElementLike`

`preact/compat` types `$$typeof` as `symbol | string`, so its elements — and a
propless component's `FunctionComponentElement<never>` — no longer need a cast
to reach `render`.

## @takumi-rs/helpers@2.1.0

### Resolve hooks without react-dom and render Preact trees

`fromJsx` installs a server-semantics hook dispatcher instead of falling back
to `react-dom/server`, handles context providers and consumers natively, and
renders Preact subtrees through `preact-render-to-string`. The `react-dom`
peer dependency is gone; `preact` and `preact-render-to-string` are new
optional peers.

## @takumi-rs/helpers@2.0.2

### Accept a families array in `googleFonts`

Pass the families directly instead of wrapping them in an options object:
`googleFonts(["Inter", "Noto Sans JP"])`. The object form stays for `text`,
`display`, and the other options.

## @takumi-rs/helpers@2.0.1

### Default the Google Fonts CSS cache

`googleFonts` now caches the CSS metadata process-wide when no `cache` is
passed, so callers who omit it still fetch each URL once. Pass your own `Map`
to scope the cache, or a fresh one per call to opt out.

## @takumi-rs/helpers@2.0.0

### Cache the Google Fonts CSS promise

`googleFonts`'s `cache` now stores the in-flight `Promise<string>` instead of
the resolved CSS, so concurrent calls for the same URL share one request
instead of each missing and fetching. A failed fetch evicts itself, so the
next call retries. The cache type is now
`Pick<Map<string, Promise<string>>, "get" | "set" | "delete">`.

### Share the renderer facade between the napi and wasm bindings

The napi and wasm `Renderer` wrappers now build on a shared `prepareRenderInput`
helper in `@takumi-rs/helpers/renderer`, so their option types and render bodies
live in one place. Both backends check `signal` before and after resolving
fonts and images: on native, an already-aborted signal now throws before any
resource fetch.

### Match the Chromium UA stylesheet for default element styles

Parse the relative font keywords `bolder`/`lighter` (`font-weight`) and
`larger`/`smaller` (`font-size`), resolving to the values Chromium uses. Expand
the default element presets to cover lists, `sub`/`sup`, `ins`/`del`, forms,
`details`/`summary`, and `search`.

### Bound remote fetches with byte caps and default timeouts

Remote image, font, and Google Fonts CSS fetches now reject bodies past a byte
cap (`maxBytes`, default 32 MiB; 2 MiB for CSS) and apply the 5 s timeout to
every fetch, not just images. Set `timeout: 0` to disable it. A new `allowUrl`
hook on `FetchOptions` skips URLs it rejects.

### Add the `@takumi-rs/helpers/renderer` entrypoint

The shared renderer wrapper backing the napi and wasm bindings is now exported
as `@takumi-rs/helpers/renderer`.

### Fix `googleFonts` losing your declared family order

`googleFonts` returned subsets in whatever order Google's `css2` response happened to list
`@font-face` blocks in — not the order families were passed in `families`. A render with no
explicit `fontFamilies` falls back to registration order, so a Han-unified codepoint shared by
two requested families (e.g. `"Noto Sans TC"` and `"Noto Sans JP"`) could pick the wrong one
regardless of how `families` was ordered. `googleFonts` now sorts its result to match the
caller's declared order.

### Replace `fetchResources`/`extractResourceUrls` with `prepareImages`

`@takumi-rs/helpers` exports `prepareImages({ node, sources?, fetchCache?, fetch?, timeout? })`,
which collects a node tree's remote images and fetches the ones not already supplied. Pass a
`fetchCache` (a `Map<string, Promise<ArrayBuffer>>`, or any `Map`-like store) to coalesce
concurrent fetches of the same URL and reuse the bytes across renders; a failed fetch is
evicted so a later call retries.

The `extractResourceUrls` and `fetchResources` helpers are removed. The `images` render option
takes the same group form: `{ sources, fetchCache, fetch, timeout }`.

### Keep elements as containers when children carry no text

An element whose children resolved to a textless iterable (e.g. `{[]}`) became an
empty text node instead of a container, so its `background` and other box styles
never painted. Such elements now stay containers.

### Shrink and sharpen the Google Fonts family type

Group the ~1940 families by their distinct weight/style/axis shape (152 of them) so
`GoogleFontFamily` builds a discriminated union over shapes, not families. The shipped
`.d.ts` drops from ~192 KB to ~58 KB and the checker does ~75% fewer instantiations. The
object form now autocompletes each known family's weight, style, and axes, and still accepts
a name built at runtime. The generator refuses to write a catalog with under 1000 families.

### Accept a bare URL string in `fonts`

`fonts` entries can now be a URL string, e.g. `fonts: ["https://example.com/Inter.woff2"]`.
The bytes are fetched on demand and keyed by the URL; family name, weight, and style come
from the font file. The object form stays for overriding those. Adds `fontFromUrl` to
`@takumi-rs/helpers`.

### Add `baseUrl` to `googleFonts`

`googleFonts` takes an optional `baseUrl`, defaulting to Google Fonts, so an API-compatible
css2 mirror can be used instead, e.g. `baseUrl: "https://fonts.bunny.net/css2"` for Bunny Fonts.

## @takumi-rs/helpers@2.0.0-rc.15 (rc)

### Fix `googleFonts` losing your declared family order

`googleFonts` returned subsets in whatever order Google's `css2` response happened to list
`@font-face` blocks in — not the order families were passed in `families`. A render with no
explicit `fontFamilies` falls back to registration order, so a Han-unified codepoint shared by
two requested families (e.g. `"Noto Sans TC"` and `"Noto Sans JP"`) could pick the wrong one
regardless of how `families` was ordered. `googleFonts` now sorts its result to match the
caller's declared order.

## @takumi-rs/helpers@2.0.0-rc.13 (rc)

### Bound remote fetches with byte caps and default timeouts

Remote image, font, and Google Fonts CSS fetches now reject bodies past a byte
cap (`maxBytes`, default 32 MiB; 2 MiB for CSS) and apply the 5 s timeout to
every fetch, not just images. Set `timeout: 0` to disable it. A new `allowUrl`
hook on `FetchOptions` skips URLs it rejects.

### Share the renderer facade between the napi and wasm bindings

The napi and wasm `Renderer` wrappers now build on a shared `prepareRenderInput`
helper in `@takumi-rs/helpers/renderer`, so their option types and render bodies
live in one place. Both backends check `signal` before and after resolving
fonts and images: on native, an already-aborted signal now throws before any
resource fetch.

## @takumi-rs/helpers@2.0.0-rc.7 (rc)

### Shrink and sharpen the Google Fonts family type

Group the ~1940 families by their distinct weight/style/axis shape (152 of them) so
`GoogleFontFamily` builds a discriminated union over shapes, not families. The shipped
`.d.ts` drops from ~192 KB to ~58 KB and the checker does ~75% fewer instantiations. The
object form now autocompletes each known family's weight, style, and axes, and still accepts
a name built at runtime. The generator refuses to write a catalog with under 1000 families.

## @takumi-rs/helpers@2.0.0-rc.6 (rc)

### Add the `@takumi-rs/helpers/renderer` entrypoint

The shared renderer wrapper backing the napi and wasm bindings is now exported
as `@takumi-rs/helpers/renderer`.

## @takumi-rs/helpers@2.0.0-rc.4 (rc)

### Replace `fetchResources`/`extractResourceUrls` with `prepareImages`

`@takumi-rs/helpers` exports `prepareImages({ node, sources?, fetchCache?, fetch?, timeout? })`,
which collects a node tree's remote images and fetches the ones not already supplied. Pass a
`fetchCache` (a `Map<string, Promise<ArrayBuffer>>`, or any `Map`-like store) to coalesce
concurrent fetches of the same URL and reuse the bytes across renders; a failed fetch is
evicted so a later call retries.

The `extractResourceUrls` and `fetchResources` helpers are removed. The `images` render option
takes the same group form: `{ sources, fetchCache, fetch, timeout }`.

### Keep elements as containers when children carry no text

An element whose children resolved to a textless iterable (e.g. `{[]}`) became an
empty text node instead of a container, so its `background` and other box styles
never painted. Such elements now stay containers.

## @takumi-rs/helpers@2.0.0-rc.3 (rc)

### Add `baseUrl` to `googleFonts`

`googleFonts` takes an optional `baseUrl`, defaulting to Google Fonts, so an API-compatible
css2 mirror can be used instead, e.g. `baseUrl: "https://fonts.bunny.net/css2"` for Bunny Fonts.

## @takumi-rs/helpers@2.0.0-rc.0 (rc)

### Match the Chromium UA stylesheet for default element styles

Parse the relative font keywords `bolder`/`lighter` (`font-weight`) and
`larger`/`smaller` (`font-size`), resolving to the values Chromium uses. Expand
the default element presets to cover lists, `sub`/`sup`, `ins`/`del`, forms,
`details`/`summary`, and `search`.

### Accept a bare URL string in `fonts`

`fonts` entries can now be a URL string, e.g. `fonts: ["https://example.com/Inter.woff2"]`.
The bytes are fetched on demand and keyed by the URL; family name, weight, and style come
from the font file. The object form stays for overriding those. Adds `fontFromUrl` to
`@takumi-rs/helpers`.

## @takumi-rs/helpers@2.0.0-beta.10 (beta)

### Rename the `googleFonts` family field from `family` to `name`

A `GoogleFontFamily` object now spells its family as `name`, not `family` —
`googleFonts({ families: [{ name: "Inter", weight: [400, 700] }] })`. Reads
cleaner next to `families` and matches the `name` field on rendered fonts. Bare
string families are unchanged.

## @takumi-rs/helpers@2.0.0-beta.9 (beta)

### Widen the React peer range and declare `engines`

Relax the `react` peer from `^19.2.5` back to `^18.0.0 || ^19.0.0`, matching
`react-dom` and dropping the peer warning on React 19.2.x patch releases. All
published packages now declare `engines.node: ">=18"`.

## @takumi-rs/helpers@2.0.0-beta.8 (beta)

### Render every weight of a variable Google Font

A variable font is served as one woff2 reused across weights. `googleFonts` now
collapses those faces into a single weightless face so the renderer drives the
`wght` axis, instead of pinning every weight to the file's default and leaving
`font-weight: 700` looking regular.

### Drop the `text` option from `googleFonts`

A `text=` request strips each face's `unicode-range`, so every subset claims full
coverage and overlaps the others, making glyph routing ambiguous and defeating the
render-time codepoint subsetting and the CSS/woff2 caches. Render already downloads
only the glyphs the content uses, so the option was redundant.

## @takumi-rs/helpers@2.0.0-beta.7 (beta)

### Type `googleFonts` families against the Google Fonts catalog

`GoogleFontFamily` now knows every Google Font, so known families autocomplete
their available `weight`, `style`, and variable `axes`. Any other string still
passes, keeping private or brand-new families working.

Set a variable axis per family, e.g. `{ family: "Inter", axes: { opsz: "14..32" } }`.
The catalog is generated at build time and is types-only, so the runtime bundle is
unchanged.

### Subset Google Fonts inside `render`

`googleFonts({ families })` returns every coverage subset of each family, with its
`unicode-range`, a distinct name under one `subsetOf`, and a stable key. `render`
registers only the subsets the content draws, so a multilingual image pulls a
handful of blocks instead of whole fonts. Set `subset: false` to register
everything; call `subsetFonts({ fonts, source })` to trim a set yourself.

This replaces `googleFont` and `googleFontSubsets` with one object-shaped
`googleFonts`. Distinct subset names mean a glyph routes to the file that covers it
rather than a same-named sibling that lacks it.

## @takumi-rs/helpers@2.0.0-beta.4 (beta)

### Re-release all packages in sync

Earlier beta releases drifted out of lockstep, so some published packages
depended on versions that were never published. Bump and publish the set
together so the beta tag is consistent and every inter-package dependency
resolves.

### Render text language-aware with the `lang` attribute

The `lang` attribute sets a node's language and inherits to its descendants; a
nested `lang` overrides, and an empty or invalid value clears it. The language
reaches the shaper as the locale, so the same code point draws its
language-specific glyph (Han unification across `ja` / `zh` / `ko`) and lines
break per language. Pass `lang` in the render options to set a default for the
whole tree.

## @takumi-rs/helpers@2.0.0-beta.1 (beta)

### Load only the Google Font subsets the content needs

`googleFontSubsets(content, families)` scans the codepoints a render uses, fetches every family's metadata in one css2 request, and keeps just the matching `unicode-range` subsets, so a multilingual image pulls a handful of CJK blocks instead of a whole font. Pass a `cache` Map to reuse the CSS across renders.

### Group coverage subsets under one logical family

`FontResource::subset_of` (Rust) and the `subsetOf` font field (JS) register a font as a subset of a logical family. A render expands `font-family: {logical}` into every subset registered under it, in order, so each script routes to the subset that covers it — distinct families no longer share a single fallback chain.

# @takumi-rs/helpers

## 1.8.7

### Patch Changes

- 9604fd7: Split package export types per import/require condition so CJS consumers resolve `.d.cts`

## 1.8.6

## 1.8.5

## 1.8.4

## 1.8.3

## 1.8.2

## 1.8.1

## 1.8.0

## 1.7.0

### Minor Changes

- b908a4d: Add `googleFont()` to load Google Fonts (static or variable) as font descriptors
- 80e29da: Type the `textFit` style property on React's `CSSProperties` so it no longer needs a cast

### Patch Changes

- 4748c22: Make `extractResourceUrls` collects `url(...)` from `tw` arbitrary values #742
- 42d0d03: Use a per-request timeout in `fetchResources` so one slow URL no longer consumes the whole batch's timeout budget

## 1.6.0

## 1.5.1

## 1.5.0

## 1.4.1

## 1.4.0

### Patch Changes

- e83ab19: Fix `<pre>` default preset omitting `white-space: pre`

## 1.3.0

## 1.2.1

## 1.2.0

## 1.1.2

## 1.1.1

## 1.1.0

## 1.0.16

## 1.0.15

## 1.0.14

## 1.0.13

## 1.0.12

## 1.0.11

## 1.0.10

## 1.0.9

## 1.0.8

### Patch Changes

- 8886c01: Replace noto emoji source with `googlefonts/noto-emoji` with Unicode 17 support
- b287c43: Update Twemoji to v17

## 1.0.7

## 1.0.6

## 1.0.5

### Patch Changes

- d113fb5: Fix HTML not decoded

## 1.0.4

## 1.0.3

## 1.0.2

## 1.0.1

## 1.0.0

### Minor Changes

- b2e304a: Add `extractResourceUrls` helper in JS
- 3142b36: Add `extractEmojis` helper
- 01c4fa3: Resolves `useContext` hook (support `lucide-react` v1)
- 7ff886b: Add `fromHtml` API

### Patch Changes

- 7ff886b: Fallback to react-dom/server if needed to render with hooks
- b5b8531: Support sourcing class name from `class` field
- cc9e63c: Bundle `ultrahtml` instead of externalized #621
- f1b6104: Loosen `cache` map type
- 6767ad9: Support fluent emoji API

## 1.0.0-rc.17

### Patch Changes

- 6767ad9: Support fluent emoji API

## 1.0.0-rc.16

## 1.0.0-rc.15

## 1.0.0-rc.14

### Minor Changes

- eb34add: Replaced `fromStaticMarkup` with `fromHtml`

## 1.0.0-rc.13

## 1.0.0-rc.12

## 1.0.0-rc.11

### Minor Changes

- b2e304a: Add `extractResourceUrls` in pure JS to avoid extra roundtrip to native bindings

## 1.0.0-rc.10

### Patch Changes

- cc9e63c: Bundle `ultrahtml` instead of externalized #621

## 1.0.0-rc.9

## 1.0.0-rc.8

## 1.0.0-rc.7

## 1.0.0-rc.6

## 1.0.0-rc.5

## 1.0.0-rc.4

### Minor Changes

- 7ff886b: Add `fromStaticMarkup` API

### Patch Changes

- 7ff886b: Fallback to react-dom/server if needed to render with hooks

## 1.0.0-rc.3

## 1.0.0-rc.2

## 1.0.0-rc.1

## 1.0.0-rc.0

## 1.0.0-beta.20

### Minor Changes

- 01c4fa3: Resolves `useContext` hook (support `lucide-react` v1)

## 1.0.0-beta.19

## 1.0.0-beta.18

## 1.0.0-beta.17

## 1.0.0-beta.16

## 1.0.0-beta.15

## 1.0.0-beta.14

## 1.0.0-beta.13

## 1.0.0-beta.12

## 1.0.0-beta.11

## 1.0.0-beta.10

## 1.0.0-beta.9

## 1.0.0-beta.8

## 1.0.0-beta.7

## 1.0.0-beta.6

## 1.0.0-beta.5

## 1.0.0-beta.4

### Patch Changes

- f1b6104: Loosen `cache` map type

## 1.0.0-beta.3

### Patch Changes

- b5b8531: Support sourcing class name from `class` field

## 1.0.0-beta.2

### Minor Changes

- 3142b36: Add `extractEmojis` helper

## 1.0.0-beta.1

## 1.0.0-beta.0

## 0.73.1

## 0.73.0

### Minor Changes

- 349636a: **Deprecate `AnyNode`, replaced with strict `Node` type**

## 0.72.0

## 0.71.7

## 0.71.6

## 0.71.5

## 0.71.4

## 0.71.3

## 0.71.2

## 0.71.1

## 0.71.0

## 0.70.4

## 0.70.3

## 0.70.2

## 0.70.1

## 0.70.0

## 0.69.5

## 0.69.4

## 0.69.3

## 0.69.2

## 0.69.1

## 0.69.0

### Minor Changes

- 62525f9: **BREAKING CHANGE: `fromJsx()` now returns `{ node, stylesheets }`**

  Before:

  ```tsx
  const node = fromJsx(<div />);

  renderer.render(node);
  ```

  After:

  ```tsx
  const { node, stylesheets } = fromJsx(<div />);

  renderer.render(node, {
    stylesheets,
  });
  ```

## 0.68.17

## 0.68.16

## 0.68.15

## 0.68.14

## 0.68.13

## 0.68.12

## 0.68.11

## 0.68.10

## 0.68.9

## 0.68.8

## 0.68.7

## 0.68.6

## 0.68.5

## 0.68.4

## 0.68.3

## 0.68.2

### Patch Changes

- f58f974: add `tailwindClassesProperty` option
- f58f974: optimize JSX iterable/text collection, style hot path, and SVG lookup

## 0.68.1

## 0.68.0

## 0.67.3

### Patch Changes

- 06b118d: fix width/height not being passed to created node #448

## 0.67.2

## 0.67.1

## 0.67.0

## 0.66.14

## 0.66.13

## 0.66.12

## 0.66.11

## 0.66.10

## 0.66.9

## 0.66.8

## 0.66.7

## 0.66.6

## 0.66.5

## 0.66.4

## 0.66.3

## 0.66.2

### Patch Changes

- 291e5cc: add `cache` option for `fetchResources` util

## 0.66.1

## 0.66.0

## 0.65.0

## 0.64.1

## 0.64.0

### Minor Changes

- 1600ff0: make `fetchResources` return array

## 0.63.2

## 0.63.1

## 0.63.0

### Minor Changes

- ec9708d: add `fetchResources` function

## 0.62.8

## 0.62.7

## 0.62.6

## 0.62.5

## 0.62.4

## 0.62.3

## 0.62.2

## 0.62.1

## 0.62.0

## 0.61.1

## 0.61.0

## 0.60.8

## 0.60.7

## 0.60.6

## 0.60.5

## 0.60.4

## 0.60.3

## 0.60.2

## 0.60.1

## 0.60.0

## 0.59.1

## 0.59.0

## 0.58.0

### Minor Changes

- 0deafbd: decouple base Chromium styles (or customized from `defaultStylePresets`) from `style` field to independent `preset` field.
- 3bd63df: add `defaultStyles` option to opt-out from default styles #343

## 0.57.6

## 0.57.5

## 0.57.4

## 0.57.3

## 0.57.2

## 0.57.1

## 0.57.0

## 0.56.1

## 0.56.0

## 0.55.4

## 0.55.3

## 0.55.2

## 0.55.1

## 0.55.0

## 0.54.3

## 0.54.2

## 0.54.1

## 0.54.0

## 0.53.1

## 0.53.0

### Minor Changes

- 364fa11: **deprecate `PartialStyle`, use `CSSProperties` instead.**

## 0.52.2

## 0.52.1

## 0.52.0

### Patch Changes

- 776a18e: pass `img`, `svg` width/height/tw property when parsing

## 0.51.1

## 0.51.0

## 0.50.0

## 0.49.1

## 0.49.0

## 0.48.0

## 0.47.0

## 0.46.6

## 0.46.5

## 0.46.4

## 0.46.3

## 0.46.2

## 0.46.1

## 0.46.0

## 0.45.3

## 0.45.2

## 0.45.1

## 0.45.0

### Minor Changes

- 702c419: drop `createTailwindFn` as its built-in now
- 702c419: drop `twrnc` dependency (now zero 🎉)

## 0.44.0

## 0.43.1

### Patch Changes

- 4bd994f: ignore void elements (head/meta/link/style/script)
- 4bd994f: handles `br` hard breaking
- 4bd994f: fix pre/body/hr/center style preset

## 0.43.0

### Minor Changes

- 9247090: Add `createTailwindFn` function

## 0.42.0

## 0.41.0

## 0.40.2

## 0.40.1

## 0.40.0

## 0.39.0

## 0.38.1

## 0.38.0

## 0.37.0

## 0.36.2

## 0.36.1

### Patch Changes

- f12f11a: fix default text chunk should be `display: inline`

## 0.36.0

## 0.35.2

## 0.35.1

## 0.35.0

### Minor Changes

- 264fa71: add `inline` and `block` display value to text related tags preset

### Patch Changes

- 3d6745f: chore: fix typo on @takumi-rs/helpers readme

## 0.34.0

### Patch Changes

- 7c402d8: setup npm trusted publisher

## 0.33.1

## 0.33.0

### Patch Changes

- 4635fcb: ignore `false` in jsx parsing #206
