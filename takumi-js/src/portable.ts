import type { Cache } from "@takumi-rs/bindings-js";
import type { ElementTree } from "@takumi-rs/bindings-js/tools";
import type { InitInput } from "@takumi-rs/wasm";
import { loadBackend } from "./backend/wasm";
import type { BackendModule } from "./backend/wasm-init";
import { Renderers } from "./backend/renderer";
import type { Takumi } from "./render";
import { type Renderer, type RendererOptions, rendererOf } from "./renderer";

/** The WebAssembly entry point's choice: the binary for the shared renderer. */
export type WasmRendererChoice = {
  /** The WebAssembly binary for the shared renderer, the one `@takumi-rs/wasm/auto` picks when omitted. */
  module?: InitInput | Promise<InitInput> | { default: InitInput };
};

/** Options for {@link createRenderer} on WebAssembly. */
export type WasmRendererOptions = RendererOptions & {
  /** The WebAssembly binary, the one `@takumi-rs/wasm/auto` picks when omitted. */
  module?: BackendModule;
};

/**
 * A WebAssembly renderer with its own fonts, cache, and memory, apart from the one {@link render}
 * shares. `dispose` releases its WebAssembly memory.
 *
 * @example
 * ```tsx
 * import { createRenderer } from "takumi-js/wasm";
 * import module from "@takumi-rs/wasm/takumi_wasm_bg.wasm";
 *
 * using renderer = createRenderer({ module });
 * const png = await renderer.render(<div tw="text-6xl">Hello</div>, { width: 1200, height: 630 });
 * ```
 */
export function createRenderer(options?: WasmRendererOptions): Renderer<Record<never, never>> {
  const provider = renderers.provider(options?.fonts);
  const renderer = rendererOf<Record<never, never>, BackendModule>(
    provider,
    () => options?.module,
    options,
  );

  renderers.adopt(renderer, provider, options?.module);

  return renderer;
}

/**
 * The WebAssembly renderers, which `takumi-js/wasm/pdf` and `takumi-js/paint` render on too.
 *
 * @internal
 */
export const renderers: Renderers<BackendModule> = new Renderers<BackendModule>(loadBackend);

const takumi = rendererOf<WasmRendererChoice, BackendModule>(
  renderers.shared,
  (choice) => choice?.module,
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
 * Renders scenes in sequence into an animated WebP, APNG, or GIF, fetching their images once.
 *
 * @example
 * ```tsx
 * import { renderAnimation } from "takumi-js/wasm";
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
export const renderAnimation: Takumi<WasmRendererChoice>["renderAnimation"] =
  takumi.renderAnimation;

/** The cache of the WebAssembly renderer `render` and the other functions share. */
export const cache: Cache = takumi.cache;

/**
 * Parses HTML into the element tree {@link render} reads back, as `render` parses an HTML string,
 * so a render of either draws the same image. It loads the WebAssembly binary first, `module` or
 * the one `@takumi-rs/wasm/auto` picks, unless a render already loaded one.
 *
 * @example
 * ```ts
 * import { fromHtml, render } from "takumi-js/wasm";
 *
 * const tree = await fromHtml('<div style="color: red">Hello</div>');
 * const png = await render(tree, { width: 1200, height: 630 });
 * ```
 */
export async function fromHtml(html: string, options?: WasmRendererChoice): Promise<ElementTree> {
  return (await loadBackend(options?.module)).fromHtml(html);
}
