import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import type { Cache } from "@takumi-rs/bindings-js";
import type { PdfBindingRenderer, RenderJob as NativeJob } from "@takumi-rs/core";
import type { RendererOptions } from "./api";
import {
  BackendPdfRenderer,
  type PdfBackend,
  type PdfBinding,
  type Renderer,
  type RendererFunctions,
  renderFunctions,
  rendererOn,
} from "./renderer";
import { wasmBackend } from "./wasm";

export * from "./api";
export type { Renderer } from "./renderer";

const require = createRequire(import.meta.url);

/** The native renderer, unless no prebuilt `@takumi-rs/core` binary matches this platform. */
function loadNative(): typeof PdfBindingRenderer | undefined {
  try {
    const core: { PdfBindingRenderer?: typeof PdfBindingRenderer } = require("@takumi-rs/core");
    const Native = core.PdfBindingRenderer;

    return typeof Native?.prototype.beginPdf === "function" ? Native : undefined;
  } catch {
    return undefined;
  }
}

/** The native renderer's job and font methods under the names the wasm binding gives them. */
function nativeBinding(renderer: PdfBindingRenderer): PdfBinding<NativeJob> {
  return {
    registerFont: (font, key) => renderer.registerFont(font, key),
    cachedFonts: (key, pin) => renderer.cachedFonts(key, pin),
    cacheStats: () => renderer.cacheStats(),
    clearCache: (kind) => renderer.clearCache(kind),
    // The addon frees the renderer when it is collected.
    free: () => {},
    begin: (source, options, plan, output) => renderer.beginPdf(source, options, plan, output),
    step: (job, answer, blobs, signal) => renderer.step(job, answer, blobs, signal),
    closeJob: (job) => renderer.closeJob(job),
  };
}

const Native = loadNative();

/** The native renderer, which renders on a thread pool, or wasm where no binary matches. */
const backend: PdfBackend = Native
  ? {
      module: { isLoaded: () => true, whenLoaded: () => Promise.resolve() },
      create: (options) => nativeBinding(new Native(options)),
    }
  : {
      ...wasmBackend,
      source: async () => readFileSync(new URL("../pkg/takumi_pdf_wasm_bg.wasm", import.meta.url)),
    };

/**
 * A renderer with its own fonts and memory, apart from the one {@link render} shares.
 *
 * @example
 * ```tsx
 * import { createRenderer } from "takumi-pdf";
 *
 * using renderer = createRenderer({ fonts: ["https://example.com/Inter.woff2"] });
 * const pdf = await renderer.render(<Invoice />);
 * ```
 */
export function createRenderer(options?: RendererOptions): Renderer {
  return rendererOn(backend, options);
}

const shared = new BackendPdfRenderer(backend);
const functions: RendererFunctions = renderFunctions(() => shared);

/** The cache of the renderer {@link render} and {@link measure} share. */
export const cache: Cache = shared.cache;

/** Renders a node tree, JSX, or an HTML string to PDF bytes with a shared renderer. */
export const render: RendererFunctions["render"] = functions.render;

/** Lays out a node tree as {@link render} would, without rendering it, and returns its size in CSS px. */
export const measure: RendererFunctions["measure"] = functions.measure;
