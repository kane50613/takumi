import type {
  CacheKind,
  CacheStats,
  MeasuredNode,
  RegisteredFamily,
  RenderAnimationOptions as RenderAnimationOptionsInternal,
  RenderOptions as RenderOptionsInternal,
  RendererOptions,
  SvgRenderOptions as SvgRenderOptionsInternal,
} from "../index";
export type * from "../index";
import { fromHtml as fromHtmlInternal, Renderer as RendererInternal } from "../index";

/**
 * The binding's own renderer, which `takumi-pdf` renders PDFs on.
 *
 * @internal
 */
export { RendererInternal as PdfBindingRenderer };

import {
  FontRegistry,
  isBytes,
  isText,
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

export type RenderOptions = BackendRenderOptions<RenderOptionsInternal>;
export type RenderAnimationOptions = BackendAnimationOptions<RenderAnimationOptionsInternal>;
export type SvgRenderOptions = BackendSvgOptions<SvgRenderOptionsInternal>;

/** Whether `output` is a measured node. */
/** Whether `output` is a Node.js buffer. */
function isBuffer(output: unknown): output is Buffer<ArrayBuffer> {
  return isBytes(output) && Buffer.isBuffer(output);
}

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
    this.fonts = new FontRegistry(this.inner);
  }

  render(
    source: Child | JsxChild[],
    options: RenderOptions & { report: true },
  ): Promise<Reported<Buffer<ArrayBuffer>>>;
  render(source: Child | JsxChild[], options?: RenderOptions): Promise<Buffer<ArrayBuffer>>;
  async render(
    source: Child | JsxChild[],
    options: RenderOptions = {},
  ): Promise<Buffer<ArrayBuffer> | Reported<Buffer<ArrayBuffer>>> {
    const reported = await this.run(source, options, "image", isBuffer);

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
  ): Promise<Reported<Buffer<ArrayBuffer>>>;
  renderAnimation(options: RenderAnimationOptions): Promise<Buffer<ArrayBuffer>>;
  async renderAnimation(
    options: RenderAnimationOptions,
  ): Promise<Buffer<ArrayBuffer> | Reported<Buffer<ArrayBuffer>>> {
    const {
      extras,
      layout: { scenes, ...layout },
    } = splitExtras(options);
    const sources = scenes.map((scene) => ({ ...scene, node: toNativeSource(scene.node) }));
    const reported = await runJob(
      this.fonts,
      extras,
      this.inner,
      (plan, images) => this.inner.beginAnimation({ ...layout, scenes: sources, images }, plan),
      isBuffer,
    );

    return options.report ? reported : reported.output;
  }

  /** Renders `source` under `options` as `output`, fetching what it draws. */
  private run<T>(
    source: Child | JsxChild[],
    options: RenderOptions | SvgRenderOptions,
    output: "image" | "svg" | "measure",
    isOutput: (output: unknown) => output is T,
  ): Promise<Reported<T>> {
    const { extras, layout } = splitExtras(options);
    const native = toNativeSource(source);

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
}
