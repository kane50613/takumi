import { loadBackend } from "./backend/native";
import { RendererProvider } from "./backend/renderer";
import { type Cache, createCache } from "./cache";
import { createTakumi, type NativeRendererChoice, type Takumi } from "./render";

const provider = new RendererProvider(loadBackend);
const takumi = createTakumi<NativeRendererChoice>(
  async (choice) => choice?.renderer ?? provider.get(),
);

/**
 * Renders a React element, HTML string, or node tree into an image on the native renderer,
 * fetching its fonts, images, and emoji.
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
export const renderSvg: Takumi<NativeRendererChoice>["renderSvg"] = takumi.renderSvg;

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
export const cache: Cache = createCache(provider);
