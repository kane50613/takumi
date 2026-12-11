import type * as napi from "@takumi-rs/core";
import type * as wasm from "@takumi-rs/wasm";
import { defaultFallbacks } from "@takumi-rs/bindings-js";
import type { EmojiType } from "@takumi-rs/helpers/emoji";
import {
  isNode,
  type CssInput,
  type FetchOptions,
  type ImageFetchCache,
  type Node,
  type ReactElementLike,
} from "@takumi-rs/helpers";
import {
  fromJsx,
  isEscapedHtml,
  resolveEscapedHtml,
  type EscapedHtml,
  type FromJsxOptions,
} from "@takumi-rs/helpers/jsx";
import { defaultRenderer, type Renderer } from "./backend/renderer";
import type { ReactNode } from "react";

type ImageLoader = napi.ImageLoader | wasm.ImageLoader;

/** Pre-fetched images, or options for fetching and caching remote images and emoji. */
export type ImagesInput =
  | ImageLoader[]
  | (FetchOptions & {
      /** Pre-fetched entries, same as the array form. */
      sources?: ImageLoader[];
      /** @deprecated A render without its own `fetch` keeps its downloads in a store the renderers share. When set, it keeps the images and `@font-face` files this render downloads instead. */
      fetchCache?: ImageFetchCache;
      /** Decode-cache default for every image this render; a source's own `cache` wins. */
      cache?: NonNullable<ImageLoader["cache"]>;
      /** Throw on any fetch failure; if `false`, failed images are left out of the render. @default true */
      throwOnError?: boolean;
    });

/** The managed-renderer plumbing shared by every entry point. */
type SharedRenderExtras = {
  renderer: Renderer;
  signal?: AbortSignal;
  jsx?: FromJsxOptions;
  images?: ImagesInput;
  /**
   * The emoji set to draw the emoji no loaded font draws from. `false` leaves them to the fonts, as
   * the deprecated `"from-font"` does. A `loadFallbacks` of your own replaces this.
   * @default "twemoji"
   */
  // TODO(v3): remove `"from-font"`.
  emoji?: EmojiType | false | "from-font";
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

/** The wrapper-level CSS inputs, replacing the backends' `stylesheets` field. */
type CssOptions = {
  /** CSS to apply before rendering, one string or a list cascading in order. */
  css?: CssInput | readonly CssInput[];
  /**
   * CSS stylesheets to apply before rendering.
   * @deprecated Use `css` instead. Will be removed in v3.
   */
  stylesheets?: string[];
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
    stylesheets?: string[];
  };

export type RenderInput = ReactNode | ReactElementLike | Node | string | EscapedHtml;

async function transformElement(
  element: Exclude<RenderInput, string | EscapedHtml>,
  options?: PipelineOptions,
) {
  if (isNode(element)) {
    return {
      node: element,
      css: [],
    };
  }

  return fromJsx(element, options?.jsx);
}

/** Resolves a caller-supplied renderer or the default provider. */
async function resolveRenderer(options?: PipelineOptions): Promise<Renderer> {
  if (options && "renderer" in options && options.renderer) {
    return options.renderer;
  }

  return defaultRenderer.get(options?.module);
}

/**
 * Turns an input into what a renderer takes. A renderer parses an HTML string itself, Hono's
 * markup included once Hono renders it.
 */
async function resolveContent(
  element: RenderInput,
  options?: PipelineOptions,
): Promise<{ node: Node | string; css: string[] }> {
  if (typeof element === "string") {
    return { node: element, css: [] };
  }

  if (isEscapedHtml(element)) {
    return { node: await resolveEscapedHtml(element), css: [] };
  }

  return transformElement(element, options);
}

/** The emoji set `emoji` names, defaulting to Twemoji. */
function emojiSet(emoji: SharedRenderExtras["emoji"] = "twemoji"): EmojiType | false {
  if (emoji === "from-font") {
    warnDeprecated('`emoji: "from-font"`', "`emoji: false`");

    return false;
  }

  return emoji;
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
    stylesheets: _stylesheets,
    ...rest
  } = options ?? {};

  return { ...rest, css };
}

const warnedDeprecations = new Set<string>();

/** Warns once per process that `option` is deprecated in favor of `replacement`. */
function warnDeprecated(option: string, replacement: string): void {
  if (warnedDeprecations.has(option)) {
    return;
  }

  warnedDeprecations.add(option);
  console.warn(`takumi: ${option} is deprecated, use ${replacement} instead.`);
}

