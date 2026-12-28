## takumi-js@2.24.2

### Every package ships its license

Each npm package now has a `LICENSE` file with the MIT and Apache 2.0 terms. The packages with a native binary or WebAssembly also list the crates inside, the Geist font and the code ported from other projects, each with its notice. The CLI downloads on GitHub hold the same list, and the crates on crates.io carry both license texts.

### Renders with bitmaps read the styles once

A render given or fetching PNG, JPEG, WebP or GIF images resolved the styles a second time, and WASM copied every image for it. Only SVG images need that now.

The first render also loads the renderer and runs your components at the same time.

### The error for a missing native package says what to do

When `@takumi-rs/core` cannot be loaded, the error now names the two usual causes and links to the page with the fix for each bundler and platform.

```txt
// Before
Failed to load the native @takumi-rs/core backend. On a runtime without the native addon, pass a `module` (a WASM binary) to render with the WASM backend instead.

// After
Failed to load the native @takumi-rs/core backend. Keep @takumi-rs/core out of the bundle and install its package for this platform, see https://takumi.kane.tw/docs/troubleshooting#cannot-find-native-binding. On a runtime without the native addon, pass a `module` (a WASM binary) to render with the WASM backend instead.
```

## takumi-js@2.24.0

### A misspelled option prints a warning

`render`, `measure`, `renderSvg`, `renderAnimation` and `ImageResponse` now warn about an option they do not have, such as `heigth`, and suggest the name you likely meant.

## takumi-js@2.23.1

### A native-only deployment can leave out `@takumi-rs/wasm`

A deployment on Node.js or Bun that renders on the native backend now works without `@takumi-rs/wasm` in its trace, such as a Next.js standalone build in Docker. Before, loading `takumi-js` always imported the package, and the first render failed with `Cannot find package '@takumi-rs/wasm'`.

`takumi-js` now loads its WebAssembly glue only when it renders with WebAssembly:

- when you pass a `module`
- inside a WebContainer

```ts title="next.config.ts"
const config: NextConfig = {
  output: "standalone",
  serverExternalPackages: ["@takumi-rs/core"],
  // Leaves @takumi-rs/wasm out of the standalone trace.
  outputFileTracingExcludes: { "*": ["node_modules/@takumi-rs/wasm/**"] },
};
```

```diff
- GET /og → 500: Cannot find package '@takumi-rs/wasm'
+ GET /og → 200: the image renders on the native backend
```

## takumi-js@2.23.0

### Render dark mode with the `colorScheme` option

`render()`, `renderSvg()`, `measure()`, `renderAnimation()`, and `paint()` take a `colorScheme` option, `"light"` by default or `"dark"`. Under `"dark"`, `@media (prefers-color-scheme: dark)` matches, and `light-dark()` takes its second colour on elements whose `color-scheme` lists `dark`, as the CLI's `--color-scheme dark` already did.

```ts
const card = await render(page, { width: 1200, height: 630, colorScheme: "dark" });
```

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

## takumi-js@2.21.0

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

### `require("takumi-js/wasm")` keeps the exports it re-exports

A CommonJS `require("takumi-js/wasm")` returned only the backend's default `init`, so the names `takumi-js/wasm` re-exports from `@takumi-rs/wasm`, such as `Renderer`, were missing. It now returns them beside `default`, as the ES module and the type declarations already did.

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

### `require` loads the WebAssembly backend again

A CommonJS build that renders on the WebAssembly backend, such as one in a WebContainer, works again. It used to fail with `TypeError: (0 , _takumi_rs_wasm.default) is not a function`.

```js
const { init } = require("takumi-js/wasm");
// Before: init is the module object, not a function
// After: init loads the WebAssembly binary
```

`require("takumi-js/wasm/no-init")` returns the same `init`, and `@takumi-rs/wasm` now exports `init` by name as well as by default.

### Overlapping first renders load the WebAssembly binary once

On the WebAssembly backend, `render` and `ImageResponse` calls that overlap before the WebAssembly binary has loaded now share one load. Before, each call loaded the binary, and the later load broke the renderers made on the earlier one. If the load fails, the next call tries again.

