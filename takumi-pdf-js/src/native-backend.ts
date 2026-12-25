import type { PdfBindingRenderer } from "@takumi-rs/core";
import type { InitInput, InitOutput } from "../pkg/takumi_pdf_wasm";
import type { PdfBackend, PdfBinding } from "./renderer";
import initWasm, { wasmBackend } from "./wasm";

let Native: typeof PdfBindingRenderer | undefined;
let loaded = false;
let loading: Promise<void> | undefined;
let readWasm: (() => Promise<InitInput>) | undefined;

/** Sets how an entry point reads the wasm binary, which each bundler finds in its own way. */
export function setWasmReader(read: () => Promise<InitInput>): void {
  readWasm = read;
}

/** Loads the wasm module from `source`, or by default from the binary this package ships. */
export default function init(
  source?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>,
): Promise<InitOutput> {
  if (source !== undefined || !readWasm) {
    return initWasm(source);
  }

  const bytes = readWasm();

  // A module already loading leaves `bytes` unread, so a failure to read them has no other handler.
  bytes.catch(() => {});

  return initWasm({ module_or_path: bytes });
}

/**
 * The binding's renderer. Turbopack fails to bundle a `.node` file, so the branch Next.js keeps
 * leaves the import to the server. Where Next.js only traces this package, it follows the other one.
 */
async function importNative(): Promise<typeof PdfBindingRenderer> {
  const { PdfBindingRenderer } = await (process.env.NEXT_RUNTIME
    ? import(/* webpackIgnore: true */ /* turbopackIgnore: true */ "@takumi-rs/core")
    : import("@takumi-rs/core"));

  if (typeof PdfBindingRenderer?.prototype.renderPdf !== "function") {
    throw new Error("The installed @takumi-rs/core is too old to render PDFs.");
  }

  return PdfBindingRenderer;
}

const docsUrl = "https://takumi.kane.tw/docs/pdf/runtimes";

async function load(): Promise<void> {
  // Deno asks for permission to load an addon, and WebContainer cannot load one.
  if (process.versions.deno || process.versions.webcontainer) {
    await init();
  } else {
    try {
      Native = await importNative();
    } catch (cause) {
      await init().catch((error: unknown) => {
        throw new AggregateError(
          [cause, error],
          `takumi-pdf found neither @takumi-rs/core nor its own WebAssembly binary. See ${docsUrl}`,
        );
      });
      console.warn(
        `takumi: PDFs render with WebAssembly on the JavaScript thread, because @takumi-rs/core did not load. See ${docsUrl}\n${cause instanceof Error ? cause.message : cause}`,
      );
    }
  }

  loaded = true;
}

/** The native renderer's PDF methods under the names the wasm binding gives them. */
function nativeBinding(renderer: PdfBindingRenderer): PdfBinding {
  return {
    registerFont: (font, key) => renderer.registerFont(font, key),
    cacheFont: (font, key, lease) => renderer.cacheFont(font, key, lease),
    cachedFonts: (key, pin, lease) => renderer.cachedFonts(key, pin, lease),
    cacheFontFile: (url, data, lease) => renderer.cacheFontFile(url, data, lease),
    cachedFontFile: (url, lease) => renderer.cachedFontFile(url, lease),
    leaseFonts: () => renderer.leaseFonts(),
    releaseFonts: (lease) => renderer.releaseFonts(lease),
    dropFonts: (keys) => renderer.dropFonts(keys),
    unregisterFont: (family) => renderer.unregisterFont(family),
    clearFonts: () => renderer.clearFonts(),
    cacheStats: () => renderer.cacheStats(),
    // The addon frees the renderer when it is collected.
    free: () => {},
    render: (source, options, signal) => renderer.renderPdf(source, options, signal),
    measure: (source, options, signal) => renderer.measurePdf(source, options, signal),
    needs: (source, options, fonts, signal) => renderer.pdfNeeds(source, options, fonts, signal),
  };
}

/** The native binding, loaded by the first render, or the wasm one where it does not load. */
export const nativeBackend: PdfBackend = {
  module: {
    isLoaded: () => loaded,
    whenLoaded: () =>
      (loading ??= load().catch((error: unknown) => {
        loading = undefined;
        throw error;
      })),
  },
  create: (options) => (Native ? nativeBinding(new Native(options)) : wasmBackend.create(options)),
};
