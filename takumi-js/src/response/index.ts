import { render } from "../native";
import type { RenderInput } from "@takumi-rs/bindings-js";
import type { NativeRendererChoice } from "../render";
import { ImageResponseBase, type ImageResponseOptions } from "./image-response";

export type { ImageResponseOptions, ImageResponseResult } from "./image-response";

/**
 * A `Response` with an image the native renderer draws, compatible with `next/og`'s `ImageResponse`.
 *
 * @example
 * ```tsx
 * import { ImageResponse } from "takumi-js";
 *
 * export function GET() {
 *   return new ImageResponse(
 *     <div tw="flex h-full w-full items-center justify-center bg-white">
 *       <h1 tw="text-6xl font-bold">Hello World</h1>
 *     </div>,
 *     { width: 1200, height: 630 }
 *   );
 * }
 * ```
 */
export class ImageResponse extends ImageResponseBase<NativeRendererChoice> {
  constructor(component: RenderInput, options?: ImageResponseOptions) {
    super(render, component, options);
  }
}

export default ImageResponse;