```ts
await Promise.all([
  render(<A />, { width: 1200, height: 630 }),
  render(<B />, { width: 1200, height: 630 }),
]);
// Before: each call loads the binary, and the first one's renderer can break
// After: both calls share one load
```

## takumi-js@2.19.0

### Render on the native backend under Nitro's `!unwasm` opt-in

A Nitro build with `exportConditions: ["!unwasm"]` picked `@takumi-rs/core`, but every request failed with `TypeError: __exportAll is not a function`. It now renders with the native addon, and the `bun` preset no longer bundles the WASM binary next to it.

### `Renderer.prepare` fetches what a render needs ahead of it

`renderer.prepare(source, options)` styles an HTML string or node tree, fetches the images it draws, and loads the font subsets its text uses. `render`, `renderSvg`, and `measure` take the prepared source with only output options such as `format`. `renderer.prepareAnimation(options)` does the same for every scene of an animation, and `renderAnimation` takes its result. `prepareImages` from `@takumi-rs/helpers` is deprecated in favor of `prepare`.

`takumi-js` renders through `prepare`, so it fetches the images the styled tree draws. An image that `css`, a `<style>` element, or a `::before` rule sets now renders, an image under `display: none` is no longer fetched, and a custom `fetch` now receives relative URLs such as `/logo.png`.

### Parse HTML strings in Rust in every renderer

`takumi-paint` and `takumi-pdf` take HTML strings as `@takumi-rs/core` and `@takumi-rs/wasm` do, and `takumi-pdf` takes them for header and footer bands too. A `renderAnimation` scene can be an HTML string, its `<style>` rules applying to the animation. With `emoji: "from-font"`, `takumi-js` hands HTML to the renderer instead of parsing it in JavaScript.

### Font subsets load as a browser loads them

When `fonts` holds `unicodeRange` subsets, as `googleFonts` returns, a render now loads only the subsets that font matching reaches for each character, through that text's own font stack, weight, and style. With `font-family: Inter, "Noto Sans JP"`, Latin text no longer loads Noto Sans JP's Latin subset, and a bold subset loads only when bold text uses it.

The text comes from the styled tree, so a subset needed only by a stylesheet's generated content, a list marker, `text-transform`, the `text` elements of an SVG image, or a `takumi-pdf` page counter now loads. `collectCodepoints`, `LIST_MARKER_CHARACTERS`, and `subsetFonts` are deprecated.

## takumi-js@2.18.1

### Render without the images that fail to fetch

The `images` option of `render()` and `ImageResponse` now takes `throwOnError`. Set it to `false` and an image that fails to fetch, such as an emoji Twemoji has no image for, is left out instead of rejecting the whole render. It defaults to `true`, so existing renders behave as before.

## takumi-js@2.15.0

### Measure elements with `measure()`

`measure()` lays out JSX, HTML, or a node tree without painting. It takes the same input and options as `render()`.

## takumi-js@2.13.5

### Resolve a browser-only entry in client builds

Bundlers that resolve the `browser` condition (Vite client, webpack web) now
get `bundlers/browser.mjs`, which only fetches the `.wasm` asset by `import.meta.url`. Client builds
with `noExternal` stop failing with `Cannot bundle Node.js built-in "node:fs/promises"`.
The Vite server entry reads the asset through `process.getBuiltinModule`, so
no bundler sees a Node import. These packages, plus `takumi-js` and `@takumi-rs/image-response` on top of them, now require Node 20.19 or newer.

## takumi-js@2.13.0

### Write a `css` entry as an object

A `css` entry can be a rule, `{ selector, style, rules }`, or an animation, `{ keyframes, steps }`. Takumi checks the selector and every value before the entry reaches the parser, so a token that comes from application data cannot escape the rule it was written for. The `keyframes` option is deprecated and goes away in v3.

### Write a group of `css` entries as an object

A `css` entry can be `{ media, rules }`, `{ supports, rules }`, or `{ layer, rules }`. A layer without `rules` declares its order alone. Takumi reads each prelude with the grammar its rule takes, so it cannot close the rule and open another.

### Rename the `stylesheets` render option to `css`

`css` takes inline CSS as one string or a list. The old `stylesheets` name still works everywhere and warns once on `takumi-js` and `takumi-pdf`.

### Render `<text>` elements in SVG image sources

