import type * as napi from "@takumi-rs/core";
import {
  type CssInput,
  defaultFallbacks,
  type EmojiType,
  type FetchOptions,
  type FromJsxOptions,
  type RenderInput,
  resolveDocument,
  type TakumiWarning,
  sheetsOf,
} from "@takumi-rs/bindings-js";
import type { RendererProvider } from "./backend/renderer";
import type { RenderedImage } from "./backend/types";

/** Pre-fetched images, or options for fetching and caching remote images and emoji. */
export type ImagesInput =
  | napi.ImageLoader[]
  | (FetchOptions & {
      /** Pre-fetched entries, same as the array form. */
      sources?: napi.ImageLoader[];
      /** Decode-cache default for every image this render; a source's own `cache` wins. */
      cache?: NonNullable<napi.ImageLoader["cache"]>;
    });

/** The options a render takes beside the ones the binding reads. */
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
export type RenderOptions = InnerRenderOptions & SharedRenderExtras;

/** Options for a render to an SVG document. */
export type SvgRenderOptions = InnerSvgRenderOptions & { format: "svg" } & SharedRenderExtras;

/** Options for either output of `render`. */
type AnyRenderOptions = RenderOptions | SvgRenderOptions;

/** A single animation scene whose content is any renderable input. */
export type AnimationScene = Omit<napi.AnimationScene, "node"> & {
  /** The content to render for this scene: JSX, an HTML string, or a node tree. */
  node: RenderInput;
};

/** Options for rendering scenes to an animated image. */
export type RenderAnimationOptions = DistributiveOmit<InnerRenderAnimationOptions, "scenes"> &
  SharedRenderExtras;

/** The subset of options the pipeline reads. */
type PipelineOptions = SharedRenderExtras & {
  width?: number;
  height?: number;
  css?: CssInput | readonly CssInput[];
  onWarning?: (warning: TakumiWarning) => void;
};

/** A render's options without the ones this pipeline reads itself, with `css` merged. */
function bindingOptions(options: PipelineOptions | undefined, css: CssInput[]): napi.RenderOptions {
  const {
    jsx: _jsx,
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

/** The functions that render images and SVG documents, on the shared renderer or one of your own. */
export type RenderFunctions = {
  render: {
    (element: RenderInput, options: SvgRenderOptions): Promise<string>;
    (element: RenderInput, options?: RenderOptions): Promise<RenderedImage>;
    (element: RenderInput, options?: AnyRenderOptions): Promise<RenderedImage | string>;
  };
  measure(element: RenderInput, options?: RenderOptions): Promise<napi.MeasuredNode>;
  renderAnimation(
    scenes: AnimationScene[],
    options: RenderAnimationOptions,
  ): Promise<RenderedImage>;
};

/** Whether `options` asks for an SVG document. */
function isSvg(options: AnyRenderOptions | undefined): options is SvgRenderOptions {
  return options?.format === "svg";
}

/** Builds the render functions on `provider`'s renderer. */
export function renderFunctions(provider: RendererProvider): RenderFunctions {
  function render(element: RenderInput, options: SvgRenderOptions): Promise<string>;
  function render(element: RenderInput, options?: RenderOptions): Promise<RenderedImage>;
  function render(
    element: RenderInput,
    options?: AnyRenderOptions,
  ): Promise<RenderedImage | string>;
  async function render(
    element: RenderInput,
    options?: AnyRenderOptions,
  ): Promise<RenderedImage | string> {
    options?.signal?.throwIfAborted();

    // The input converts once the renderer is in use, so a disposed renderer rejects first.
    return provider.use<RenderedImage | string>(async (renderer) => {
      const { node, inner } = await sceneOf(element, options);

      if (isSvg(options)) {
        const { format: _format, ...svg } = inner;

        return renderer.renderSvg(node, svg);
      }

      return renderer.render(node, inner);
    }, options);
  }

  return {
    render,
    async measure(element, options) {
      options?.signal?.throwIfAborted();

      return provider.use(async (renderer) => {
        const { node, inner } = await sceneOf(element, options);

        return renderer.measure(node, inner);
      }, options);
    },
    async renderAnimation(scenes, options) {
      options.signal?.throwIfAborted();

      return provider.use(
        async (renderer) => renderer.renderAnimation(await animationOf(scenes, options)),
        options,
      );
    },
  };
}

/** The JSX options of a render, whose warnings go where the render's own go. */
function jsxOptions(options?: PipelineOptions): FromJsxOptions {
  return { ...options?.jsx, onWarning: options?.onWarning ?? options?.jsx?.onWarning };
}

/** A scene's source as the renderer reads it, and the options its render takes. */
async function sceneOf(
  element: RenderInput,
  options?: PipelineOptions,
): Promise<{ node: unknown; inner: napi.RenderOptions }> {
  const node = await resolveDocument(element, jsxOptions(options));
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
  options: RenderAnimationOptions,
): Promise<napi.RenderAnimationOptions> {
  const jsx = jsxOptions(options);
  const resolved = await Promise.all(
    scenes.map(async (scene) => ({
      node: await resolveDocument(scene.node, jsx),
      duration: scene.duration,
    })),
  );
  const { css: _, emoji: _emoji, jsx: _jsx, ...forward } = options;

  return {
    ...forward,
    loadFallbacks: forward.loadFallbacks ?? defaultFallbacks({ emoji: options.emoji ?? "twemoji" }),
    css: mergeCss(options, []),
    scenes: resolved,
  };
}
