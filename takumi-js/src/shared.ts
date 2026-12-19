import type { Cache } from "@takumi-rs/bindings-js";
import type { ElementTree } from "@takumi-rs/bindings-js/tools";
import { loadBackend, loadPaintBackend } from "./backend";
import { RendererProvider } from "./backend/renderer";
import { type RenderFunctions, renderFunctions } from "./render";

/**
 * The renderer the top-level functions share.
 *
 * @internal
 */
export const shared: RendererProvider = new RendererProvider(loadBackend, [], loadPaintBackend);

const functions = renderFunctions(shared);

/**
 * Renders JSX, an HTML string, or an element tree into an image, fetching its fonts, images, and
 * emoji. With `format: "svg"` it renders an SVG document instead.
 *
 * @example
 * ```tsx
 * import { render } from "takumi-js";
 *
 * const png = await render(
 *   <div tw="bg-blue-500 text-white p-4">Hello World</div>,
 *   { width: 1200, height: 630 }
 * );
 * ```
 */
export const render: RenderFunctions["render"] = functions.render;

/**
 * Lays out JSX, an HTML string, or an element tree as {@link render} would, without painting it.
 *
 * @example
 * ```tsx
 * import { measure } from "takumi-js";
 *
 * const { width, height } = await measure(<span tw="text-xl">Hello World</span>);
 * ```
 */
export const measure: RenderFunctions["measure"] = functions.measure;

/**
 * Renders scenes in sequence into an animated WebP, APNG, or GIF, fetching their images once.
 *
 * @example
 * ```tsx
 * import { renderAnimation } from "takumi-js";
 *
 * const webp = await renderAnimation(
 *   [
 *     { node: <div tw="bg-red-500 w-full h-full" />, duration: 500 },
 *     { node: <div tw="bg-blue-500 w-full h-full" />, duration: 500 },
 *   ],
 *   { width: 600, height: 400, fps: 30, format: "webp" },
 * );
 * ```
 */
export const renderAnimation: RenderFunctions["renderAnimation"] = functions.renderAnimation;

/** The cache of the renderer `render` and the other top-level functions share. */
export const cache: Cache = shared.cache;

/**
 * Parses HTML into the element tree {@link render} reads back, as `render` parses an HTML string,
 * so a render of either draws the same image.
 *
 * @example
 * ```ts
 * import { fromHtml, render } from "takumi-js";
 *
 * const tree = await fromHtml('<div style="color: red">Hello</div>');
 * const png = await render(tree, { width: 1200, height: 630 });
 * ```
 */
export async function fromHtml(html: string): Promise<ElementTree> {
  return (await loadBackend()).fromHtml(html);
}