SVG images with `<text>`, `<tspan>` and `textPath` now draw their text using
the registered fonts instead of dropping it. Glyphs render from font outlines;
color emoji glyphs inside SVG text are not supported.

## takumi-js@2.9.0

### Load the wasm binary in a browser bundle

Vite, webpack and Turbopack set the same export conditions for a browser build. All three resolved the Vite entry, whose `?url` import only works in Vite. Each package now exports `wasm-url`, which resolves the binary through `new URL(specifier, import.meta.url)`, the call Vite, webpack and Turbopack rewrite to the asset they emit. Pair it with `takumi-pdf/no-init`, or with the new `takumi-js/wasm/no-init`, which keeps the auto-init entry out of the bundle.

## takumi-js@2.5.0

### Add `setGlyphCacheMaxBytes`

The resolved-glyph and glyph-mask caches share an 8 MiB budget that no binding exposed. `cacheMaxBytes` looks like the knob for it but covers a different set of caches: decoded images, SVG rasters, and parsed stylesheets.

`setGlyphCacheMaxBytes` sets the glyph budget. It is a module-level function rather than a `Renderer` option because those caches live in the module and are shared by every renderer, and the budget is read the first time a cache is used, so the call has to come before the first render.

The default suits Latin text. A CJK outline runs a few kilobytes, so 8 MiB holds on the order of a thousand of them and a page of Chinese re-rasterizes glyphs it evicted a moment earlier.

`takumi-js` forwards it too. That one records the budget and hands it to the backend as it loads, so it stays synchronous and cannot race the resolution.

## takumi-js@2.3.0

### Accept raw RGBA pixels as an image source

An image node's `src` takes `{ width, height, data, premultiplied? }` and renders the pixels without decoding; the `Bitmap` JSX helper wraps it as an `<img>`.

## takumi-js@2.1.1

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

## takumi-js@2.1.0

### Fall back to the WASM backend in a WebContainer

Unbundled runs (e.g. `nitro dev` externalizing the package) resolve `#backend`
with Node's default conditions, so the native addon wins even when the host set
`unwasm`. The node backend now detects `process.versions.webcontainer` and loads
the WASM backend instead.

## takumi-js@2.0.3

### Select the WASM backend under the `unwasm` condition

Nitro sets `unwasm` on every preset, including Node, so `takumi-js` resolves
`#backend` to WASM there instead of the native addon a WebContainer host
(StackBlitz, CodeSandbox) can't load. Set `exportConditions: ["!unwasm"]` to keep
the native bindings on the Node preset.

## takumi-js@2.0.0

### Mark `ImageResponse.ready` rejection as handled

A failed render no longer crashes the process with an `unhandledRejection` when
the caller never awaits `ready`. The failure still reaches the stream and a
caller that does await `ready` still observes it.

### Remove `encodeFrames`

`Renderer.encodeFrames` and its `EncodeFramesOptions` / `AnimationFrameSource`
types are gone. `renderAnimation` covers scene-based animation; pre-rendered
frame encoding had no callers.

### Replace `fetchResources`/`extractResourceUrls` with `prepareImages`

`@takumi-rs/helpers` exports `prepareImages({ node, sources?, fetchCache?, fetch?, timeout? })`,
which collects a node tree's remote images and fetches the ones not already supplied. Pass a
`fetchCache` (a `Map<string, Promise<ArrayBuffer>>`, or any `Map`-like store) to coalesce
concurrent fetches of the same URL and reuse the bytes across renders; a failed fetch is
evicted so a later call retries.

The `extractResourceUrls` and `fetchResources` helpers are removed. The `images` render option
takes the same group form: `{ sources, fetchCache, fetch, timeout }`.

### Pin `@takumi-rs/*` dependencies to the matching release

`takumi-js` resolved its `@takumi-rs/core`, `@takumi-rs/helpers`, and `@takumi-rs/wasm`
dependencies to an older release than itself, so `takumi-js/response` imported a helper
the pinned `@takumi-rs/helpers` did not yet export and failed to load. The internal
dependencies now track the same release as `takumi-js`.

### Keep the format tagged union on `render` options

