import type {
  CacheKind,
  CacheStats,
  FontLoader,
  MeasuredNode,
  RenderAnimationOptions,
  RendererOptions,
  RenderOptions,
  SvgRenderOptions,
} from "@takumi-rs/core";
import type { RenderInput } from "@takumi-rs/bindings-js";
import type {
  MeasuredSize,
  MeasureOptions,
  RenderOptions as PdfRenderOptions,
} from "@takumi-rs/bindings-js/pdf";
import type { ElementTree } from "@takumi-rs/bindings-js/tools";
import type { PaintOptions, PaintTree } from "@takumi-rs/wasm/paint";

export type RenderedImage = Buffer<ArrayBuffer> | Uint8Array<ArrayBuffer>;

/**
 * The calls Takumi makes on a renderer. The sources are `unknown` and the calls are methods, so
 * that the native and the WebAssembly renderer both fit.
 */
export type BackendRenderer = {
  render(source: unknown, options: RenderOptions): Promise<RenderedImage>;
  renderSvg(source: unknown, options: SvgRenderOptions): Promise<string>;
  measure(source: unknown, options: RenderOptions): Promise<MeasuredNode>;
  renderAnimation(options: RenderAnimationOptions): Promise<RenderedImage>;
  registerFont(font: FontLoader): Promise<unknown>;
  clearCache(kind?: CacheKind): void;
  cacheStats(): CacheStats;
  /** Releases the WebAssembly memory a renderer holds. The native renderer has none to release. */
  free?(): void;
};

/** The bindings a renderer needs, from the backend the build loads. */
export type Backend = {
  Renderer: new (options?: RendererOptions) => BackendRenderer;
  fromHtml(html: string): ElementTree;
};

/** The PDF functions of a backend, which render on a renderer it made. */
export type PdfBackend = {
  renderPdf(
    renderer: BackendRenderer,
    node: RenderInput,
    options?: PdfRenderOptions,
  ): Promise<Uint8Array<ArrayBuffer>>;
  measurePdf(
    renderer: BackendRenderer,
    node: RenderInput,
    options?: MeasureOptions,
  ): Promise<MeasuredSize>;
};

/** The paint function of `@takumi-rs/wasm/paint`, which paints on a renderer that binding made. */
export type PaintBackend = {
  paint(renderer: BackendRenderer, node: RenderInput, options?: PaintOptions): Promise<PaintTree>;
};
