import {
  type Cache,
  type CssInput,
  type FallbacksLoader,
  type FontLoader,
  type RenderImagesInput,
  type RenderInput,
  resolveDocument,
  runJob,
  type SharedCacheOptions,
  sheetsOf,
  splitExtras,
  toNativeSource,
  WasmRenderer,
} from "@takumi-rs/bindings-js";
import {
  Painter as PainterInternal,
  type RegisteredFamily,
  type RendererOptions as BindingRendererOptions,
  RenderedPaint,
} from "../pkg/takumi_paint_wasm";
import { type PaintTree, PaintTreeView } from "./tree";
import { type WasmRendererChoice, type WasmRendererOptions, wasm } from "./wasm";

export type { WasmRendererChoice, WasmRendererOptions } from "./wasm";

export type { FontLoader, RenderImagesInput } from "@takumi-rs/bindings-js";
export type {
  DefaultFallbacksOptions,
  Fallback,
  FallbackAsset,
  FallbacksLoader,
} from "@takumi-rs/bindings-js";
export { defaultFallbacks } from "@takumi-rs/bindings-js";
export * from "@takumi-rs/bindings-js/tools";
export type {
  BlendMode,
  CacheMode,
  CacheOptions,
  ColorStop,
  CornerRadii,
  ElementInfo,
  Filter,
  Glyph,
  Gradient,
  IgnoredDeclaration,
  ImagePaint,
  ImageSource,
  Matrix,
  Paint,
  Point,
  Rect,
  RegisteredFace,
  RegisteredFamily,
  Rgba,
  Role,
  Sampling,
  Shape,
  Spread,
  Stroke,
} from "../pkg/takumi_paint_wasm";
export type {
  BoxNode,
  Drawable,
  Effects,
  Font,
  ImageNode,
  PaintNode,
  PaintStep,
  PaintTree,
  SerializedPaintTree,
  TextNode,
  TextRun,
} from "./tree";

/** Options for `createRenderer`. */
export type RendererOptions = Omit<BindingRendererOptions, "cache"> & {
  /** The cache the renderer keeps across paints, as `cache.configure` sets it. */
  cache?: SharedCacheOptions;
  /** Fonts every paint can use, registered once the renderer starts and kept until it is disposed. */
  fonts?: FontLoader[];
};

/** Options for `paint`. */
export type PaintOptions = {
  /** Canvas width in device pixels. Omit to size the canvas to the content. */
  width?: number;
  /** Canvas height in device pixels. Omit to size the canvas to the content. */
  height?: number;
  /** Device pixels per CSS px; scales every CSS length. @default 1 */
  devicePixelRatio?: number;
  /** Fonts to register before layout, deduped against earlier registrations. */
  fonts?: FontLoader[];
  /** Images to use as they are, keyed by the `src` nodes reference them with, and how to fetch the rest. */
  images?: RenderImagesInput;
  /** CSS to apply before layout: stylesheet text, or rules written as objects. */
  css?: CssInput | readonly CssInput[];
  /** Per-render font stack: ordered family names used as the fallback chain. */
  fontFamilies?: string[];
  /** Default BCP-47 language tag applied to the root. */
  lang?: string;
  /**
   * The scheme `prefers-color-scheme` matches, and the one `light-dark()` picks on elements
   * whose `color-scheme` lists it.
   * @default "light"
   */
  colorScheme?: "light" | "dark";
  /** Returns fonts and images for the graphemes no font of the document draws. */
  loadFallbacks?: FallbacksLoader;
  /** Stops the paint before it reads the document. */
  signal?: AbortSignal;
};

/** What the wasm side reads `input` as: HTML as written, a tree as JSON when it can, or JSX rendered. */
async function resolveNode(input: RenderInput): Promise<unknown> {
  return toNativeSource(await resolveDocument(input));
}

class Session extends WasmRenderer<RegisteredFamily, PainterInternal> {
  private readonly source: WasmRendererChoice["module"];

  constructor({ fonts, module, cache, ...options }: WasmRendererOptions = {}) {
    super(
      wasm,
      (cacheOptions) => new PainterInternal({ ...options, cache: cacheOptions }),
      fonts,
      cache,
    );
    this.source = module;
  }

  async paint(
    node: RenderInput,
    { module, ...options }: PaintOptions & WasmRendererChoice = {},
  ): Promise<PaintTree> {
    const { inner, fonts } = await this.ready(module ?? this.source);
    const {
      extras,
      layout: { css, ...rest },
    } = splitExtras(options);
    const main = await resolveNode(node);
    const layout = { ...rest, css: sheetsOf(css, []) };
    const { output: painted } = await runJob(
      fonts,
      extras,
      inner,
      (plan, images) => inner.begin(main, { ...layout, images }, plan),
      isPainted,
    );

    return new PaintTreeView(painted.tree(), painted);
  }
}

/** Whether `output` is a painted tree. */
function isPainted(output: unknown): output is RenderedPaint {
  return output instanceof RenderedPaint;
}

/** A renderer that owns its fonts, cache, and memory, apart from the one `paint` shares. */
export type Renderer = {
  /** The renderer's cache. */
  readonly cache: Cache;
  /** Lays out a render input and returns what painting it would draw. */
  paint(node: RenderInput, options?: PaintOptions): Promise<PaintTree>;
  /** Releases the renderer's fonts and memory. A paint after this rejects. */
  dispose(): void;
  [Symbol.dispose](): void;
};

/**
 * A renderer with its own fonts and memory, apart from the one {@link paint} shares. `dispose`
 * releases its WebAssembly memory.
 *
 * @example
 * ```tsx
 * import { createRenderer } from "takumi-paint";
 *
 * using renderer = createRenderer({ fonts: ["https://example.com/Inter.woff2"] });
 * const tree = await renderer.paint(<div tw="text-6xl">Hello</div>);
 * ```
 */
export function createRenderer(options?: WasmRendererOptions): Renderer {
  const session = new Session(options);
  const dispose = () => session.free();

  return {
    paint: (node, paintOptions) => session.paint(node, paintOptions),
    cache: session.cache,
    dispose,
    [Symbol.dispose]: dispose,
  };
}

const shared = new Session();

/** The cache of the renderer {@link paint} shares. */
export const cache: Cache = shared.cache;

/** Lays out a render input and returns what painting it would draw, on a shared renderer. */
export function paint(
  node: RenderInput,
  options?: PaintOptions & WasmRendererChoice,
): Promise<PaintTree> {
  return shared.paint(node, options);
}
