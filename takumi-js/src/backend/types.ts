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
import type { Reported } from "@takumi-rs/bindings-js";
import type { ElementTree } from "@takumi-rs/bindings-js/tools";

export type RenderedImage = Buffer<ArrayBuffer> | Uint8Array<ArrayBuffer>;

/**
 * The calls Takumi makes on a renderer. The sources are `unknown` and the calls are methods, so
 * that the native and the WebAssembly renderer both fit.
 */
export type BackendRenderer = {
  render(
    source: unknown,
    options: RenderOptions & { report: true },
  ): Promise<Reported<RenderedImage>>;
  render(source: unknown, options: RenderOptions): Promise<RenderedImage>;
  renderSvg(
    source: unknown,
    options: SvgRenderOptions & { report: true },
  ): Promise<Reported<string>>;
  renderSvg(source: unknown, options: SvgRenderOptions): Promise<string>;
  measure(
    source: unknown,
    options: RenderOptions & { report: true },
  ): Promise<Reported<MeasuredNode>>;
  measure(source: unknown, options: RenderOptions): Promise<MeasuredNode>;
  renderAnimation(
    options: RenderAnimationOptions & { report: true },
  ): Promise<Reported<RenderedImage>>;
  renderAnimation(options: RenderAnimationOptions): Promise<RenderedImage>;
  registerFont(font: FontLoader): Promise<unknown>;
  clearCache(kind?: CacheKind): void;
  cacheStats(): CacheStats;
  /** Releases the WebAssembly memory a renderer holds. The native renderer has none to release. */
  free?(): void;
};

/** The bindings a renderer needs, from the backend an entry point loads. */
export type Backend = {
  Renderer: new (options?: RendererOptions) => BackendRenderer;
  fromHtml(html: string): ElementTree;
};
