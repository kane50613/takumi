import type * as napi from "@takumi-rs/core";
import type * as wasm from "@takumi-rs/wasm";
import {
  type CssInput,
  defaultFallbacks,
  type EmojiType,
  type EscapedHtml,
  type FetchOptions,
  type FromJsxOptions,
  type Node,
  type ReactElementLike,
  type Reported,
  resolveDocument,
  sheetsOf,
} from "@takumi-rs/bindings-js";
import { defaultRenderer, type Renderer } from "./backend/renderer";
import type { ReactNode } from "react";

type ImageLoader = napi.ImageLoader | wasm.ImageLoader;

/** Pre-fetched images, or options for fetching and caching remote images and emoji. */
export type ImagesInput =
  | ImageLoader[]
  | (FetchOptions & {
      /** Pre-fetched entries, same as the array form. */
      sources?: ImageLoader[];
      /** Decode-cache default for every image this render; a source's own `cache` wins. */
      cache?: NonNullable<ImageLoader["cache"]>;
    });

/** The managed-renderer plumbing shared by every entry point. */
type SharedRenderExtras = {
  renderer: Renderer;
  signal?: AbortSignal;
  jsx?: FromJsxOptions;
  images?: ImagesInput;
  /**
   * The emoji set to draw the emoji no loaded font draws from. `false` leaves them to the fonts. A
   * `loadFallbacks` of your own replaces this.
   * @default "twemoji"
   */
  emoji?: EmojiType | false;
};

type ManagedRendererOptions = {
  /** The WebAssembly module for the renderer, resolved automatically when omitted. */
  module?: wasm.InitInput | Promise<wasm.InitInput> | { default: wasm.InitInput };
};

/** `TInner` plus a `renderer` to use, or a WASM `module` for the one Takumi resolves. */
type Managed<TInner> =
  | (TInner & SharedRenderExtras)
  | (TInner & Omit<SharedRenderExtras, "renderer"> & ManagedRendererOptions);

/** `Omit` that distributes over unions, keeping the `format` tagged union intact. */
type DistributiveOmit<T, K extends PropertyKey> = T extends unknown ? Omit<T, K> : never;

/** The wrapper-level CSS input, which also takes a single entry outside a list. */
type CssOptions = {
  /** CSS to apply before rendering, one string or a list cascading in order. */
  css?: CssInput | readonly CssInput[];
};

type InnerRenderOptions = DistributiveOmit<
  napi.RenderOptions | wasm.RenderOptions,
  "images" | "css"
> &
  CssOptions;
type InnerSvgRenderOptions = DistributiveOmit<
  napi.SvgRenderOptions | wasm.SvgRenderOptions,
  "images" | "css"
> &
  CssOptions;
type InnerRenderAnimationOptions = DistributiveOmit<
  napi.RenderAnimationOptions | wasm.RenderAnimationOptions,
  "images" | "css"
> &
  CssOptions;

export type RenderOptions = Managed<InnerRenderOptions>;
export type RenderSvgOptions = Managed<InnerSvgRenderOptions>;

/** A single animation scene whose content is any renderable input. */
export type AnimationScene = Omit<napi.AnimationScene, "node"> & {
  /** The content to render for this scene: JSX, an HTML string, or a node tree. */
  node: RenderInput;
};

export type RenderAnimationOptions = Managed<
  DistributiveOmit<InnerRenderAnimationOptions, "scenes"> & {
    /** The scenes to render sequentially. */
    scenes: AnimationScene[];
  }
>;

/** The subset of options the shared pipeline reads, across every entry point. */
type PipelineOptions = Partial<SharedRenderExtras> &
  ManagedRendererOptions & {
    width?: number;
    height?: number;
    css?: CssInput | readonly CssInput[];
  };

export type RenderInput = ReactNode | ReactElementLike | Node | string | EscapedHtml;

/** Resolves a caller-supplied renderer or the default provider. */
async function resolveRenderer(options?: PipelineOptions): Promise<Renderer> {
  if (options && "renderer" in options && options.renderer) {
    return options.renderer;
  }

  return defaultRenderer.get(options?.module);
}

