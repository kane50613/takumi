import type { PaintOptions, PaintTree } from "@takumi-rs/wasm/paint";
import type { RenderInput } from "@takumi-rs/bindings-js";
import { RendererProvider } from "../backend/renderer";
import { loadBackend } from "../backend/wasm";
import type { BackendModule } from "../backend/wasm-init";
import type { BackendRenderer } from "../backend/types";
import { sharedProvider, type WasmRendererChoice, type WasmRendererOptions } from "../portable";
import { type Owned, ownedBy } from "../renderer";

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
export { cache } from "../portable";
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

/** Paints `node` on the renderer `provider` gives, whose binary `module` picks. */
function paintOn(
  provider: RendererProvider<BackendModule>,
  node: RenderInput,
  options: (PaintOptions & WasmRendererChoice) | undefined,
  module: BackendModule | undefined,
): Promise<PaintTree> {
  // Its own entry, so a render that never paints never loads the paint chunk.
  return provider.use(module, async (renderer) => {
    const backend: PaintBackend = await import("@takumi-rs/wasm/paint");

    return backend.paint(renderer, node, options);
  });
}

/** A painter that owns its fonts, cache, and memory, apart from the one `paint` shares. */
export type Renderer = Owned & {
  /** Lays out a render input and returns what painting it would draw. */
  paint(node: RenderInput, options?: PaintOptions): Promise<PaintTree>;
};

/**
 * A painter with its own fonts, cache, and memory, apart from the one {@link paint} shares.
 *
 * @example
 * ```tsx
 * import { createRenderer } from "takumi-js/paint";
 *
 * using renderer = createRenderer({ fonts: ["https://example.com/Inter.woff2"] });
 * const tree = await renderer.paint(<div tw="text-6xl">Hello</div>);
 * ```
 */
export function createRenderer(options?: WasmRendererOptions): Renderer {
  const provider = new RendererProvider<BackendModule>(loadBackend, options?.fonts);

  return {
    paint: (node, paintOptions) => paintOn(provider, node, paintOptions, options?.module),
    ...ownedBy(provider, options),
  };
}

/**
 * Lays out a render input and returns what painting it would draw, on the WebAssembly renderer
 * `takumi-js/wasm` renders images on, so the two share fonts, caches, and memory.
 *
 * @example
 * ```tsx
 * import { paint } from "takumi-js/paint";
 *
 * const tree = await paint(<div tw="text-6xl">Hello</div>, { width: 1200, height: 630 });
 * ```
 */
export function paint(
  node: RenderInput,
  options?: PaintOptions & WasmRendererChoice,
): Promise<PaintTree> {
  return paintOn(sharedProvider, node, options, options?.module);
}
