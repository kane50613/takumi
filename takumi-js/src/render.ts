import type * as napi from "@takumi-rs/core";
import {
  type CssInput,
  defaultFallbacks,
  type EmojiType,
  type FetchOptions,
  type FromJsxOptions,
  type RenderInput,
  type Reported,
  reporter,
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
export type ImageRenderOptions = InnerRenderOptions & SharedRenderExtras;

/** Options for a render to an SVG document. */
export type SvgRenderOptions = InnerSvgRenderOptions & { format: "svg" } & SharedRenderExtras;

/** Options for a render: to an image, or with `format: "svg"` to an SVG document. */
export type RenderOptions = ImageRenderOptions | SvgRenderOptions;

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
  report?: boolean;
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
    (element: RenderInput, options: SvgRenderOptions & { report: true }): Promise<Reported<string>>;
    (element: RenderInput, options: SvgRenderOptions): Promise<string>;
    (
      element: RenderInput,
      options: ImageRenderOptions & { report: true },
    ): Promise<Reported<RenderedImage>>;
    (element: RenderInput, options?: ImageRenderOptions): Promise<RenderedImage>;
    (
      element: RenderInput,
      options: RenderOptions & { report: true },
    ): Promise<Reported<RenderedImage> | Reported<string>>;
    (element: RenderInput, options?: RenderOptions): Promise<RenderedImage | string>;
  };
  measure: {
    (
      element: RenderInput,
      options: ImageRenderOptions & { report: true },
    ): Promise<Reported<napi.MeasuredNode>>;
    (element: RenderInput, options?: ImageRenderOptions): Promise<napi.MeasuredNode>;
  };
  renderAnimation: {
    (
      scenes: AnimationScene[],
      options: RenderAnimationOptions & { report: true },
    ): Promise<Reported<RenderedImage>>;
    (scenes: AnimationScene[], options: RenderAnimationOptions): Promise<RenderedImage>;
  };
};

/** Whether `options` asks for an SVG document. */
function isSvg(options: RenderOptions | undefined): options is SvgRenderOptions {
  return options?.format === "svg";
}

/** Builds the render functions on `provider`'s renderer. */
export function renderFunctions(provider: RendererProvider): RenderFunctions {
  function render(
    element: RenderInput,
    options: SvgRenderOptions & { report: true },
  ): Promise<Reported<string>>;
  function render(element: RenderInput, options: SvgRenderOptions): Promise<string>;
  function render(
    element: RenderInput,
    options: ImageRenderOptions & { report: true },
  ): Promise<Reported<RenderedImage>>;
  function render(element: RenderInput, options?: ImageRenderOptions): Promise<RenderedImage>;
  function render(
    element: RenderInput,
    options: RenderOptions & { report: true },
  ): Promise<Reported<RenderedImage> | Reported<string>>;
  function render(element: RenderInput, options?: RenderOptions): Promise<RenderedImage | string>;
  async function render(
    element: RenderInput,
    options?: RenderOptions,
  ): Promise<RenderedImage | string | Reported<RenderedImage> | Reported<string>> {
    options?.signal?.throwIfAborted();

    // The input converts once the renderer is in use, so a disposed renderer rejects first.
    return provider.use<RenderedImage | string | Reported<RenderedImage> | Reported<string>>(
      async (renderer) => {
        const { node, inner, warnings } = await sceneOf(element, options);

        if (isSvg(options)) {
          const { format: _format, ...svg } = inner;

          return options.report
            ? withWarnings(warnings, await renderer.renderSvg(node, { ...svg, report: true }))
            : renderer.renderSvg(node, svg);
        }

        return options?.report
          ? withWarnings(warnings, await renderer.render(node, { ...inner, report: true }))
          : renderer.render(node, inner);
      },
    );
  }

  function measure(
    element: RenderInput,
    options: ImageRenderOptions & { report: true },
  ): Promise<Reported<napi.MeasuredNode>>;
  function measure(element: RenderInput, options?: ImageRenderOptions): Promise<napi.MeasuredNode>;
  async function measure(
    element: RenderInput,
    options?: ImageRenderOptions,
  ): Promise<napi.MeasuredNode | Reported<napi.MeasuredNode>> {
    options?.signal?.throwIfAborted();

    return provider.use<napi.MeasuredNode | Reported<napi.MeasuredNode>>(async (renderer) => {
      const { node, inner, warnings } = await sceneOf(element, options);

      return options?.report
        ? withWarnings(warnings, await renderer.measure(node, { ...inner, report: true }))
        : renderer.measure(node, inner);
    });
  }

  function renderAnimation(
    scenes: AnimationScene[],
    options: RenderAnimationOptions & { report: true },
  ): Promise<Reported<RenderedImage>>;
  function renderAnimation(
    scenes: AnimationScene[],
    options: RenderAnimationOptions,
  ): Promise<RenderedImage>;
  async function renderAnimation(
    scenes: AnimationScene[],
    options: RenderAnimationOptions,
  ): Promise<RenderedImage | Reported<RenderedImage>> {
    options.signal?.throwIfAborted();

    return provider.use<RenderedImage | Reported<RenderedImage>>(async (renderer) => {
      const { animation, warnings } = await animationOf(scenes, options);

      return options.report
        ? withWarnings(warnings, await renderer.renderAnimation({ ...animation, report: true }))
        : renderer.renderAnimation(animation);
    });
  }

  return { render, measure, renderAnimation };
}

function withWarnings<T>(warnings: TakumiWarning[] | undefined, result: Reported<T>): Reported<T> {
  return warnings?.length ? { ...result, warnings: warnings.concat(result.warnings) } : result;
}

function conversion(options?: PipelineOptions): {
  jsx: FromJsxOptions;
  warnings?: TakumiWarning[];
} {
  const onWarning = options?.onWarning ?? options?.jsx?.onWarning;

  if (!options?.report) {
    return { jsx: { ...options?.jsx, onWarning } };
  }

  const warnings: TakumiWarning[] = [];
  const notify = reporter(onWarning);

  return {
    warnings,
    jsx: {
      ...options.jsx,
      onWarning(warning) {
        warnings.push(warning);
        notify([warning]);
      },
    },
  };
}

/** A scene's source as the renderer reads it, and the options its render takes. */
async function sceneOf(
  element: RenderInput,
  options?: PipelineOptions,
): Promise<{ node: unknown; inner: napi.RenderOptions; warnings?: TakumiWarning[] }> {
  const { jsx, warnings } = conversion(options);
  const node = await resolveDocument(element, jsx);
  const layout = bindingOptions(options, mergeCss(options, []));

  return {
    node,
    warnings,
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
): Promise<{ animation: napi.RenderAnimationOptions; warnings?: TakumiWarning[] }> {
  const { jsx, warnings } = conversion(options);
  const resolved = await Promise.all(
    scenes.map(async (scene) => ({
      node: await resolveDocument(scene.node, jsx),
      duration: scene.duration,
    })),
  );
  const { css: _, emoji: _emoji, jsx: _jsx, report: _report, ...forward } = options;

  const animation = {
    ...forward,
    loadFallbacks: forward.loadFallbacks ?? defaultFallbacks({ emoji: options.emoji ?? "twemoji" }),
    css: mergeCss(options, []),
    scenes: resolved,
  };

  return { animation, warnings };
}