/** A render's options without the ones this pipeline reads itself, with `css` merged. */
function bindingOptions(
  options: PipelineOptions | undefined,
  css: CssInput[],
): NonNullable<Parameters<Renderer["render"]>[1]> {
  const {
    renderer: _renderer,
    jsx: _jsx,
    module: _module,
    emoji: _emoji,
    images: _images,
    signal: _signal,
    css: _css,
    ...rest
  } = options ?? {};

  return { ...rest, css };
}

function mergeCss(options: PipelineOptions | undefined, extra: string[]): CssInput[] {
  return sheetsOf(options?.css, extra) ?? [];
}

type RenderedImage = Buffer<ArrayBuffer> | Uint8Array<ArrayBuffer>;
type PreparedSource = napi.PreparedSource | wasm.PreparedSource;
type PreparedAnimation = napi.PreparedAnimation | wasm.PreparedAnimation;
type SceneOutput = ReturnType<typeof bindingOptions> & { signal?: AbortSignal };

/** The calls that take what a renderer prepared, as methods so that either backend's renderer fits. */
type PreparedRenderer = {
  render(
    source: PreparedSource,
    options: SceneOutput & { report: true },
  ): Promise<Reported<RenderedImage>>;
  render(source: PreparedSource, options: SceneOutput): Promise<RenderedImage>;
  renderSvg(
    source: PreparedSource,
    options: { signal?: AbortSignal; report: true },
  ): Promise<Reported<string>>;
  renderSvg(source: PreparedSource, options: { signal?: AbortSignal }): Promise<string>;
  measure(
    source: PreparedSource,
    options: { signal?: AbortSignal; report: true },
  ): Promise<Reported<napi.MeasuredNode>>;
  measure(source: PreparedSource, options: { signal?: AbortSignal }): Promise<napi.MeasuredNode>;
  renderAnimation(
    animation: PreparedAnimation,
    options: { signal?: AbortSignal; report: true },
  ): Promise<Reported<RenderedImage>>;
  renderAnimation(
    animation: PreparedAnimation,
    options: { signal?: AbortSignal },
  ): Promise<RenderedImage>;
};

/** Readies a single scene for its render, fetching what the renderer reads after the cascade. */
async function prepareScene(
  element: RenderInput,
  options?: PipelineOptions,
): Promise<{ renderer: PreparedRenderer; prepared: PreparedSource; output: SceneOutput }> {
  options?.signal?.throwIfAborted();

  const renderer = await resolveRenderer(options);
  const { node, css } = await resolveDocument(element, options?.jsx);
  const layout = bindingOptions(options, mergeCss(options, css));
  const prepared = await renderer.prepare(node, {
    ...layout,
    images: options?.images,
    signal: options?.signal,
    loadFallbacks: layout.loadFallbacks ?? defaultFallbacks({ emoji: options?.emoji ?? "twemoji" }),
  });

  const { loadFallbacks: _, ...output } = layout;

  return { renderer, prepared, output: { ...output, signal: options?.signal } };
}

/**
 * Renders a React element, HTML string, or node tree into an image, on the native renderer in
 * Node.js and WebAssembly elsewhere, fetching its fonts, images, and emoji.
 *
 * @example
 * ```tsx
 * import { render } from "takumi-js";
 *
 * const buffer = await render(
 *   <div tw="bg-blue-500 text-white p-4">Hello World</div>,
 *   { width: 1200, height: 630 }
 * );
 * ```
 */
export async function render(
  element: RenderInput,
  options: RenderOptions & { report: true },
): Promise<Reported<RenderedImage>>;
export async function render(element: RenderInput, options?: RenderOptions): Promise<RenderedImage>;
export async function render(
  element: RenderInput,
  options?: RenderOptions,
): Promise<RenderedImage | Reported<RenderedImage>> {
  const { renderer, prepared, output } = await prepareScene(element, options);

  return output.report
    ? renderer.render(prepared, { ...output, report: true })
    : renderer.render(prepared, output);
}

