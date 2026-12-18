import { loadBackend } from "./backend/native";
import { RendererProvider } from "./backend/renderer";
import type { Cache } from "./cache";
import type { NativeRendererChoice, Takumi } from "./render";
import { type Renderer, type RendererOptions, rendererOf } from "./renderer";

/**
 * A native renderer with its own fonts, cache, and memory, apart from the one {@link render} shares.
 *
 * @example
 * ```tsx
 * import { createRenderer } from "takumi-js";
 *
 * const renderer = createRenderer({ fonts: ["https://example.com/Inter.woff2"] });
 * const png = await renderer.render(<div tw="text-6xl">Hello</div>, { width: 1200, height: 630 });
 *
 * renderer.dispose();
 * ```
 */
export function createRenderer(options?: RendererOptions): Renderer<NativeRendererChoice> {
  return rendererOf(new RendererProvider(loadBackend, options?.fonts), () => undefined, options);
}

const takumi = createRenderer();

/**
 * Renders a React element, HTML string, or node tree into an image on the native renderer,
 * fetching its fonts, images, and emoji. With `format: "svg"` it renders an SVG document instead.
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
export const render: Takumi<NativeRendererChoice>["render"] = takumi.render;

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
export const measure: Takumi<NativeRendererChoice>["measure"] = takumi.measure;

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
export const renderAnimation: Takumi<NativeRendererChoice>["renderAnimation"] =
  takumi.renderAnimation;

/** The cache of the renderer `render` and the other functions share. */
export const cache: Cache = takumi.cache;