/** Narrows the `css` option, which takes one entry or a list of them. */
function isCssList(css: CssInput | readonly CssInput[]): css is readonly CssInput[] {
  return Array.isArray(css);
}

function mergeCss(options: PipelineOptions | undefined, extra: string[]): CssInput[] {
  if (options?.css !== undefined && options?.stylesheets !== undefined) {
    throw new Error("pass either `css` or `stylesheets`, not both");
  }

  if (options?.stylesheets !== undefined) {
    warnDeprecated("the `stylesheets` option", "`css`");
  }

  const own =
    options?.css !== undefined
      ? isCssList(options.css)
        ? options.css
        : [options.css]
      : (options?.stylesheets ?? []);

  return [...own, ...extra];
}

type RenderedImage = Buffer<ArrayBuffer> | Uint8Array<ArrayBuffer>;
type PreparedSource = napi.PreparedSource | wasm.PreparedSource;
type PreparedAnimation = napi.PreparedAnimation | wasm.PreparedAnimation;
type SceneOutput = ReturnType<typeof bindingOptions> & { signal?: AbortSignal };

/** The calls that take what a renderer prepared, as methods so that either backend's renderer fits. */
type PreparedRenderer = {
  render(source: PreparedSource, options: SceneOutput): Promise<RenderedImage>;
  renderSvg(source: PreparedSource, options: { signal?: AbortSignal }): Promise<string>;
  measure(source: PreparedSource, options: { signal?: AbortSignal }): Promise<napi.MeasuredNode>;
  renderAnimation(
    animation: PreparedAnimation,
    options: { signal?: AbortSignal },
  ): Promise<RenderedImage>;
};

/** Readies a single scene for its render, fetching what the renderer reads after the cascade. */
async function prepareScene<T extends PipelineOptions>(
  element: RenderInput,
  options?: T,
): Promise<{ renderer: PreparedRenderer; prepared: PreparedSource; output: SceneOutput }> {
  options?.signal?.throwIfAborted();

  const renderer = await resolveRenderer(options);
  const { node, css } = await resolveContent(element, options);
  const layout = bindingOptions(options, mergeCss(options, css));
  const prepared = await renderer.prepare(node, {
    ...layout,
    images: options?.images,
    signal: options?.signal,
    loadFallbacks: layout.loadFallbacks ?? defaultFallbacks({ emoji: emojiSet(options?.emoji) }),
  });

  const { loadFallbacks: _, loadFallbackFonts: _legacy, ...output } = layout;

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
  options?: RenderOptions,
): Promise<Buffer<ArrayBuffer> | Uint8Array<ArrayBuffer>> {
  const scene = await prepareScene(element, options);

  return scene.renderer.render(scene.prepared, scene.output);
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
  options?: RenderOptions,
): Promise<napi.MeasuredNode> {
  const scene = await prepareScene(element, options);

  return scene.renderer.measure(scene.prepared, { signal: options?.signal });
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
export async function renderSvg(element: RenderInput, options?: RenderSvgOptions): Promise<string> {
  const scene = await prepareScene(element, options);

  return scene.renderer.renderSvg(scene.prepared, { signal: options?.signal });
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
  options: RenderAnimationOptions,
): Promise<Buffer<ArrayBuffer> | Uint8Array<ArrayBuffer>> {
  const { renderer, prepared } = await prepareAnimation(options);

  return renderer.renderAnimation(prepared, { signal: options.signal });
}

/** Readies every scene of an animation for its render, as {@link prepareScene} does for one. */
async function prepareAnimation(
  options: RenderAnimationOptions,
): Promise<{ renderer: PreparedRenderer; prepared: PreparedAnimation }> {
  options.signal?.throwIfAborted();

  const renderer = await resolveRenderer(options);
  const scenes = await Promise.all(
    options.scenes.map(async (scene) => {
      const { node, css } = await resolveContent(scene.node, options);
      return { node, durationMs: scene.durationMs, css };
    }),
  );
  const { css: _, stylesheets: _alias, emoji: _emoji, ...forward } = options;
  const prepared = await renderer.prepareAnimation({
    ...forward,
    loadFallbacks: forward.loadFallbacks ?? defaultFallbacks({ emoji: emojiSet(options.emoji) }),
    css: mergeCss(
      options,
      scenes.flatMap((scene) => scene.css),
    ),
    scenes: scenes.map(({ node, durationMs }) => ({ node, durationMs })),
  });

  return { renderer, prepared };
}
