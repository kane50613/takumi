import type * as napi from "@takumi-rs/core";
import type * as wasm from "@takumi-rs/wasm";
import { emojiImageUrl, type EmojiImages, type EmojiType } from "@takumi-rs/helpers/emoji";
import { fetchImagesSettled } from "@takumi-rs/helpers/renderer";
import {
  isNode,
  type CssInput,
  type FetchOptions,
  type ImageFetchCache,
  type Node,
  type ReactElementLike,
} from "@takumi-rs/helpers";
import { fromJsx, type FromJsxOptions } from "@takumi-rs/helpers/jsx";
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
   * Where emoji images come from: an image set, a function returning the image for a cluster, or
   * `"from-font"` for the loaded fonts alone. Each image draws as a glyph of its text, one em tall.
   * @default "twemoji"
   */
  emoji?: EmojiType | EmojiImages | "from-font";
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

export type RenderInput = ReactNode | ReactElementLike | Node | string;

/** Turns an input into what a renderer takes; an HTML string goes to the renderer, which parses it in Rust. */
async function resolveContent(
  element: RenderInput,
  options?: PipelineOptions,
): Promise<{ node: Node | string; css: string[] }> {
  if (isNode(element) || typeof element === "string") {
    return { node: element, css: [] };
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

type FallbackFontsLoader = napi.FallbackFontsLoader;

/** How many emoji images a render fetches at once. */
const EMOJI_FETCHES = 16;

/** The images `images` gives for `clusters`, leaving out each it gives none for or fails on. */
async function emojiGlyphs(
  clusters: string[],
  images: EmojiImages,
  signal?: AbortSignal,
): Promise<Record<string, Uint8Array | string>> {
  const glyphs: Record<string, Uint8Array | string> = {};

  for (let start = 0; start < clusters.length; start += EMOJI_FETCHES) {
    const batch = clusters.slice(start, start + EMOJI_FETCHES);
    // An async callback turns a function that throws into a rejection of its own cluster alone.
    const settled = await Promise.allSettled(batch.map(async (cluster) => images(cluster)));

    signal?.throwIfAborted();
    settled.forEach((result, index) => {
      const cluster = batch[index];

      if (cluster !== undefined && result.status === "fulfilled" && result.value !== undefined) {
        glyphs[cluster] = result.value;
      }
    });
  }

  return glyphs;
}

/** The bytes an image loader holds or loads. */
async function loaderBytes(loader: ImageLoader): Promise<Uint8Array> {
  const data = typeof loader.data === "function" ? await loader.data() : loader.data;

  return data instanceof Uint8Array ? data : new Uint8Array(data);
}

/**
 * The images `type`'s set draws for the emoji among `clusters`, taken from the render's
 * pre-fetched `images` first and fetched with its limits otherwise, leaving out each that fails.
 */
async function setGlyphs(
  clusters: string[],
  type: EmojiType,
  images: ImagesInput | undefined,
  signal?: AbortSignal,
): Promise<Record<string, Uint8Array>> {
  const urls = new Map<string, string>();

  for (const cluster of clusters) {
    const url = emojiImageUrl(cluster, type);

    if (url !== undefined) {
      urls.set(cluster, url);
    }
  }

  if (urls.size === 0) {
    return {};
  }

  const {
    sources = [],
    cache: _cache,
    throwOnError: _throwOnError,
    ...fetchOptions
  } = Array.isArray(images) ? { sources: images } : (images ?? {});
  const fetched = await fetchImagesSettled({
    ...fetchOptions,
    urls: new Set(urls.values()),
    sources,
    signal,
  });
  const bytes = new Map(
    await Promise.all(
      fetched.images.map(async (image) => [image.src, await loaderBytes(image)] as const),
    ),
  );

  return Object.fromEntries(
    [...urls].flatMap(([cluster, url]) => {
      const image = bytes.get(url);

      return image ? [[cluster, image]] : [];
    }),
  );
}

/** `own`, with the emoji images of the clusters no font draws added as glyphs. */
function withEmojiGlyphs(
  own: FallbackFontsLoader | undefined,
  options?: PipelineOptions,
): FallbackFontsLoader | undefined {
  const emoji = options?.emoji ?? "twemoji";

  if (emoji === "from-font") {
    return own;
  }

  const signal = options?.signal;

  return async (characters, context) => {
    const [resources, glyphs] = await Promise.all([
      own?.(characters, context),
      typeof emoji === "function"
        ? emojiGlyphs(context.clusters, emoji, signal)
        : setGlyphs(context.clusters, emoji, options?.images, signal),
    ]);
    const { fonts, glyphs: ownGlyphs } = Array.isArray(resources)
      ? { fonts: resources, glyphs: undefined }
      : (resources ?? {});

    return { fonts, glyphs: { ...glyphs, ...ownGlyphs } };
  };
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

let warnedStylesheets = false;

function warnStylesheetsDeprecated(): void {
  if (warnedStylesheets) return;
  warnedStylesheets = true;
  console.warn("takumi: the `stylesheets` option is deprecated, use `css` instead.");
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
    warnStylesheetsDeprecated();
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
    loadFallbackFonts: withEmojiGlyphs(layout.loadFallbackFonts, options),
  });

  const { loadFallbackFonts: _, ...output } = layout;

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
  const { css: _, stylesheets: _alias, ...forward } = options;
  const prepared = await renderer.prepareAnimation({
    ...forward,
    loadFallbackFonts: withEmojiGlyphs(options.loadFallbackFonts, options),
    css: mergeCss(
      options,
      scenes.flatMap((scene) => scene.css),
    ),
    scenes: scenes.map(({ node, durationMs }) => ({ node, durationMs })),
  });

  return { renderer, prepared };
}
