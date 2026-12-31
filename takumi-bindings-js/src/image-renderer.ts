import type { CacheStats, Node, WarningOptions } from "@takumi-rs/helpers";
import type {
  RenderOptions as Image,
  RenderAnimationOptions as Animation,
  SvgRenderOptions as Vector,
} from "./image";
import type { RegisteredFamily, MeasuredNode } from "./image";
import { type JsonSource, toNativeSource } from "./node-source";
import { documentNames, type OptionNames, optionNames } from "./options";
import {
  Prepared,
  type PrepareExtras,
  type ListedFont,
  type SourceReader,
  needsArgs,
  prepareSource,
  readSource,
  renderPrepared,
  splitExtras,
} from "./prepared";
import {
  type Awaitable,
  type FontLoader,
  type ImagesInput,
  type OutputFormatOptions,
  type AnimationOutputFormatOptions,
  type RegisteredFamilyLike,
  FontRegistry,
} from "./renderer";
import type { WasmBinding } from "./wasm-renderer";
import { warnUnknownOptions } from "./warning";

type Source = Node | string;
type Native = Source | JsonSource;
type Call = WarningOptions & { signal?: AbortSignal };
type Extras = Omit<PrepareExtras, "images"> & { images?: ImagesInput };
type Encoding = "format" | "quality" | "lossless";
type Resources = "images" | "fontScope";
type Layout = Omit<Image, Resources | Encoding>;
type Timeline = Omit<Animation, Resources | Encoding | "scenes"> &
  AnimationOutputFormatOptions & {
    scenes: { node: Source; durationMs: number }[];
  };

export type RenderOptions = Layout & OutputFormatOptions & Extras;
export type SvgRenderOptions = Omit<Vector, Resources> & Extras;
export type PrepareOptions = Omit<Layout, "dithering" | "drawDebugBorder"> & PrepareExtras;
export type PreparedRenderOptions = Pick<Image, "dithering" | "drawDebugBorder"> &
  OutputFormatOptions &
  Call;
export type RenderAnimationOptions = Timeline & Extras;
export type PrepareAnimationOptions = Timeline & PrepareExtras;
export type PreparedSource = Prepared<Native, Omit<Image, "images" | "fontFamilies">>;
export type PreparedAnimation = Prepared<
  Animation["scenes"],
  Omit<Animation, "images" | "fontFamilies" | "scenes">
>;

type Draw<T> = (source: Native, options: Image, signal?: AbortSignal) => Awaitable<T>;
type Backend<Bytes> = WasmBinding<RegisteredFamily> & {
  needs(
    source: Native,
    options: Image,
    fonts?: ListedFont[],
    signal?: AbortSignal,
  ): ReturnType<SourceReader>;
  animationNeeds(
    options: Animation,
    fonts?: ListedFont[],
    signal?: AbortSignal,
  ): ReturnType<SourceReader>;
  render: Draw<Bytes>;
  renderSvg: Draw<string>;
  measure: Draw<MeasuredNode>;
  renderAnimation(options: Animation, signal?: AbortSignal): Awaitable<Bytes>;
};

const layout = {
  ...documentNames,
  colorScheme: true,
  height: true,
  keyframes: true,
  loadFallbackFonts: true,
  stylesheets: true,
  width: true,
} as const;
const pixels = {
  ...layout,
  devicePixelRatio: true,
  drawDebugBorder: true,
  format: true,
  lossless: true,
  quality: true,
} as const;
const render = optionNames<RenderOptions>()({ ...pixels, dithering: true, timeMs: true });

/** The names each call of an image renderer takes. */
export const backendNames: {
  render: OptionNames<RenderOptions>;
  renderAsDataUrl: OptionNames<RenderOptions>;
  measure: OptionNames<RenderOptions>;
  renderSvg: OptionNames<SvgRenderOptions>;
  renderAnimation: OptionNames<RenderAnimationOptions>;
} = {
  render,
  renderAsDataUrl: render,
  measure: render,
  renderSvg: optionNames<SvgRenderOptions>()({ ...layout, timeMs: true }),
  renderAnimation: optionNames<RenderAnimationOptions>()({ ...pixels, fps: true, scenes: true }),
};

/** Check options before the renderer splits them between preparation and drawing. */
function withWarnings<T extends WarningOptions>(options: T, caller: keyof typeof backendNames): T {
  if (options.onWarning) {
    warnUnknownOptions(caller, options, backendNames[caller]);
  }

  return options;
}