`render`, `renderSvg`, and `renderAnimation` used a non-distributive `Omit` that
collapsed the `format`/`quality`/`lossless` union, so `{ format: "webp", quality: 80 }`
stopped type-checking. A distributive `Omit` restores it.

## takumi-js@2.0.0-rc.13 (rc)

### Mark `ImageResponse.ready` rejection as handled

A failed render no longer crashes the process with an `unhandledRejection` when
the caller never awaits `ready`. The failure still reaches the stream and a
caller that does await `ready` still observes it.

## takumi-js@2.0.0-rc.6 (rc)

### Keep the format tagged union on `render` options

`render`, `renderSvg`, and `renderAnimation` used a non-distributive `Omit` that
collapsed the `format`/`quality`/`lossless` union, so `{ format: "webp", quality: 80 }`
stopped type-checking. A distributive `Omit` restores it.

## takumi-js@2.0.0-rc.5 (rc)

### Pin `@takumi-rs/*` dependencies to the matching release

`takumi-js` resolved its `@takumi-rs/core`, `@takumi-rs/helpers`, and `@takumi-rs/wasm`
dependencies to an older release than itself, so `takumi-js/response` imported a helper
the pinned `@takumi-rs/helpers` did not yet export and failed to load. The internal
dependencies now track the same release as `takumi-js`.

## takumi-js@2.0.0-rc.4 (rc)

### Replace `fetchResources`/`extractResourceUrls` with `prepareImages`

`@takumi-rs/helpers` exports `prepareImages({ node, sources?, fetchCache?, fetch?, timeout? })`,
which collects a node tree's remote images and fetches the ones not already supplied. Pass a
`fetchCache` (a `Map<string, Promise<ArrayBuffer>>`, or any `Map`-like store) to coalesce
concurrent fetches of the same URL and reuse the bytes across renders; a failed fetch is
evicted so a later call retries.

The `extractResourceUrls` and `fetchResources` helpers are removed. The `images` render option
takes the same group form: `{ sources, fetchCache, fetch, timeout }`.

## takumi-js@2.0.0-rc.0 (rc)

### Remove `encodeFrames`

`Renderer.encodeFrames` and its `EncodeFramesOptions` / `AnimationFrameSource`
types are gone. `renderAnimation` covers scene-based animation; pre-rendered
frame encoding had no callers.

## takumi-js@2.0.0-beta.14 (beta)

### Explain a failed native backend load

When `@takumi-rs/core` can't load on Node, the render now throws an error
pointing at the `module` option for the WASM backend, instead of surfacing the
raw native loader failure.

## takumi-js@2.0.0-beta.13 (beta)

### Keep the Vite WASM loader out of Node bundles

The WASM escape hatch always carries an explicit `module`, so it now loads
`wasm-init` directly instead of `@takumi-rs/wasm/auto`. A Next/webpack node
build that only uses napi no longer drags the Vite `?url` binary loader into
its graph, where the unresolvable query broke the build.

## takumi-js@2.0.0-beta.10 (beta)

### Resolve the render backend through import conditions

A `#backend` import map now selects napi on Node/Bun and WASM on workers, edge,
and browsers at resolve time, replacing the runtime global sniffing and
`@vite-ignore`d dynamic imports. Bundlers no longer drag the native
`@takumi-rs/core` binary into worker/edge output, and `@takumi-rs/wasm` resolves
under pnpm's strict layout.

## takumi-js@2.0.0-beta.6 (beta)

### Keep the native core out of edge bundles

The `@takumi-rs/core` import was reachable from edge builds, pulling its native
`.node` binding into the bundle and pushing it past the runtime size limit. The
import is now gated behind an inline `NEXT_RUNTIME !== "edge"` check so the edge
bundler drops it.

## takumi-js@2.0.0-beta.5 (beta)

### Fix `workspace:*` leaking into the published `package.json`

Published packages shipped their inter-package dependencies as the literal
`workspace:*` range, so installing them failed with `Workspace dependency
"@takumi-rs/core" not found`. The publish step now resolves `workspace:` ranges
to concrete versions, matching what `bun` and `pnpm publish` already do.

## takumi-js@2.0.0-beta.4 (beta)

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

## takumi-js@2.0.0-beta.2 (beta)

### Expand subset font-family without borrowing the font context

