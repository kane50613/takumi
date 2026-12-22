import type { RenderInput } from "@takumi-rs/bindings-js";
import type { PaintOptions, PaintTree } from "@takumi-rs/wasm/paint";
import { loadPaint } from "./backend";
import type { RendererProvider } from "./backend/renderer";
import { shared } from "./shared";

/** Lays out JSX, an HTML string, or an element tree and returns what painting it would draw. */
export type PaintFunction = (input: RenderInput, options?: PaintOptions) => Promise<PaintTree>;

// A free function, not a method of `RendererProvider`, so a bundle that never paints leaves out the
// paint code and that chunk of the binary.

/** Builds `paint` on the renderer `provider` paints trees on. */
export function paintFunction(provider: RendererProvider): PaintFunction {
  return (input, options) =>
    provider
      .painter()
      .use(async (renderer) => (await loadPaint()).paint(renderer, input, options), options);
}

/**
 * Lays out JSX, an HTML string, or an element tree and returns what painting it would draw: its
 * boxes, shaped text, and paint steps. Paint trees come from WebAssembly: on the renderer
 * {@link render} shares, or, beside the native addon, on a WebAssembly renderer with its fonts.
 *
 * @example
 * ```tsx
 * import { paint } from "takumi-js";
 *
 * const tree = await paint(<div tw="text-6xl">Hello</div>, { width: 1200, height: 630 });
 * ```
 */
export function paint(input: RenderInput, options?: PaintOptions): Promise<PaintTree> {
  return paintFunction(shared)(input, options);
}
