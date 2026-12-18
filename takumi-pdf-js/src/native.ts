import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import type { PdfBindingRenderer, RenderJob as NativeJob } from "@takumi-rs/core";
import type { RendererOptions } from "../pkg/takumi_pdf_wasm";
import {
  BackendPdfRenderer,
  type PdfBackend,
  type PdfBinding,
  type SharedRenderer,
  sharedRenderer,
} from "./renderer";
import { initSync, wasmBackend } from "./wasm";

export * from "./api";
export { default, initSync } from "./wasm";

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
    unregisterFont: (family) => renderer.unregisterFont(family),
    clearFonts: () => renderer.clearFonts(),
    cacheStats: () => renderer.cacheStats(),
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
  : wasmBackend;

if (!Native) {
  initSync({ module: readFileSync(new URL("../pkg/takumi_pdf_wasm_bg.wasm", import.meta.url)) });
}

/** A PDF renderer holding registered fonts. Reuse one instance across renders. */
export class PdfRenderer extends BackendPdfRenderer {
  constructor(options?: RendererOptions) {
    super(backend, options);
  }
}

const shared = sharedRenderer(() => new PdfRenderer());

/** Renders with a lazily created shared {@link PdfRenderer}. */
export const render: SharedRenderer["render"] = shared.render;

/** Measures with a lazily created shared {@link PdfRenderer}. */
export const measure: SharedRenderer["measure"] = shared.measure;