A render holds the font context borrowed while it builds text layout, so per-element
`font-family` skipped subset-group expansion and routing relied on the fallback bucket, which
followed `fontique`'s hash iteration order. Content registered with `subset_of` (Rust) or
`subsetOf` (JS) could route to the wrong subset, and the result changed between renders.
Expansion now reads the subset groups without that borrow, and the fallback bucket follows
registration order.

## takumi-js@2.0.0-beta.1 (beta)

### Match browser fake-bold for synthesized weights

Synthesize bold only at the CSS bold threshold (weight >= 600), so a medium weight keeps its regular face instead of being faux-bolded. Scale the synthetic stroke with text size — `1/24` easing to `1/32` per Skia — instead of a constant fraction, so large text is no longer over-emboldened.

### Keep font metadata when registering loaded fonts

`registerFont` passed only the resolved bytes to the engine, dropping each descriptor's
`name`/`subsetOf`/`weight`/`style`. Subsets that should register under unique names collapsed
onto their intrinsic family, so coverage variants were lost — text rendered as tofu, and which
variant survived depended on fetch-completion order, so the same content rendered differently
each run. Forward the descriptor so the override reaches the engine.

### Key the glyph cache by blob id instead of pointer

A freed font blob's address gets reused by a later font, aliasing its cached glyphs. Use the
blob's stable, never-reused id.

### Load only the Google Font subsets the content needs

`googleFontSubsets(content, families)` scans the codepoints a render uses, fetches every family's metadata in one css2 request, and keeps just the matching `unicode-range` subsets, so a multilingual image pulls a handful of CJK blocks instead of a whole font. Pass a `cache` Map to reuse the CSS across renders.

### Group coverage subsets under one logical family

`FontResource::subset_of` (Rust) and the `subsetOf` font field (JS) register a font as a subset of a logical family. A render expands `font-family: {logical}` into every subset registered under it, in order, so each script routes to the subset that covers it — distinct families no longer share a single fallback chain.

## takumi-js@2.0.0-beta.0 (beta)

### Add top-level `renderSvg` and `renderAnimation`

Both mirror `render`: same JSX/HTML/node input and resource pipeline, returning a vector SVG string and an encoded animation.

### Model the output format as a discriminated union

`quality` and `lossless` appear only on formats that accept them, and out-of-range WebP quality clamps instead of throwing.

### Make fonts and images explicit per-render resources

Drop the persistent image store and `GlobalContext`, and pass fonts and images per render. `registerFont` replaces `loadFont`/`loadFontSync`/`loadFonts`, each render takes a `fontFamilies` fallback chain, and `images` replaces `fetchedResources`.

### Make the `Renderer` constructor parameterless and register fonts with `registerFont`

The embedded default fonts decode once and stay shared across renderers.

### Remove the `createImageResponse` factory

Pass options straight to `ImageResponse`.

### Resolve lazy image loaders inside the managed `Renderer`

The render signal now comes from options.

### Accept `fonts` and `fontFamilies` in `renderAnimation` and `encodeFrames`

These match the `render` signature.

### Add a per-image `cache` mode (`auto` | `none`)

Controls decode caching one image at a time.

# takumi-js

## 1.8.7

### Patch Changes

- 9604fd7: Split package export types per import/require condition so CJS consumers resolve `.d.cts`
- Updated dependencies [81c3678]
- Updated dependencies [9604fd7]
  - @takumi-rs/core@1.8.7
  - @takumi-rs/helpers@1.8.7
  - @takumi-rs/wasm@1.8.7

## 1.8.6

### Patch Changes

- @takumi-rs/core@1.8.6
- @takumi-rs/wasm@1.8.6
- @takumi-rs/helpers@1.8.6

## 1.8.5

### Patch Changes

- @takumi-rs/core@1.8.5
- @takumi-rs/wasm@1.8.5
- @takumi-rs/helpers@1.8.5

## 1.8.4

### Patch Changes

- @takumi-rs/core@1.8.4
- @takumi-rs/wasm@1.8.4
- @takumi-rs/helpers@1.8.4

## 1.8.3

### Patch Changes

- Updated dependencies [bfc6e55]
  - @takumi-rs/core@1.8.3
  - @takumi-rs/wasm@1.8.3
  - @takumi-rs/helpers@1.8.3

