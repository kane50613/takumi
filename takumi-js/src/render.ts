import type * as napi from "@takumi-rs/core";
import {
  type CssInput,
  defaultFallbacks,
  type EmojiType,
  type EscapedHtml,
  type FetchOptions,
  type FromJsxOptions,
  type Element,
  type JsxChild,
  type ReactElementLike,
  type Reported,
  resolveDocument,
  sheetsOf,
} from "@takumi-rs/bindings-js";
import type { BackendRenderer, RenderedImage } from "./backend/types";
import type { ReactNode } from "react";

/** Pre-fetched images, or options for fetching and caching remote images and emoji. */
export type ImagesInput =
  | napi.ImageLoader[]
  | (FetchOptions & {
      /** Pre-fetched entries, same as the array form. */
      sources?: napi.ImageLoader[];
      /** Decode-cache default for every image this render; a source's own `cache` wins. */
      cache?: NonNullable<napi.ImageLoader["cache"]>;
    });

/** The options every entry point takes beside the ones the binding reads. */
type SharedRenderExtras = {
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

/** The options an entry point adds to pick its renderer. */
export type RendererChoice = { renderer?: unknown; module?: unknown };

/** The native entry point's choice: a renderer of your own instead of the shared one. */
export type NativeRendererChoice = {
  /** The renderer to use instead of the one `takumi-js` shares. */
  renderer?: napi.Renderer;
};

/** `Omit` that distributes over unions, keeping the `format` tagged union intact. */
type DistributiveOmit<T, K extends PropertyKey> = T extends unknown ? Omit<T, K> : never;

/** The wrapper-level CSS input, which also takes a single entry outside a list. */
type CssOptions = {
  /** CSS to apply before rendering, one string or a list cascading in order. */
  css?: CssInput | readonly CssInput[];
};

type InnerRenderOptions = DistributiveOmit<napi.RenderOptions, "images" | "css"> & CssOptions;
type InnerSvgRenderOptions = DistributiveOmit<napi.SvgRenderOptions, "images" | "css"> & CssOptions;
type InnerRenderAnimationOptions = DistributiveOmit<napi.RenderAnimationOptions, "images" | "css"> &
  CssOptions;

export type RenderOptions<TChoice extends RendererChoice = NativeRendererChoice> =
  InnerRenderOptions & SharedRenderExtras & TChoice;
export type RenderSvgOptions<TChoice extends RendererChoice = NativeRendererChoice> =
  InnerSvgRenderOptions & SharedRenderExtras & TChoice;

/** A single animation scene whose content is any renderable input. */
export type AnimationScene = Omit<napi.AnimationScene, "node"> & {
  /** The content to render for this scene: JSX, an HTML string, or a node tree. */
  node: RenderInput;
};

export type RenderAnimationOptions<TChoice extends RendererChoice = NativeRendererChoice> =
  DistributiveOmit<InnerRenderAnimationOptions, "scenes"> & {
    /** The scenes to render sequentially. */
    scenes: AnimationScene[];
  } & SharedRenderExtras &
    TChoice;

/** The subset of options the shared pipeline reads, across every entry point. */
type PipelineOptions = SharedRenderExtras &
  RendererChoice & {
    width?: number;
    height?: number;
    css?: CssInput | readonly CssInput[];
  };

export type RenderInput = ReactNode | ReactElementLike | Element | JsxChild[] | EscapedHtml;

/** A render's options without the ones this pipeline reads itself, with `css` merged. */
function bindingOptions(options: PipelineOptions | undefined, css: CssInput[]): napi.RenderOptions {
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

type SceneOutput = ReturnType<typeof bindingOptions> & { signal?: AbortSignal };

/** The functions an entry point exports, each rendering on the renderer its options pick. */
export type Takumi<TChoice extends RendererChoice> = {
  render: {
    (
      element: RenderInput,
      options: RenderOptions<TChoice> & { report: true },
    ): Promise<Reported<RenderedImage>>;
    (element: RenderInput, options?: RenderOptions<TChoice>): Promise<RenderedImage>;
  };
  measure: {
    (
      element: RenderInput,
      options: RenderOptions<TChoice> & { report: true },
    ): Promise<Reported<napi.MeasuredNode>>;
    (element: RenderInput, options?: RenderOptions<TChoice>): Promise<napi.MeasuredNode>;
  };
  renderSvg: {
    (
      element: RenderInput,
      options: RenderSvgOptions<TChoice> & { report: true },
    ): Promise<Reported<string>>;
    (element: RenderInput, options?: RenderSvgOptions<TChoice>): Promise<string>;
  };
  renderAnimation: {
    (options: RenderAnimationOptions<TChoice> & { report: true }): Promise<Reported<RenderedImage>>;
    (options: RenderAnimationOptions<TChoice>): Promise<RenderedImage>;
  };
};

/** Builds an entry point's functions on the renderer `resolve` picks for a render's options. */
export function createTakumi<TChoice extends RendererChoice>(
  resolve: (choice: TChoice | undefined) => Promise<BackendRenderer>,
): Takumi<TChoice> {
  const scene = async (element: RenderInput, options?: RenderOptions<TChoice>) => {
    options?.signal?.throwIfAborted();

    const renderer = await resolve(options);

    return { renderer, ...(await prepareScene(renderer, element, options)) };
  };

  function render(
    element: RenderInput,
    options: RenderOptions<TChoice> & { report: true },
  ): Promise<Reported<RenderedImage>>;
  function render(element: RenderInput, options?: RenderOptions<TChoice>): Promise<RenderedImage>;
  async function render(
    element: RenderInput,
    options?: RenderOptions<TChoice>,
  ): Promise<RenderedImage | Reported<RenderedImage>> {
    const { renderer, prepared, output } = await scene(element, options);

    return output.report
      ? renderer.render(prepared, { ...output, report: true })
      : renderer.render(prepared, output);
  }

  function measure(
    element: RenderInput,
    options: RenderOptions<TChoice> & { report: true },
  ): Promise<Reported<napi.MeasuredNode>>;
  function measure(
    element: RenderInput,
    options?: RenderOptions<TChoice>,
  ): Promise<napi.MeasuredNode>;
  async function measure(
    element: RenderInput,
    options?: RenderOptions<TChoice>,
  ): Promise<napi.MeasuredNode | Reported<napi.MeasuredNode>> {
    const { renderer, prepared } = await scene(element, options);
    const signal = options?.signal;

    return options?.report
      ? renderer.measure(prepared, { signal, report: true })
      : renderer.measure(prepared, { signal });
  }

  function renderSvg(
    element: RenderInput,
    options: RenderSvgOptions<TChoice> & { report: true },
  ): Promise<Reported<string>>;
  function renderSvg(element: RenderInput, options?: RenderSvgOptions<TChoice>): Promise<string>;
  async function renderSvg(
    element: RenderInput,
    options?: RenderSvgOptions<TChoice>,
  ): Promise<string | Reported<string>> {
    const { renderer, prepared } = await scene(element, options);
    const signal = options?.signal;

    return options?.report
      ? renderer.renderSvg(prepared, { signal, report: true })
      : renderer.renderSvg(prepared, { signal });
  }

  function renderAnimation(
    options: RenderAnimationOptions<TChoice> & { report: true },
  ): Promise<Reported<RenderedImage>>;
  function renderAnimation(options: RenderAnimationOptions<TChoice>): Promise<RenderedImage>;
  async function renderAnimation(
    options: RenderAnimationOptions<TChoice>,
  ): Promise<RenderedImage | Reported<RenderedImage>> {
    options.signal?.throwIfAborted();

    const renderer = await resolve(options);
    const prepared = await prepareAnimation(renderer, options);
    const signal = options.signal;

    return options.report
      ? renderer.renderAnimation(prepared, { signal, report: true })
      : renderer.renderAnimation(prepared, { signal });
  }

  return { render, measure, renderSvg, renderAnimation };
}

/** Readies a single scene for its render, fetching what the renderer reads after the cascade. */
async function prepareScene(
  renderer: BackendRenderer,
  element: RenderInput,
  options?: PipelineOptions,
): Promise<{ prepared: unknown; output: SceneOutput }> {
  const node = await resolveDocument(element, options?.jsx);
  const layout = bindingOptions(options, mergeCss(options, []));
  const prepared = await renderer.prepare(node, {
    ...layout,
    images: options?.images,
    signal: options?.signal,
    loadFallbacks: layout.loadFallbacks ?? defaultFallbacks({ emoji: options?.emoji ?? "twemoji" }),
  });

  const { loadFallbacks: _, ...output } = layout;

  return { prepared, output: { ...output, signal: options?.signal } };
}

/** Readies every scene of an animation for its render, as {@link prepareScene} does for one. */
async function prepareAnimation(
  renderer: BackendRenderer,
  options: RenderAnimationOptions<RendererChoice>,
): Promise<unknown> {
  const scenes = await Promise.all(
    options.scenes.map(async (scene) => {
      const node = await resolveDocument(scene.node, options.jsx);
      return { node, durationMs: scene.durationMs, css: [] };
    }),
  );
  const { css: _, emoji: _emoji, renderer: _renderer, module: _module, ...forward } = options;
  return renderer.prepareAnimation({
    ...forward,
    loadFallbacks: forward.loadFallbacks ?? defaultFallbacks({ emoji: options.emoji ?? "twemoji" }),
    css: mergeCss(
      options,
      scenes.flatMap((scene) => scene.css),
    ),
    scenes: scenes.map(({ node, durationMs }) => ({ node, durationMs })),
  });
}