export class ImageRenderer<Bytes, B extends Backend<Bytes>> {
  protected readonly fonts: FontRegistry<RegisteredFamily>;

  constructor(
    protected readonly inner: B,
    private readonly module?: { readonly failure: Error | undefined },
  ) {
    this.fonts = new FontRegistry(inner);
  }

  private failure(options: PrepareExtras): Error | undefined {
    const failure = this.module?.failure;
    if (failure && options.fonts instanceof Promise) {
      options.fonts.catch(() => {});
    }
    return failure;
  }

  /** Loads the fonts and images the source needs for this layout. */
  prepare(source: Source, options: PrepareOptions = {}): Promise<PreparedSource> {
    return this.read(source, options, prepareSource);
  }

  private read(
    source: Source,
    options: PrepareOptions | RenderOptions | SvgRenderOptions,
    collect: typeof prepareSource,
  ): Promise<PreparedSource> {
    const failure = this.failure(options);
    if (failure) {
      return Promise.reject(failure);
    }
    const { extras, layout } = splitExtras(options);
    const native = toNativeSource(source);
    return collect(this.fonts, native, layout, extras, (request, signal) =>
      this.inner.needs(native, ...needsArgs(layout, request), signal),
    );
  }

  protected async draw<T>(
    caller: "render" | "renderSvg" | "measure" | "renderAsDataUrl",
    source: Source | PreparedSource,
    options: RenderOptions | SvgRenderOptions,
    draw: Draw<T>,
  ): Promise<T> {
    const optionWarnings =
      caller === "render" || caller === "renderAsDataUrl" ? "render" : undefined;
    if (source instanceof Prepared) {
      return renderPrepared(this.fonts, source, options, draw, optionWarnings);
    }
    const prepared = await this.read(source, withWarnings(options, caller), readSource);
    return renderPrepared(
      this.fonts,
      prepared,
      { signal: options.signal, onWarning: options.onWarning },
      draw,
      optionWarnings,
    );
  }

  render(source: PreparedSource, options?: PreparedRenderOptions): Promise<Bytes>;
  render(source: Source, options?: RenderOptions): Promise<Bytes>;
  render(source: Source | PreparedSource, options: RenderOptions = {}): Promise<Bytes> {
    return this.draw("render", source, options, (...args) => this.inner.render(...args));
  }

  renderSvg(source: PreparedSource, options?: Call): Promise<string>;
  renderSvg(source: Source, options?: SvgRenderOptions): Promise<string>;
  renderSvg(source: Source | PreparedSource, options: SvgRenderOptions = {}): Promise<string> {
    return this.draw("renderSvg", source, options, (...args) => this.inner.renderSvg(...args));
  }

  measure(source: PreparedSource, options?: Call): Promise<MeasuredNode>;
  measure(source: Source, options?: RenderOptions): Promise<MeasuredNode>;
  measure(source: Source | PreparedSource, options: RenderOptions = {}): Promise<MeasuredNode> {
    return this.draw("measure", source, options, (...args) => this.inner.measure(...args));
  }

  /** Reads what every scene needs under `options`, then loads their font subsets and fetches their images. */
  prepareAnimation(options: PrepareAnimationOptions): Promise<PreparedAnimation> {
    return this.readAnimation(options, prepareSource);
  }

  renderAnimation(source: PreparedAnimation, options?: Call): Promise<Bytes>;
  renderAnimation(options: RenderAnimationOptions): Promise<Bytes>;
  async renderAnimation(
    source: PreparedAnimation | RenderAnimationOptions,
    options: Call = {},
  ): Promise<Bytes> {
    const input = source instanceof Prepared ? source : withWarnings(source, "renderAnimation");
    const call = input instanceof Prepared ? options : input;
    const prepared =
      input instanceof Prepared ? input : await this.readAnimation(input, readSource);

    return renderPrepared(
      this.fonts,
      prepared,
      { signal: call.signal, onWarning: call.onWarning },
      (scenes, opts, signal) => this.inner.renderAnimation({ ...opts, scenes }, signal),
      "animation",
    );
  }

  /** The scenes of `options` read with `collect`, which fetches their images when it prepares them. */
  private readAnimation(
    options: PrepareAnimationOptions | RenderAnimationOptions,
    collect: typeof prepareSource,
  ): Promise<PreparedAnimation> {
    const failure = this.failure(options);
    if (failure) {
      return Promise.reject(failure);
    }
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
