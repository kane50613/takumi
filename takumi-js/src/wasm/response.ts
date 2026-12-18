import { render, type WasmRendererChoice } from "../portable";
import type { RenderInput } from "../render";
import {
  ImageResponseBase,
  type ImageResponseOptions as Options,
} from "../response/image-response";

export type { ImageResponseResult } from "../response/image-response";

export type ImageResponseOptions = Options<WasmRendererChoice>;

/**
 * A `Response` with an image WebAssembly draws, compatible with `next/og`'s `ImageResponse`.
 *
 * @example
 * ```tsx
 * import { ImageResponse } from "takumi-js/wasm/response";
 *
 * export default {
 *   fetch: () => new ImageResponse(<h1 tw="text-6xl">Hello World</h1>, { width: 1200, height: 630 }),
 * };
 * ```
 */
export class ImageResponse extends ImageResponseBase<WasmRendererChoice> {
  constructor(component: RenderInput, options?: ImageResponseOptions) {
    super(render, component, options);
  }
}

export default ImageResponse;
