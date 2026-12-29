export type { TakumiWarning } from "@takumi-rs/bindings-js";
import type {
  CacheStats,
  MeasuredNode,
  Node,
  RegisteredFamily,
  RenderAnimationOptions as RenderAnimationOptionsInternal,
  RenderOptions as RenderOptionsInternal,
  RendererOptions,
  SvgRenderOptions as SvgRenderOptionsInternal,
} from "../index";
export type * from "../index";
import { Renderer as RendererInternal } from "../index";

export { setGlyphCacheMaxBytes } from "../index";

/**
 * The renderer without its JavaScript side, for `takumi-pdf`.
 *
 * @internal
 */
export { Renderer as NativeRenderer } from "../index";

import {
  FontRegistry,
  Prepared,
  prepareSource,
  needsArgs,
  readSource,
  splitExtras,
  renderPrepared,
  type WarningOptions,
  withWarnings,
  toNativeSource,
} from "@takumi-rs/bindings-js";
import type {
  BackendAnimationOptions,
  BackendPrepareAnimationOptions,
  BackendPreparedRenderOptions,
  BackendPrepareOptions,
  BackendRenderOptions,
  BackendSvgOptions,
  FontLoader,
  JsonSource,
  RegisteredFamilyLike,
} from "@takumi-rs/bindings-js";

export type {
  AnimationOutputFormatOptions,
  FontLoader,
  ImageLoader,
  ImagesInput,
  FallbackFontsLoader,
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

export type RenderOptions = BackendRenderOptions<RenderOptionsInternal>;
export type RenderAnimationOptions = BackendAnimationOptions<RenderAnimationOptionsInternal>;
export type SvgRenderOptions = BackendSvgOptions<SvgRenderOptionsInternal>;
export type PrepareOptions = BackendPrepareOptions<RenderOptionsInternal>;
export type PreparedRenderOptions = BackendPreparedRenderOptions<RenderOptionsInternal>;
export type PrepareAnimationOptions =
  BackendPrepareAnimationOptions<RenderAnimationOptionsInternal>;

/** A source {@link Renderer.prepare} readied, with its fonts and images loaded. */
export type PreparedSource = Prepared<
  Node | string | JsonSource,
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
    this.inner = new RendererInternal(options);
    this.fonts = new FontRegistry(this.inner);
  }

  /** Reads what `source` needs under `options`, then loads its font subsets and fetches its images. */
  prepare(source: Node | string, options?: PrepareOptions): Promise<PreparedSource> {
    const { extras, layout } = splitExtras(withWarnings(options ?? {}));
    const native = toNativeSource(source);

    return prepareSource(this.fonts, native, layout, extras, (request, signal) =>
      this.inner.needs(native, ...needsArgs(layout, request), signal),
    );
  }

  render(source: PreparedSource, options?: PreparedRenderOptions): Promise<Buffer<ArrayBuffer>>;
  render(source: Node | string, options?: RenderOptions): Promise<Buffer<ArrayBuffer>>;
  async render(
    source: PreparedSource | Node | string,
    options: RenderOptions = {},
  ): Promise<Buffer<ArrayBuffer>> {
    options = withWarnings(options, source instanceof Prepared ? undefined : "render");
    return renderPrepared(
      this.fonts,
      source instanceof Prepared ? source : await this.read(source, options),
      source instanceof Prepared
        ? options
        : { signal: options.signal, onWarning: options.onWarning },
      (native, opts, signal) => this.inner.render(native, opts, signal),
    );
  }

  renderSvg(
    source: PreparedSource,
    options?: WarningOptions & { signal?: AbortSignal },
  ): Promise<string>;
  renderSvg(source: Node | string, options?: SvgRenderOptions): Promise<string>;
  async renderSvg(
    source: PreparedSource | Node | string,
    options: SvgRenderOptions = {},
  ): Promise<string> {
    options = withWarnings(options, source instanceof Prepared ? undefined : "renderSvg");
    return renderPrepared(
      this.fonts,
      source instanceof Prepared ? source : await this.read(source, options),
      source instanceof Prepared
        ? options
        : { signal: options.signal, onWarning: options.onWarning },
      (native, opts, signal) => this.inner.renderSvg(native, opts, signal),
    );
  }

  measure(
    source: PreparedSource,
    options?: WarningOptions & { signal?: AbortSignal },
  ): Promise<MeasuredNode>;
  measure(source: Node | string, options?: RenderOptions): Promise<MeasuredNode>;
  async measure(
    source: PreparedSource | Node | string,
    options: RenderOptions = {},
  ): Promise<MeasuredNode> {
    options = withWarnings(options, source instanceof Prepared ? undefined : "measure");
    return renderPrepared(
      this.fonts,
      source instanceof Prepared ? source : await this.read(source, options),
      source instanceof Prepared
        ? options
        : { signal: options.signal, onWarning: options.onWarning },
      (native, opts, signal) => this.inner.measure(native, opts, signal),
    );
  }

  /** `source` read under `options` without fetching, for {@link render} and its siblings. */
  private read(
    source: Node | string,
    options: RenderOptions | SvgRenderOptions,
  ): Promise<PreparedSource> {
    const { extras, layout } = splitExtras(options);
    const native = toNativeSource(source);

    return readSource(this.fonts, native, layout, extras, (request, signal) =>
      this.inner.needs(native, ...needsArgs(layout, request), signal),
    );
  }

  /** Reads what every scene needs under `options`, then loads their font subsets and fetches their images. */
  prepareAnimation(options: PrepareAnimationOptions): Promise<PreparedAnimation> {
    return this.readAnimation(withWarnings(options), prepareSource);
  }

  renderAnimation(
    source: PreparedAnimation,
    options?: WarningOptions & { signal?: AbortSignal },
  ): Promise<Buffer<ArrayBuffer>>;
  renderAnimation(options: RenderAnimationOptions): Promise<Buffer<ArrayBuffer>>;
  async renderAnimation(
    source: PreparedAnimation | RenderAnimationOptions,
    options: WarningOptions & { signal?: AbortSignal } = {},
  ): Promise<Buffer<ArrayBuffer>> {
    const input = source instanceof Prepared ? source : withWarnings(source, "renderAnimation");
    const call = input instanceof Prepared ? withWarnings(options) : input;
    const prepared =
      input instanceof Prepared ? input : await this.readAnimation(input, readSource);

    return renderPrepared(
      this.fonts,
      prepared,
      { signal: call.signal, onWarning: call.onWarning },
      (scenes, opts, signal) => this.inner.renderAnimation({ ...opts, scenes }, signal),
    );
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

    return collect(this.fonts, sources, layout, extras, (request, signal) =>
      this.inner.animationNeeds(...needsArgs({ ...layout, scenes: sources }, request), signal),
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

  /** Removes every registered font, leaving the bundled fallback font. */
  clearFonts(): void {
    this.inner.clearFonts();
  }
}