## 1.8.2

### Patch Changes

- Updated dependencies [041e5fd]
  - @takumi-rs/wasm@1.8.2
  - @takumi-rs/core@1.8.2
  - @takumi-rs/helpers@1.8.2

## 1.8.1

### Patch Changes

- 55b058d: Disable default fonts in the managed renderer when custom fonts are provided, matching the renderer constructor behavior.
- Updated dependencies [55b058d]
  - @takumi-rs/wasm@1.8.1
  - @takumi-rs/core@1.8.1
  - @takumi-rs/helpers@1.8.1

## 1.8.0

### Patch Changes

- Updated dependencies [ae2c9aa]
  - @takumi-rs/core@1.8.0
  - @takumi-rs/wasm@1.8.0
  - @takumi-rs/helpers@1.8.0

## 1.7.0

### Patch Changes

- 89a3088: Route Deno to the WASM bindings instead of the native addon
- 56579a2: Re-export `FontLoader`, `FontLoaderSync`, `ImageSourceLoader`, and `ImageSourceLoaderSync` from the package root
- 89a3088: Honor `AbortSignal` on the WASM render path
- Updated dependencies [b908a4d]
- Updated dependencies [4748c22]
- Updated dependencies [42d0d03]
- Updated dependencies [80e29da]
  - @takumi-rs/helpers@1.7.0
  - @takumi-rs/core@1.7.0
  - @takumi-rs/wasm@1.7.0

## 1.6.0

### Patch Changes

- @takumi-rs/core@1.6.0
- @takumi-rs/wasm@1.6.0
- @takumi-rs/helpers@1.6.0

## 1.5.1

### Patch Changes

- @takumi-rs/core@1.5.1
- @takumi-rs/wasm@1.5.1
- @takumi-rs/helpers@1.5.1

## 1.5.0

### Patch Changes

- @takumi-rs/core@1.5.0
- @takumi-rs/wasm@1.5.0
- @takumi-rs/helpers@1.5.0

## 1.4.1

### Patch Changes

- d6936e5: Expose `takumi-js/helpers/html` subpath export
  - @takumi-rs/core@1.4.1
  - @takumi-rs/wasm@1.4.1
  - @takumi-rs/helpers@1.4.1

## 1.4.0

### Patch Changes

- Updated dependencies [e83ab19]
- Updated dependencies [1d5daed]
  - @takumi-rs/helpers@1.4.0
  - @takumi-rs/core@1.4.0
  - @takumi-rs/wasm@1.4.0

## 1.3.0

### Patch Changes

- @takumi-rs/core@1.3.0
- @takumi-rs/wasm@1.3.0
- @takumi-rs/helpers@1.3.0

## 1.2.1

### Patch Changes

- @takumi-rs/core@1.2.1
- @takumi-rs/wasm@1.2.1
- @takumi-rs/helpers@1.2.1

## 1.2.0

### Patch Changes

- @takumi-rs/core@1.2.0
- @takumi-rs/wasm@1.2.0
- @takumi-rs/helpers@1.2.0

## 1.1.2

### Patch Changes

- @takumi-rs/core@1.1.2
- @takumi-rs/wasm@1.1.2
- @takumi-rs/helpers@1.1.2

## 1.1.1

### Patch Changes

- @takumi-rs/core@1.1.1
- @takumi-rs/wasm@1.1.1
- @takumi-rs/helpers@1.1.1

## 1.1.0

### Patch Changes

- @takumi-rs/core@1.1.0
- @takumi-rs/wasm@1.1.0
- @takumi-rs/helpers@1.1.0

## 1.0.16

### Patch Changes

- @takumi-rs/core@1.0.16
- @takumi-rs/wasm@1.0.16
- @takumi-rs/helpers@1.0.16

## 1.0.15

### Patch Changes

- 3f96f48: Remove `ReadableStream.type` param
  - @takumi-rs/core@1.0.15
  - @takumi-rs/wasm@1.0.15
  - @takumi-rs/helpers@1.0.15

## 1.0.14

### Patch Changes

- 6323299: Add `RenderInput` type, support passing Node
  - @takumi-rs/core@1.0.14
  - @takumi-rs/wasm@1.0.14
  - @takumi-rs/helpers@1.0.14

