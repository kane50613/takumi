import type { PaintOptions, PaintTree } from "@takumi-rs/wasm/paint";
import type { RenderInput } from "@takumi-rs/bindings-js";
import type { BackendRenderer } from "../backend/types";
import { renderers, type WasmRendererChoice } from "../portable";
import type { Renderer } from "../renderer";

export {
  defaultFallbacks,
  fontFromUrl,
  googleFonts,
  html,
  isTakumiError,
  TakumiError,
} from "@takumi-rs/bindings-js/tools";
export type {
  CssInput,
  DefaultFallbacksOptions,
  Fallback,
  FallbackAsset,
  FallbacksLoader,
  RenderInput,
  StrictOption,
  TakumiWarning,
} from "@takumi-rs/bindings-js/tools";
export type { FontLoader } from "@takumi-rs/core";
export { cache, createRenderer } from "../portable";
export type { Renderer, RendererOptions } from "../renderer";
export type { WasmRendererChoice, WasmRendererOptions } from "../portable";
export type {
  BlendMode,
  BoxNode,
  ColorStop,
  CornerRadii,
  DecodedImage as ImageSource,
  Drawable,
  Effects,
  ElementInfo,
  Filter,
  Font,
  Glyph,
  Gradient,
  IgnoredDeclaration,
  ImageNode,
  ImagePaint,
  Matrix,
  Paint,
  PaintNode,
  PaintOptions,
  PaintStep,
  PaintTree,
  Point,
  Rect,
  Rgba,
  Role,
  Sampling,
  SerializedPaintTree,
  Shape,
  Spread,
  Stroke,
  TextNode,
  TextRun,
} from "@takumi-rs/wasm/paint";

/** The paint function of `@takumi-rs/wasm/paint`, which paints on a renderer the backend made. */
type PaintBackend = {
  paint(renderer: BackendRenderer, node: RenderInput, options?: PaintOptions): Promise<PaintTree>;
};

/** The entry's choice of binary, and of renderer: one `createRenderer` made, else the shared one. */
export type PaintRendererChoice = WasmRendererChoice & {
  /** A renderer from `createRenderer`, whose fonts and cache the tree shares with its images. */
  renderer?: Renderer<Record<never, never>>;
};

/**
 * Lays out a render input and returns what painting it would draw, on the WebAssembly renderer
 * `takumi-js/wasm` renders images on, or on `renderer`, so the two share fonts, caches, and memory.
 *
 * @example
 * ```tsx
 * import { createRenderer, paint } from "takumi-js/paint";
 *
 * const tree = await paint(<div tw="text-6xl">Hello</div>, { width: 1200, height: 630 });
 *
 * using renderer = createRenderer({ fonts: ["https://example.com/Inter.woff2"] });
 * const own = await paint(<p>Hello</p>, { renderer });
 * ```
 */
export function paint(
  node: RenderInput,
  options?: PaintOptions & PaintRendererChoice,
): Promise<PaintTree> {
  // Its own entry, so a render that never paints never loads the paint chunk.
  return renderers.use(options?.renderer, options?.module, async (renderer) => {
    const backend: PaintBackend = await import("@takumi-rs/wasm/paint");

    return backend.paint(renderer, node, options);
  });
}
