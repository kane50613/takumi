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
import { Renderer as RendererInternal } from "../index";

import {
  FontRegistry,
  Prepared,
  prepareSource,
  needsArgs,
  readSource,
  splitExtras,
  renderPrepared,
  throwingCoded,
  toNativeSource,
} from "@takumi-rs/bindings-js";
import type {
  Reported,
  BackendAnimationOptions,
  BackendPrepareAnimationOptions,
  BackendPreparedRenderOptions,
  BackendPrepareOptions,
  BackendRenderOptions,
  BackendSvgOptions,
  FontLoader,
  RegisteredFamilyLike,
} from "@takumi-rs/bindings-js";
import type { Child, JsxChild } from "@takumi-rs/bindings-js/tools";

export type {
  AnimationOutputFormatOptions,
  FontLoader,
  ImageLoader,
  ImagesInput,
  OutputFormatOptions,
  PrepareImagesInput,
} from "@takumi-rs/bindings-js";
export type {
  DefaultFallbacksOptions,
  Fallback,
  FallbackAsset,
  FallbacksLoader,
} from "@takumi-rs/bindings-js";
export { defaultFallbacks, Prepared } from "@takumi-rs/bindings-js";
export * from "@takumi-rs/bindings-js/tools";

export type RenderOptions = BackendRenderOptions<RenderOptionsInternal>;
export type RenderAnimationOptions = BackendAnimationOptions<RenderAnimationOptionsInternal>;
export type SvgRenderOptions = BackendSvgOptions<SvgRenderOptionsInternal>;
export type PrepareOptions = BackendPrepareOptions<RenderOptionsInternal>;
export type PreparedRenderOptions = BackendPreparedRenderOptions<RenderOptionsInternal>;
export type PrepareAnimationOptions =
  BackendPrepareAnimationOptions<RenderAnimationOptionsInternal>;

/** A source {@link Renderer.prepare} readied, with its fonts and images loaded. */
export type PreparedSource = Prepared<
  unknown,
  Omit<RenderOptionsInternal, "images" | "fontFamilies">
>;

/** An animation {@link Renderer.prepareAnimation} readied, with its fonts and images loaded. */
export type PreparedAnimation = Prepared<
  RenderAnimationOptionsInternal["scenes"],
  Omit<RenderAnimationOptionsInternal, "images" | "fontFamilies" | "scenes">
>;

export class Renderer {
  private inner: RendererInternal;
  private fonts: FontRegistry<RegisteredFamily>;

  constructor(options?: RendererOptions) {
    this.inner = throwingCoded(() => new RendererInternal(options));
    this.fonts = new FontRegistry(this.inner);
  }

  /** Reads what `source` needs under `options`, then loads its font subsets and fetches its images. */
  prepare(source: Child | JsxChild[], options?: PrepareOptions): Promise<PreparedSource> {
    const { extras, layout } = splitExtras(options ?? {});
    const native = toNativeSource(source);

    return prepareSource(this.fonts, native, layout, extras, (request) =>
      this.inner.needs(native, ...needsArgs(layout, request), extras.signal),
    );
  }

  render(
    source: PreparedSource,
    options: PreparedRenderOptions & { report: true },
  ): Promise<Reported<Buffer<ArrayBuffer>>>;
  render(
    source: Child | JsxChild[],
    options: RenderOptions & { report: true },
  ): Promise<Reported<Buffer<ArrayBuffer>>>;
  render(source: PreparedSource, options?: PreparedRenderOptions): Promise<Buffer<ArrayBuffer>>;
  render(source: Child | JsxChild[], options?: RenderOptions): Promise<Buffer<ArrayBuffer>>;
  async render(
    source: PreparedSource | Child | JsxChild[],
    options: RenderOptions = {},
  ): Promise<Buffer<ArrayBuffer> | Reported<Buffer<ArrayBuffer>>> {
    const reported = await renderPrepared(
      this.fonts,
      source instanceof Prepared ? source : await this.read(source, options),
      source instanceof Prepared ? options : { signal: options.signal },
      (native, opts, signal) => this.inner.render(native, opts, signal),
    );

    return options.report ? reported : reported.output;
  }

