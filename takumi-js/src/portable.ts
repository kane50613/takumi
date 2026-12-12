import type { Renderer, InitInput } from "@takumi-rs/wasm";
import { loadBackend } from "./backend/wasm";
import type { BackendModule } from "./backend/wasm-init";
import { RendererProvider } from "./backend/renderer";
import { type Cache, createCache } from "./cache";
import { createTakumi, type Takumi } from "./render";

/** The WebAssembly entry point's choice: a renderer of your own, or the binary for the shared one. */
export type WasmRendererChoice = {
  /** The renderer to use instead of the one `takumi-js/wasm` shares. */
  renderer?: Renderer;
  /** The WebAssembly binary for the shared renderer, the one `@takumi-rs/wasm/auto` picks when omitted. */
  module?: InitInput | Promise<InitInput> | { default: InitInput };
};

const provider = new RendererProvider<BackendModule>(loadBackend);
const takumi = createTakumi<WasmRendererChoice>(
  async (choice) => choice?.renderer ?? provider.get(choice?.module),
);

/**
 * Renders a React element, HTML string, or node tree into an image with WebAssembly,
 * fetching its fonts, images, and emoji.
 *
 * @example
 * ```tsx
 * import { render } from "takumi-js/wasm";
 *
 * const buffer = await render(
 *   <div tw="bg-blue-500 text-white p-4">Hello World</div>,
 *   { width: 1200, height: 630 }
 * );
 * ```
 */
export const render: Takumi<WasmRendererChoice>["render"] = takumi.render;

/**
 * Lays out a React element, HTML string, or node tree as {@link render} would, without painting it.
 *
 * @example
 * ```tsx
 * import { measure } from "takumi-js/wasm";
 *
 * const { width, height } = await measure(<span tw="text-xl">Hello World</span>);
 * ```
 */
export const measure: Takumi<WasmRendererChoice>["measure"] = takumi.measure;

/**
 * Renders a React element, HTML string, or node tree as {@link render} would, into an SVG document.
 *
 * @example
 * ```tsx
 * import { renderSvg } from "takumi-js/wasm";
 *
 * const svg = await renderSvg(
 *   <div tw="bg-blue-500 text-white p-4">Hello World</div>,
 *   { width: 1200, height: 630 }
 * );
 * ```
 */
export const renderSvg: Takumi<WasmRendererChoice>["renderSvg"] = takumi.renderSvg;

/**
 * Renders scenes in sequence into an animated WebP, APNG, or GIF, fetching their images once.
 *
 * @example
 * ```tsx
 * import { renderAnimation } from "takumi-js/wasm";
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
export const renderAnimation: Takumi<WasmRendererChoice>["renderAnimation"] =
  takumi.renderAnimation;

/** The cache of the WebAssembly renderer `render` and the other functions share. */
export const cache: Cache = createCache(provider);
