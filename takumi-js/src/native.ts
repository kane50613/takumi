import type { Cache } from "@takumi-rs/bindings-js";
import type { ElementTree } from "@takumi-rs/bindings-js/tools";
import { loadBackend } from "./backend/native";
import { Renderers } from "./backend/renderer";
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
  const provider = renderers.provider(options?.fonts);
  const renderer = rendererOf<NativeRendererChoice, never>(provider, () => undefined, options);

  renderers.adopt(renderer, provider, undefined);

  return renderer;
}

/**
 * The native renderers, which `takumi-js/pdf` renders on too.
 *
 * @internal
 */
export const renderers: Renderers = new Renderers(loadBackend);

const takumi = rendererOf<NativeRendererChoice, never>(renderers.shared, () => undefined);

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
 * const webp = await renderAnimation(
 *   [
 *     { node: <div tw="bg-red-500 w-full h-full" />, duration: 500 },
 *     { node: <div tw="bg-blue-500 w-full h-full" />, duration: 500 },
 *   ],
 *   { width: 600, height: 400, fps: 30, format: "webp" },
 * );
 * ```
 */
export const renderAnimation: Takumi<NativeRendererChoice>["renderAnimation"] =
  takumi.renderAnimation;

/** The cache of the renderer `render` and the other functions share. */
export const cache: Cache = takumi.cache;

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