## 1.0.13

### Patch Changes

- ccfaff3: Removed `Promise.withResolvers` usage to be compatibable with older Node.js
  - @takumi-rs/core@1.0.13
  - @takumi-rs/wasm@1.0.13
  - @takumi-rs/helpers@1.0.13

## 1.0.12

### Patch Changes

- @takumi-rs/core@1.0.12
- @takumi-rs/wasm@1.0.12
- @takumi-rs/helpers@1.0.12

## 1.0.11

### Patch Changes

- @takumi-rs/core@1.0.11
- @takumi-rs/wasm@1.0.11
- @takumi-rs/helpers@1.0.11

## 1.0.10

### Patch Changes

- @takumi-rs/core@1.0.10
- @takumi-rs/wasm@1.0.10
- @takumi-rs/helpers@1.0.10

## 1.0.9

### Patch Changes

- @takumi-rs/core@1.0.9
- @takumi-rs/wasm@1.0.9
- @takumi-rs/helpers@1.0.9

## 1.0.8

### Patch Changes

- Updated dependencies [8886c01]
- Updated dependencies [b287c43]
  - @takumi-rs/helpers@1.0.8
  - @takumi-rs/core@1.0.8
  - @takumi-rs/wasm@1.0.8

## 1.0.7

### Patch Changes

- 6e9b163: Fix stack overflow when inline-block presented
  - @takumi-rs/core@1.0.7
  - @takumi-rs/wasm@1.0.7
  - @takumi-rs/helpers@1.0.7

## 1.0.6

### Patch Changes

- @takumi-rs/core@1.0.6
- @takumi-rs/wasm@1.0.6
- @takumi-rs/helpers@1.0.6

## 1.0.5

### Patch Changes

- d113fb5: Fix HTML not decoded
- Updated dependencies [d113fb5]
  - @takumi-rs/helpers@1.0.5
  - @takumi-rs/core@1.0.5
  - @takumi-rs/wasm@1.0.5

## 1.0.4

### Patch Changes

- @takumi-rs/core@1.0.4
- @takumi-rs/wasm@1.0.4
- @takumi-rs/helpers@1.0.4

## 1.0.3

### Patch Changes

- @takumi-rs/core@1.0.3
- @takumi-rs/wasm@1.0.3
- @takumi-rs/helpers@1.0.3

## 1.0.2

### Patch Changes

- @takumi-rs/core@1.0.2
- @takumi-rs/wasm@1.0.2
- @takumi-rs/helpers@1.0.2

## 1.0.1

### Patch Changes

- 0401db2: Fix `fonts` not accepting Node.js `Buffer`
  - @takumi-rs/core@1.0.1
  - @takumi-rs/wasm@1.0.1
  - @takumi-rs/helpers@1.0.1

## 1.0.0

### Major Changes

- 30e06f9: Release all-in-one package

### Minor Changes

- f637f3b: Set default emoji source to "twemoji"
- 1373f0a: Support `ico` format

### Patch Changes

- d8e5e75: Set default `ImageResponse` format to png
- 1a4c366: Avoid importing wasm binary in Node environment
- f94f541: Fix wasm initialization
- ddb8245: Fix edge runtime check
- 32b38c3: Fix readme logo
- Updated internal dependencies
  - @takumi-rs/wasm@1.0.0
  - @takumi-rs/helpers@1.0.0
  - @takumi-rs/core@1.0.0

## 1.0.0-rc.17

### Patch Changes

- Updated dependencies [6767ad9]
  - @takumi-rs/helpers@1.0.0-rc.17
  - @takumi-rs/core@1.0.0-rc.17
  - @takumi-rs/wasm@1.0.0-rc.17

## 1.0.0-rc.16

### Patch Changes

- d8e5e75: Set default `ImageResponse` format to png
  - @takumi-rs/core@1.0.0-rc.16
  - @takumi-rs/wasm@1.0.0-rc.16
  - @takumi-rs/helpers@1.0.0-rc.16

## 1.0.0-rc.15

### Patch Changes

- 1a4c366: Avoid importing wasm binary in Node environment
  - @takumi-rs/core@1.0.0-rc.15
  - @takumi-rs/wasm@1.0.0-rc.15
  - @takumi-rs/helpers@1.0.0-rc.15