/**
 * Lays out a React element, HTML string, or node tree as {@link render} would, without painting it.
 *
 * @example
 * ```tsx
 * import { measure } from "takumi-js";
 *
 * const { width, height } = await measure(<span tw="text-xl">Hello World</span>);
 * ```
 */
export async function measure(
  element: RenderInput,
  options: RenderOptions & { report: true },
): Promise<Reported<napi.MeasuredNode>>;
export async function measure(
  element: RenderInput,
  options?: RenderOptions,
): Promise<napi.MeasuredNode>;
export async function measure(
  element: RenderInput,
  options?: RenderOptions,
): Promise<napi.MeasuredNode | Reported<napi.MeasuredNode>> {
  const { renderer, prepared } = await prepareScene(element, options);
  const signal = options?.signal;

  return options?.report
    ? renderer.measure(prepared, { signal, report: true })
    : renderer.measure(prepared, { signal });
}

/**
 * Renders a React element, HTML string, or node tree as {@link render} would, into an SVG document.
 *
 * @example
 * ```tsx
 * import { renderSvg } from "takumi-js";
 *
 * const svg = await renderSvg(
 *   <div tw="bg-blue-500 text-white p-4">Hello World</div>,
 *   { width: 1200, height: 630 }
 * );
 * ```
 */
export async function renderSvg(
  element: RenderInput,
  options: RenderSvgOptions & { report: true },
): Promise<Reported<string>>;
export async function renderSvg(element: RenderInput, options?: RenderSvgOptions): Promise<string>;
export async function renderSvg(
  element: RenderInput,
  options?: RenderSvgOptions,
): Promise<string | Reported<string>> {
  const { renderer, prepared } = await prepareScene(element, options);
  const signal = options?.signal;

  return options?.report
    ? renderer.renderSvg(prepared, { signal, report: true })
    : renderer.renderSvg(prepared, { signal });
}

/**
 * Renders scenes in sequence into an animated WebP, APNG, or GIF, fetching their images once.
 *
 * @example
 * ```tsx
 * import { renderAnimation } from "takumi-js";
 *
 * const webp = await renderAnimation({
 *   width: 600,
 *   height: 400,
 *   fps: 30,
 *   format: "webp",
 *   scenes: [
 *     { node: <div tw="bg-red-500 w-full h-full" />, durationMs: 500 },
 *     { node: <div tw="bg-blue-500 w-full h-full" />, durationMs: 500 },
 *   ],
 * });
 * ```
 */
export async function renderAnimation(
  options: RenderAnimationOptions & { report: true },
): Promise<Reported<RenderedImage>>;
export async function renderAnimation(options: RenderAnimationOptions): Promise<RenderedImage>;
export async function renderAnimation(
  options: RenderAnimationOptions,
): Promise<RenderedImage | Reported<RenderedImage>> {
  const { renderer, prepared } = await prepareAnimation(options);
  const signal = options.signal;

  return options.report
    ? renderer.renderAnimation(prepared, { signal, report: true })
    : renderer.renderAnimation(prepared, { signal });
}

/** Readies every scene of an animation for its render, as {@link prepareScene} does for one. */
async function prepareAnimation(
  options: RenderAnimationOptions,
): Promise<{ renderer: PreparedRenderer; prepared: PreparedAnimation }> {
  options.signal?.throwIfAborted();

  const renderer = await resolveRenderer(options);
  const scenes = await Promise.all(
    options.scenes.map(async (scene) => {
      const { node, css } = await resolveDocument(scene.node, options.jsx);
      return { node, durationMs: scene.durationMs, css };
    }),
  );
  const { css: _, emoji: _emoji, ...forward } = options;
  const prepared = await renderer.prepareAnimation({
    ...forward,
    loadFallbacks: forward.loadFallbacks ?? defaultFallbacks({ emoji: options.emoji ?? "twemoji" }),
    css: mergeCss(
      options,
      scenes.flatMap((scene) => scene.css),
    ),
    scenes: scenes.map(({ node, durationMs }) => ({ node, durationMs })),
  });

  return { renderer, prepared };
}
