import {
  fromHtml as fromHtmlInternal,
  Renderer as RendererInternal,
  type CacheKind,
  type CacheStats,
  type MeasuredNode,
  type RegisteredFamily,
  type RendererOptions,
  type RenderAnimationOptions as RenderAnimationOptionsInternal,
  type RenderOptions as RenderOptionsInternal,
  type SvgRenderOptions as SvgRenderOptionsInternal,
} from "../pkg/takumi_wasm";

export * from "../pkg/takumi_wasm";
export { default, default as init } from "../pkg/takumi_wasm";
export { type Chunk, type ChunkSource, loadChunk, readChunksWith } from "./chunks";

import { bind } from "./binding";
import { loadChunk, loadDefaultFont } from "./chunks";

import {
  defaultDownloadsBytes,
  FontRegistry,
  isBytes,
  isText,
  jobFontBackend,
  runJob,
  splitExtras,
  throwingCoded,
  toNativeSource,
} from "@takumi-rs/bindings-js";
import type {
  Reported,
  BackendAnimationOptions,
  BackendRenderOptions,
  BackendSvgOptions,
  FontLoader,
  RegisteredFamilyLike,
} from "@takumi-rs/bindings-js";
import type { Child, ElementTree, JsxChild } from "@takumi-rs/bindings-js/tools";

export type {
  AnimationOutputFormatOptions,
  FontLoader,
  ImageLoader,
  OutputFormatOptions,
  RenderImagesInput,
} from "@takumi-rs/bindings-js";
export type {
  DefaultFallbacksOptions,
  Fallback,
  FallbackAsset,
  FallbacksLoader,
} from "@takumi-rs/bindings-js";
export { defaultFallbacks } from "@takumi-rs/bindings-js";
export * from "@takumi-rs/bindings-js/tools";

// A Worker has 128 MiB for everything, so downloads keep less than in Node.js.
defaultDownloadsBytes(16 * 1024 * 1024);

export type RenderOptions = BackendRenderOptions<RenderOptionsInternal>;
export type RenderAnimationOptions = BackendAnimationOptions<RenderAnimationOptionsInternal>;
export type SvgRenderOptions = BackendSvgOptions<SvgRenderOptionsInternal>;

/** Loads the chunk that draws and encodes images, which every image job runs. */
const loadRaster = () => loadChunk("raster", () => import("@takumi-rs/wasm/chunks/raster"));

/** Loads the font a render falls back to, which the core binary leaves out. */
const loadGeist = () => loadDefaultFont(() => import("@takumi-rs/wasm/chunks/font"));

/** Whether `output` is a measured node. */
function isMeasured(output: unknown): output is MeasuredNode {
  return typeof output === "object" && output !== null && "runs" in output;
}

/** Parses HTML into the element tree a render reads back, as `render` parses an HTML source. */
export function fromHtml(html: string): ElementTree {
  return throwingCoded(() => fromHtmlInternal(html));
}

export class Renderer {
  private inner: RendererInternal;
  private fonts: FontRegistry<RegisteredFamily>;

  constructor(options?: RendererOptions) {
    this.inner = throwingCoded(() => new RendererInternal(options));
    this.fonts = new FontRegistry(jobFontBackend(this.inner, loadGeist));
    bind(this, { inner: this.inner, fonts: this.fonts });
  }

  render(
    source: Child | JsxChild[],
    options: RenderOptions & { report: true },
  ): Promise<Reported<Uint8Array<ArrayBuffer>>>;
  render(source: Child | JsxChild[], options?: RenderOptions): Promise<Uint8Array<ArrayBuffer>>;
  async render(
    source: Child | JsxChild[],
    options: RenderOptions = {},
  ): Promise<Uint8Array<ArrayBuffer> | Reported<Uint8Array<ArrayBuffer>>> {
    const reported = await this.run(source, options, "image", isBytes);

    return options.report ? reported : reported.output;
  }

