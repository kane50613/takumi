import {
  type Awaitable,
  type WarningOptions,
  warn,
  type JsonSource,
  type ListedFont,
  type WasmBinding,
  WasmModule,
} from "@takumi-rs/bindings-js";
import type { Node } from "@takumi-rs/helpers";
import initWasm, {
  type InitInput,
  type InitOutput,
  initSync as initWasmSync,
  type MeasuredSize,
  type MeasureOptions,
  PdfRenderer as WasmPdfRenderer,
  type PdfOutput,
  type PdfRenderOptions,
  type RegisteredFamily,
  type RendererOptions,
  type RenderNeeds,
  type SyncInitInput,
} from "../pkg/takumi_pdf_wasm";

type Source = Node | string | JsonSource;

/** A renderer that lays out and writes PDFs: the wasm one on the calling thread, or the native one on its workers. */
export type PdfBinding = WasmBinding<RegisteredFamily> & {
  renderPdf(
    source: Source,
    options: PdfRenderOptions,
    signal?: AbortSignal,
  ): Awaitable<Uint8Array<ArrayBuffer>>;
  renderPdfWithLayout(
    source: Source,
    options: PdfRenderOptions,
    signal?: AbortSignal,
  ): Awaitable<PdfOutput>;
  measurePdf(
    source: Source,
    options: MeasureOptions,
    signal?: AbortSignal,
  ): Awaitable<MeasuredSize>;
  pdfNeeds(
    source: Source,
    options: PdfRenderOptions,
    fonts?: ListedFont[],
    signal?: AbortSignal,
  ): Awaitable<RenderNeeds>;
};

/** How an entry point reaches the native binding, and the wasm file for where that one does not load. */
export type NativeSource = {
  core: () => Promise<{ NativeRenderer: new (options?: RendererOptions) => PdfBinding }>;
  wasm: () => Promise<InitInput>;
};

let fallback: string | undefined;
let printedFallback = false;
let native: NativeSource | undefined;
const wasm = new WasmModule<InitInput, SyncInitInput, InitOutput>(initWasm, initWasmSync, () =>
  native?.wasm(),
);
let loading: Promise<void> | undefined;
let Renderer: (new (options?: RendererOptions) => PdfBinding) | undefined;

/** Renders with the native binding `source` loads on the first render. */
export function useNative(source: NativeSource): void {
  native = source;
}

async function loadNative({ core }: NativeSource): Promise<void> {
  fallback = undefined;
  // Deno asks for permission to load an addon, and WebContainer cannot load one.
  if (!process.versions.deno && !process.versions.webcontainer) {
    try {
      Renderer = (await core()).NativeRenderer;

      return;
    } catch (error) {
      fallback = `PDFs render with WebAssembly on the JavaScript thread, because @takumi-rs/core did not load. See https://takumi.kane.tw/docs/pdf/runtimes\n${error instanceof Error ? error.message : error}`;
    }
  }

  await init();
  Renderer = WasmPdfRenderer;
}

function reportFallback({ onWarning }: WarningOptions = {}): void {
  if (!fallback || (!onWarning && printedFallback)) {
    return;
  }

  printedFallback ||= !onWarning;
  warn(onWarning, "backend-fallback", fallback);
}

/** The binding every renderer is made from: the wasm one, unless {@link useNative} named another. */
export const binding = {
  isLoaded: (): boolean => (native ? Renderer !== undefined : wasm.isLoaded()),
  // `registerFont` passes no options, so the render after it reports the fallback.
  whenLoaded: async (options?: WarningOptions): Promise<unknown> => {
    if (!native || (Renderer === WasmPdfRenderer && wasm.failure)) {
      return wasm.whenLoaded();
    }

    try {
      await (loading ??= loadNative(native).catch((error: unknown) => {
        loading = undefined;
        throw error;
      }));
    } catch (error) {
      reportFallback(options);
      throw error;
    }
    if (options) {
      reportFallback(options);
    }
  },
  create: (options?: RendererOptions): PdfBinding => new (Renderer ?? WasmPdfRenderer)(options),
};

/** Loads the wasm module for `takumi-pdf/no-init`. The other entries load it automatically. */
export default function init(
  source?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>,
): Promise<InitOutput> {
  return wasm.init(source);
}

/** Loads the wasm module from its bytes or a compiled `WebAssembly.Module`. */
export function initSync(source: { module: SyncInitInput } | SyncInitInput): InitOutput {
  return wasm.initSync(source);
}