## 1.0.0-rc.14

### Patch Changes

- Updated dependencies [eb34add]
  - @takumi-rs/helpers@1.0.0-rc.14
  - @takumi-rs/core@1.0.0-rc.14
  - @takumi-rs/wasm@1.0.0-rc.14

## 1.0.0-rc.13

### Patch Changes

- @takumi-rs/core@1.0.0-rc.13
- @takumi-rs/wasm@1.0.0-rc.13
- @takumi-rs/helpers@1.0.0-rc.13

## 1.0.0-rc.12

### Patch Changes

- @takumi-rs/core@1.0.0-rc.12
- @takumi-rs/wasm@1.0.0-rc.12
- @takumi-rs/helpers@1.0.0-rc.12

## 1.0.0-rc.11

### Patch Changes

- Updated dependencies [b2e304a]
- Updated dependencies [b2e304a]
  - @takumi-rs/helpers@1.0.0-rc.11
  - @takumi-rs/core@1.0.0-rc.11
  - @takumi-rs/wasm@1.0.0-rc.11

## 1.0.0-rc.10

### Patch Changes

- Updated dependencies [cc9e63c]
  - @takumi-rs/helpers@1.0.0-rc.10
  - @takumi-rs/core@1.0.0-rc.10
  - @takumi-rs/wasm@1.0.0-rc.10

## 1.0.0-rc.9

### Patch Changes

- @takumi-rs/core@1.0.0-rc.9
- @takumi-rs/wasm@1.0.0-rc.9
- @takumi-rs/helpers@1.0.0-rc.9

## 1.0.0-rc.8

### Patch Changes

- ddb8245: Fix edge runtime check
  - @takumi-rs/core@1.0.0-rc.8
  - @takumi-rs/wasm@1.0.0-rc.8
  - @takumi-rs/helpers@1.0.0-rc.8

## 1.0.0-rc.7

### Patch Changes

- f94f541: Fix wasm initialization
  - @takumi-rs/core@1.0.0-rc.7
  - @takumi-rs/wasm@1.0.0-rc.7
  - @takumi-rs/helpers@1.0.0-rc.7

## 1.0.0-rc.6

### Minor Changes

- f637f3b: Set default emoji source to "twemoji"

### Patch Changes

- @takumi-rs/core@1.0.0-rc.6
- @takumi-rs/wasm@1.0.0-rc.6
- @takumi-rs/helpers@1.0.0-rc.6

## 1.0.0-rc.5

### Patch Changes

- @takumi-rs/core@1.0.0-rc.5
- @takumi-rs/wasm@1.0.0-rc.5
- @takumi-rs/helpers@1.0.0-rc.5

## 1.0.0-rc.4

### Patch Changes

- Updated dependencies [7ff886b]
- Updated dependencies [7ff886b]
  - @takumi-rs/helpers@1.0.0-rc.4
  - @takumi-rs/core@1.0.0-rc.4
  - @takumi-rs/wasm@1.0.0-rc.4

## 1.0.0-rc.3

### Patch Changes

- Updated dependencies [bc6243a]
- Updated dependencies [532bc96]
  - @takumi-rs/wasm@1.0.0-rc.3
  - @takumi-rs/core@1.0.0-rc.3
  - @takumi-rs/helpers@1.0.0-rc.3

## 1.0.0-rc.2

### Patch Changes

- Updated dependencies [26b5557]
  - @takumi-rs/core@1.0.0-rc.2
  - @takumi-rs/wasm@1.0.0-rc.2
  - @takumi-rs/helpers@1.0.0-rc.2

## 1.0.0-rc.1

### Patch Changes

- 32b38c3: Fix readme logo
  - @takumi-rs/core@1.0.0-rc.1
  - @takumi-rs/wasm@1.0.0-rc.1
  - @takumi-rs/helpers@1.0.0-rc.1

## 1.0.0-rc.0

### Major Changes

- 30e06f9: Release all-in-one package

### Patch Changes

- @takumi-rs/core@1.0.0-rc.0
- @takumi-rs/wasm@1.0.0-rc.0
- @takumi-rs/helpers@1.0.0-rc.0
