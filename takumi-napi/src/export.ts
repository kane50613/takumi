import type { RendererOptions } from "../index";
import { Renderer as RendererInternal } from "../index";
import { ImageRenderer } from "@takumi-rs/bindings-js";
export type { TakumiWarning } from "@takumi-rs/bindings-js";
export type * from "../index";
export { setGlyphCacheMaxBytes } from "../index";

/**
 * The renderer without its JavaScript side, for `takumi-pdf`.
 *
 * @internal
 */
export { Renderer as NativeRenderer } from "../index";

export type {
  RenderOptions,
  RenderAnimationOptions,
  SvgRenderOptions,
  PrepareOptions,
  PreparedRenderOptions,
  PrepareAnimationOptions,
  PreparedSource,
  PreparedAnimation,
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

export class Renderer extends ImageRenderer<Buffer<ArrayBuffer>, RendererInternal> {
  constructor(options?: RendererOptions) {
    super(new RendererInternal(options));
  }
}