  renderSvg(
    source: PreparedSource,
    options: { signal?: AbortSignal } & { report: true },
  ): Promise<Reported<string>>;
  renderSvg(
    source: Child | JsxChild[],
    options: SvgRenderOptions & { report: true },
  ): Promise<Reported<string>>;
  renderSvg(source: PreparedSource, options?: { signal?: AbortSignal }): Promise<string>;
  renderSvg(source: Child | JsxChild[], options?: SvgRenderOptions): Promise<string>;
  async renderSvg(
    source: PreparedSource | Child | JsxChild[],
    options: SvgRenderOptions = {},
  ): Promise<string | Reported<string>> {
    const reported = await renderPrepared(
      this.fonts,
      source instanceof Prepared ? source : await this.read(source, options),
      source instanceof Prepared ? options : { signal: options.signal },
      (native, opts, signal) => this.inner.renderSvg(native, opts, signal),
    );

    return options.report ? reported : reported.output;
  }

  measure(
    source: PreparedSource,
    options: { signal?: AbortSignal } & { report: true },
  ): Promise<Reported<MeasuredNode>>;
  measure(
    source: Child | JsxChild[],
    options: RenderOptions & { report: true },
  ): Promise<Reported<MeasuredNode>>;
  measure(source: PreparedSource, options?: { signal?: AbortSignal }): Promise<MeasuredNode>;
  measure(source: Child | JsxChild[], options?: RenderOptions): Promise<MeasuredNode>;
  async measure(
    source: PreparedSource | Child | JsxChild[],
    options: RenderOptions = {},
  ): Promise<MeasuredNode | Reported<MeasuredNode>> {
    const reported = await renderPrepared(
      this.fonts,
      source instanceof Prepared ? source : await this.read(source, options),
      source instanceof Prepared ? options : { signal: options.signal },
      (native, opts, signal) => this.inner.measure(native, opts, signal),
    );

    return options.report ? reported : reported.output;
  }

  /** `source` read under `options` without fetching, for {@link render} and its siblings. */
  private read(
    source: Child | JsxChild[],
    options: RenderOptions | SvgRenderOptions,
  ): Promise<PreparedSource> {
    const { extras, layout } = splitExtras(options);
    const native = toNativeSource(source);

    return readSource(this.fonts, native, layout, extras, (request) =>
      this.inner.needs(native, ...needsArgs(layout, request), extras.signal),
    );
  }

  /** Reads what every scene needs under `options`, then loads their font subsets and fetches their images. */
  prepareAnimation(options: PrepareAnimationOptions): Promise<PreparedAnimation> {
    return this.readAnimation(options, prepareSource);
  }

  renderAnimation(
    source: PreparedAnimation,
    options: { signal?: AbortSignal; report: true },
  ): Promise<Reported<Buffer<ArrayBuffer>>>;
  renderAnimation(
    options: RenderAnimationOptions & { report: true },
  ): Promise<Reported<Buffer<ArrayBuffer>>>;
  renderAnimation(
    source: PreparedAnimation,
    options?: { signal?: AbortSignal; report?: boolean },
  ): Promise<Buffer<ArrayBuffer>>;
  renderAnimation(options: RenderAnimationOptions): Promise<Buffer<ArrayBuffer>>;
  async renderAnimation(
    source: PreparedAnimation | RenderAnimationOptions,
    options: { signal?: AbortSignal; report?: boolean } = {},
  ): Promise<Buffer<ArrayBuffer> | Reported<Buffer<ArrayBuffer>>> {
    const prepared =
      source instanceof Prepared ? source : await this.readAnimation(source, readSource);

    const reported = await renderPrepared(
      this.fonts,
      prepared,
      { signal: source instanceof Prepared ? options.signal : source.signal },
      (scenes, opts, signal) => this.inner.renderAnimation({ ...opts, scenes }, signal),
    );

    return (source instanceof Prepared ? options.report : source.report)
      ? reported
      : reported.output;
  }

  /** The scenes of `options` read with `collect`, which fetches their images when it prepares them. */
  private readAnimation(
    options: PrepareAnimationOptions | RenderAnimationOptions,
    collect: typeof prepareSource,
  ): Promise<PreparedAnimation> {
    const {
      extras,
      layout: { scenes, ...layout },
    } = splitExtras(options);
    const sources = scenes.map((scene) => ({ ...scene, node: toNativeSource(scene.node) }));

    return collect(this.fonts, sources, layout, extras, (request) =>
      this.inner.animationNeeds(
        ...needsArgs({ ...layout, scenes: sources }, request),
        extras.signal,
      ),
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
