import type { Backend, PaintBackend, PdfBackend } from "./types";
import { initWasm, type WasmBinary, type WasmBindings } from "./wasm-init";

// A dynamic import keeps bundlers from inlining the addon, whose `.node` binary must resolve from
// node_modules at runtime.
export const loadBackend = (): Promise<Backend> =>
  import("@takumi-rs/core").catch((cause) => {
    throw new Error(
      'Failed to load the native @takumi-rs/core backend. On a runtime without the native addon, such as a WebContainer, run with the "browser" export condition to render with WebAssembly.',
      { cause },
    );
  });

/** The addon's module holds the PDF functions beside the renderer. */
export const loadPdf = (): Promise<PdfBackend> => import("@takumi-rs/core");

/**
 * Imports `specifier` once the code runs, where no bundler follows it, so a Node.js bundle that
 * never paints needs no `@takumi-rs/wasm`, which `takumi-js` only takes as an optional peer.
 */
function importAtRuntime<T>(specifier: string): Promise<T> {
  return import(
    /* webpackIgnore: true */ /* turbopackIgnore: true */ /* @vite-ignore */ specifier
  ).catch((cause) => {
    throw new Error(
      "Painting a tree runs on WebAssembly, even beside the native addon. Install @takumi-rs/wasm at the version of takumi-js.",
      { cause },
    );
  });
}

/** The addon has no paint trees, so they paint on the WebAssembly binding. */
export const loadPaintBackend: (() => Promise<Backend>) | undefined = () =>
  initWasm(
    () => importAtRuntime<WasmBindings>("@takumi-rs/wasm"),
    () => importAtRuntime<WasmBinary>("@takumi-rs/wasm/auto"),
  );

export const loadPaint = (): Promise<PaintBackend> =>
  importAtRuntime<PaintBackend>("@takumi-rs/wasm/paint");
