import type * as napi from "@takumi-rs/core";
import {
  type CssInput,
  defaultFallbacks,
  type EmojiType,
  type EscapedHtml,
  type FetchOptions,
  type FromJsxOptions,
  type Element,
  type Fragment,
  type JsxChild,
  type ReactElementLike,
  type Reported,
  resolveDocument,
  type TakumiWarning,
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

/** The options an entry point adds to pick its backend. */
export type RendererChoice = { module?: unknown };

/** The native entry point adds no options: its backend is the native addon. */
export type NativeRendererChoice = Record<never, never>;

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

/** Options for a render to an image. */
export type ImageRenderOptions<TChoice extends RendererChoice = NativeRendererChoice> =
  InnerRenderOptions & SharedRenderExtras & TChoice;

/** Options for a render to an SVG document. */
export type SvgRenderOptions<TChoice extends RendererChoice = NativeRendererChoice> =
  InnerSvgRenderOptions & { format: "svg" } & SharedRenderExtras & TChoice;

/** Options for a render: to an image, or with `format: "svg"` to an SVG document. */
export type RenderOptions<TChoice extends RendererChoice = NativeRendererChoice> =
  | ImageRenderOptions<TChoice>
  | SvgRenderOptions<TChoice>;

/** A single animation scene whose content is any renderable input. */
export type AnimationScene = Omit<napi.AnimationScene, "node"> & {
  /** The content to render for this scene: JSX, an HTML string, or a node tree. */
  node: RenderInput;
};

/** Options for rendering scenes to an animated image. */
export type RenderAnimationOptions<TChoice extends RendererChoice = NativeRendererChoice> =
  DistributiveOmit<InnerRenderAnimationOptions, "scenes"> & SharedRenderExtras & TChoice;

/** The subset of options the shared pipeline reads, across every entry point. */
type PipelineOptions = SharedRenderExtras &
  RendererChoice & {
    width?: number;
    height?: number;
    css?: CssInput | readonly CssInput[];
    onWarning?: (warning: TakumiWarning) => void;
  };

export type RenderInput =
  | ReactNode
  | ReactElementLike
  | Element
  | Fragment
  | JsxChild[]
  | EscapedHtml;

/** A render's options without the ones this pipeline reads itself, with `css` merged. */
function bindingOptions(options: PipelineOptions | undefined, css: CssInput[]): napi.RenderOptions {
  const {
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

/** The functions an entry point exports, each rendering on the renderer its options pick. */
export type Takumi<TChoice extends RendererChoice> = {
  render: {
    (
      element: RenderInput,
      options: SvgRenderOptions<TChoice> & { report: true },
    ): Promise<Reported<string>>;
    (element: RenderInput, options: SvgRenderOptions<TChoice>): Promise<string>;
    (
      element: RenderInput,
      options: ImageRenderOptions<TChoice> & { report: true },
    ): Promise<Reported<RenderedImage>>;
    (element: RenderInput, options?: ImageRenderOptions<TChoice>): Promise<RenderedImage>;
    (
      element: RenderInput,
      options: RenderOptions<TChoice> & { report: true },
    ): Promise<Reported<RenderedImage> | Reported<string>>;
    (element: RenderInput, options?: RenderOptions<TChoice>): Promise<RenderedImage | string>;
  };
  measure: {
    (
      element: RenderInput,
      options: ImageRenderOptions<TChoice> & { report: true },
    ): Promise<Reported<napi.MeasuredNode>>;
    (element: RenderInput, options?: ImageRenderOptions<TChoice>): Promise<napi.MeasuredNode>;
  };
  renderAnimation: {
    (
      scenes: AnimationScene[],
      options: RenderAnimationOptions<TChoice> & { report: true },
    ): Promise<Reported<RenderedImage>>;
    (scenes: AnimationScene[], options: RenderAnimationOptions<TChoice>): Promise<RenderedImage>;
  };
};

/** Whether `options` asks for an SVG document. */
function isSvg<TChoice extends RendererChoice>(
  options: RenderOptions<TChoice> | undefined,
): options is SvgRenderOptions<TChoice> {
  return options?.format === "svg";
}

/**
 * Runs `run` on the renderer a render's options pick, which stays in use until what `run` returns
 * settles.
 */
export type UseRenderer<TChoice> = <T>(
  choice: TChoice | undefined,
  run: (renderer: BackendRenderer) => Promise<T>,
) => Promise<T>;

/** Builds an entry point's functions on the renderer `use` picks for a render's options. */
export function createTakumi<TChoice extends RendererChoice>(
  use: UseRenderer<TChoice>,
): Takumi<TChoice> {
  function render(
    element: RenderInput,
    options: SvgRenderOptions<TChoice> & { report: true },
  ): Promise<Reported<string>>;
  function render(element: RenderInput, options: SvgRenderOptions<TChoice>): Promise<string>;
  function render(
    element: RenderInput,
    options: ImageRenderOptions<TChoice> & { report: true },
  ): Promise<Reported<RenderedImage>>;
  function render(
    element: RenderInput,
    options?: ImageRenderOptions<TChoice>,
  ): Promise<RenderedImage>;
  function render(
    element: RenderInput,
    options: RenderOptions<TChoice> & { report: true },
  ): Promise<Reported<RenderedImage> | Reported<string>>;
  function render(
    element: RenderInput,
    options?: RenderOptions<TChoice>,
  ): Promise<RenderedImage | string>;
  async function render(
    element: RenderInput,
    options?: RenderOptions<TChoice>,
  ): Promise<RenderedImage | string | Reported<RenderedImage> | Reported<string>> {
    options?.signal?.throwIfAborted();

    // The input converts once the renderer is in use, so a disposed renderer rejects first.
    return use<RenderedImage | string | Reported<RenderedImage> | Reported<string>>(
      options,
      async (renderer) => {
        const { node, inner } = await sceneOf(element, options);

        if (isSvg(options)) {
          const { format: _format, ...svg } = inner;

          return options.report
            ? renderer.renderSvg(node, { ...svg, report: true })
            : renderer.renderSvg(node, svg);
        }

        return options?.report
          ? renderer.render(node, { ...inner, report: true })
          : renderer.render(node, inner);
      },
    );
  }

  function measure(
    element: RenderInput,
    options: ImageRenderOptions<TChoice> & { report: true },
  ): Promise<Reported<napi.MeasuredNode>>;
  function measure(
    element: RenderInput,
    options?: ImageRenderOptions<TChoice>,
  ): Promise<napi.MeasuredNode>;
  async function measure(
    element: RenderInput,
    options?: ImageRenderOptions<TChoice>,
  ): Promise<napi.MeasuredNode | Reported<napi.MeasuredNode>> {
    options?.signal?.throwIfAborted();

    return use<napi.MeasuredNode | Reported<napi.MeasuredNode>>(options, async (renderer) => {
      const { node, inner } = await sceneOf(element, options);

      return options?.report
        ? renderer.measure(node, { ...inner, report: true })
        : renderer.measure(node, inner);
    });
  }

  function renderAnimation(
    scenes: AnimationScene[],
    options: RenderAnimationOptions<TChoice> & { report: true },
  ): Promise<Reported<RenderedImage>>;
  function renderAnimation(
    scenes: AnimationScene[],
    options: RenderAnimationOptions<TChoice>,
  ): Promise<RenderedImage>;
  async function renderAnimation(
    scenes: AnimationScene[],
    options: RenderAnimationOptions<TChoice>,
  ): Promise<RenderedImage | Reported<RenderedImage>> {
    options.signal?.throwIfAborted();

    return use<RenderedImage | Reported<RenderedImage>>(options, async (renderer) => {
      const animation = await animationOf(scenes, options);

      return options.report
        ? renderer.renderAnimation({ ...animation, report: true })
        : renderer.renderAnimation(animation);
    });
  }

  return { render, measure, renderAnimation };
}

/** A scene's source as the renderer reads it, and the options its render takes. */
async function sceneOf(
  element: RenderInput,
  options?: PipelineOptions,
): Promise<{ node: unknown; inner: napi.RenderOptions }> {
  const node = await resolveDocument(element, {
    ...options?.jsx,
    onWarning: options?.onWarning ?? options?.jsx?.onWarning,
  });
  const layout = bindingOptions(options, mergeCss(options, []));

  return {
    node,
    inner: {
      ...layout,
      images: options?.images,
      signal: options?.signal,
      loadFallbacks:
        layout.loadFallbacks ?? defaultFallbacks({ emoji: options?.emoji ?? "twemoji" }),
    },
  };
}

/** An animation's options as the renderer reads them, each scene's source resolved. */
async function animationOf(
  scenes: AnimationScene[],
  options: RenderAnimationOptions<RendererChoice>,
): Promise<napi.RenderAnimationOptions> {
  const resolved = await Promise.all(
    scenes.map(async (scene) => ({
      node: await resolveDocument(scene.node, {
        ...options.jsx,
        onWarning: options.onWarning ?? options.jsx?.onWarning,
      }),
      duration: scene.duration,
    })),
  );
  const {
    css: _,
    emoji: _emoji,
    module: _module,
    jsx: _jsx,
    report: _report,
    ...forward
  } = options;

  return {
    ...forward,
    loadFallbacks: forward.loadFallbacks ?? defaultFallbacks({ emoji: options.emoji ?? "twemoji" }),
    css: mergeCss(options, []),
    scenes: resolved,
  };
}
