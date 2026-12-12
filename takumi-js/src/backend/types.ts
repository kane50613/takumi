import type {
  CacheKind,
  CacheStats,
  MeasuredNode,
  Node,
  PrepareAnimationOptions,
  PreparedRenderOptions,
  PrepareOptions,
  RendererOptions,
} from "@takumi-rs/core";
import type { Reported } from "@takumi-rs/bindings-js";

export type RenderedImage = Buffer<ArrayBuffer> | Uint8Array<ArrayBuffer>;

type Signal = { signal?: AbortSignal };

/**
 * The calls Takumi makes on a renderer. The prepared handles are `unknown` and the calls are
 * methods, so that the native and the WebAssembly renderer both fit.
 */
export type BackendRenderer = {
  prepare(source: Node | string, options: PrepareOptions): Promise<unknown>;
  prepareAnimation(options: PrepareAnimationOptions): Promise<unknown>;
  render(
    source: unknown,
    options: PreparedRenderOptions & { report: true },
  ): Promise<Reported<RenderedImage>>;
  render(source: unknown, options: PreparedRenderOptions): Promise<RenderedImage>;
  renderSvg(source: unknown, options: Signal & { report: true }): Promise<Reported<string>>;
  renderSvg(source: unknown, options: Signal): Promise<string>;
  measure(source: unknown, options: Signal & { report: true }): Promise<Reported<MeasuredNode>>;
  measure(source: unknown, options: Signal): Promise<MeasuredNode>;
  renderAnimation(
    animation: unknown,
    options: Signal & { report: true },
  ): Promise<Reported<RenderedImage>>;
  renderAnimation(animation: unknown, options: Signal): Promise<RenderedImage>;
  clearCache(kind?: CacheKind): void;
  cacheStats(): CacheStats;
};

/** The bindings a renderer needs, from the backend an entry point loads. */
export type Backend = { Renderer: new (options?: RendererOptions) => BackendRenderer };