  renderAsDataUrl(
    source: Child | JsxChild[],
    options: RenderOptions & { report: true },
  ): Promise<Reported<string>>;
  renderAsDataUrl(source: Child | JsxChild[], options?: RenderOptions): Promise<string>;
  async renderAsDataUrl(
    source: Child | JsxChild[],
    options: RenderOptions = {},
  ): Promise<string | Reported<string>> {
    const reported = await this.run(source, options, "dataUrl", isText);

    return options.report ? reported : reported.output;
  }

  renderSvg(
    source: Child | JsxChild[],
    options: SvgRenderOptions & { report: true },
  ): Promise<Reported<string>>;
  renderSvg(source: Child | JsxChild[], options?: SvgRenderOptions): Promise<string>;
  async renderSvg(
    source: Child | JsxChild[],
    options: SvgRenderOptions = {},
  ): Promise<string | Reported<string>> {
    await loadChunk("svg", () => import("@takumi-rs/wasm/chunks/svg"));
    const reported = await this.run(source, options, "svg", isText);

    return options.report ? reported : reported.output;
  }

  measure(
    source: Child | JsxChild[],
    options: RenderOptions & { report: true },
  ): Promise<Reported<MeasuredNode>>;
  measure(source: Child | JsxChild[], options?: RenderOptions): Promise<MeasuredNode>;
  async measure(
    source: Child | JsxChild[],
    options: RenderOptions = {},
  ): Promise<MeasuredNode | Reported<MeasuredNode>> {
    const reported = await this.run(source, options, "measure", isMeasured);

    return options.report ? reported : reported.output;
  }

  renderAnimation(
    options: RenderAnimationOptions & { report: true },
  ): Promise<Reported<Uint8Array<ArrayBuffer>>>;
  renderAnimation(options: RenderAnimationOptions): Promise<Uint8Array<ArrayBuffer>>;
  async renderAnimation(
    options: RenderAnimationOptions,
  ): Promise<Uint8Array<ArrayBuffer> | Reported<Uint8Array<ArrayBuffer>>> {
    const {
      extras,
      layout: { scenes, ...layout },
    } = splitExtras(options);
    const sources = scenes.map((scene) => ({ ...scene, node: toNativeSource(scene.node) }));

    await loadRaster();

    const reported = await runJob(
      this.fonts,
      extras,
      this.inner,
      (plan, images) => this.inner.beginAnimation({ ...layout, scenes: sources, images }, plan),
      isBytes,
    );

    return options.report ? reported : reported.output;
  }

  /** Renders `source` under `options` as `output`, fetching what it draws. */
  private async run<T>(
    source: Child | JsxChild[],
    options: RenderOptions | SvgRenderOptions,
    output: "image" | "dataUrl" | "svg" | "measure",
    isOutput: (output: unknown) => output is T,
  ): Promise<Reported<T>> {
    const { extras, layout } = splitExtras(options);
    const native = toNativeSource(source);

    await loadRaster();

    return runJob(
      this.fonts,
      extras,
      this.inner,
      (plan, images) => this.inner.begin(native, { ...layout, images }, plan, output),
      isOutput,
    );
  }

  registerFont(font: FontLoader): Promise<RegisteredFamily[]> {
    return this.fonts.register(font);
  }

  /**
   * Removes every face registered under the family `name`, from any `registerFont` call and each
   * `unicodeRange` subset alike; returns whether it had any. Takes a family `registerFont` returned
   * as well. A later render that lists one of its fonts registers it again.
   */
  unregisterFont(family: RegisteredFamilyLike): boolean {
    return this.inner.unregisterFont(family.name);
  }

  /** What the renderer's caches hold and how their lookups went since it was created. */
  cacheStats(): CacheStats {
    return this.inner.cacheStats();
  }

  /** Drops what the cache holds of `kind`, or everything but font files. Registered fonts stay. */
  clearCache(kind?: CacheKind): void {
    throwingCoded(() => this.inner.clearCache(kind));
  }

  /** Removes every registered font, leaving the bundled fallback font. */
  clearFonts(): void {
    this.inner.clearFonts();
  }

  /** Releases the underlying wasm renderer's memory. */
  free(): void {
    this.inner.free();
  }

  /** Releases the underlying wasm renderer's memory at the end of a `using` block. */
  [Symbol.dispose](): void {
    this.free();
  }
}
