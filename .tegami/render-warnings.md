---
packages:
  takumi-core: minor
  takumi-raster: minor
  takumi-svg: minor
  "@takumi-rs/helpers": minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-js: minor
  takumi-pdf: minor
  takumi-paint: minor
---

# Collect warnings from one render with `onWarning`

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

#### Migration

The Rust backends now take a warning list. Pass the same list through HTML parsing, layout and rendering to collect warnings for one document. The entry points in `takumi` keep their signatures.

```diff
+use takumi_core::diagnostics::Warnings;
-let pdf = takumi_pdf::render(options)?;
+let (pdf, warnings) = Warnings::collect(|warnings| takumi_pdf::render(options, warnings));
+let pdf = pdf?;
```

Pass the list to `render`, `render_document`, `measure`, `needs`, `render_animation`, `write_animation`, `uncovered_characters`, `parse_html`, `paint_tree` and `paint_tree_needs` as the last argument. For `render_pages`, pass it before the page callback. A standalone `BoxStyle` owns a fresh list. Call `context.resources.warnings().take()` to read it or pass an existing list with `.warnings(warnings.clone())`.

For an animated image, replace `frame_at_time_covering(time, width, height, scaling)` with `sample(time, width, height, scaling, None, warnings).0`. The second tuple item gives the time of the next frame.
