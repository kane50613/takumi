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
import type {
  InitInput,
  InitOutput,
  MeasuredSize,
  MeasureOptions,
  PdfOutput,
  PdfRenderOptions,
  RegisteredFamily,
  RendererOptions,
  RenderNeeds,
  SyncInitInput,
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

/** The wasm-bindgen entry points loaded when rendering with WebAssembly. */
export type WasmGlue = {
  init: (
    module_or_path?:
      | { module_or_path: InitInput | Promise<InitInput> }
      | InitInput
      | Promise<InitInput>,
  ) => Promise<InitOutput>;
  initSync: (module: { module: SyncInitInput } | SyncInitInput) => InitOutput;
  PdfRenderer: new (options?: RendererOptions) => PdfBinding;
};

/** How an entry point reaches the native binding, and the wasm file for where that one does not load. */
export type NativeSource = {
  core: () => Promise<{ NativeRenderer: new (options?: RendererOptions) => PdfBinding }>;
  wasm: () => Promise<InitInput>;
  wasmGlue?: () => Promise<{ wasmGlue: WasmGlue }>;
  wasmGlueSync?: () => { wasmGlue: WasmGlue };
};

let fallback: string | undefined;
let printedFallback = false;
let native: NativeSource | undefined;
let glue: WasmGlue | undefined;
let wasm: WasmModule<InitInput, SyncInitInput, InitOutput> | undefined;
let loading: Promise<void> | undefined;
let Renderer: (new (options?: RendererOptions) => PdfBinding) | undefined;

/** Registers the wasm-bindgen glue, keeping it out of native-first entry points until needed. */
export function useWasm(loaded: WasmGlue): void {
  glue = loaded;
  wasm ??= new WasmModule<InitInput, SyncInitInput, InitOutput>(loaded.init, loaded.initSync, () =>
    native?.wasm(),
  );
}

async function ensureWasm(): Promise<{
  glue: WasmGlue;
  wasm: WasmModule<InitInput, SyncInitInput, InitOutput>;
}> {
  if (glue && wasm) {
    return { glue, wasm };
  }

  const loaded = native?.wasmGlue ? await native.wasmGlue() : await import("./wasm-glue");

  useWasm(loaded.wasmGlue);

  if (!glue || !wasm) {
    throw new Error("Failed to load WebAssembly binding");
  }

  return { glue, wasm };
}

function ensureWasmSync(): {
  glue: WasmGlue;
  wasm: WasmModule<InitInput, SyncInitInput, InitOutput>;
} {
  if (glue && wasm) {
    return { glue, wasm };
  }

  if (native?.wasmGlueSync) {
    useWasm(native.wasmGlueSync().wasmGlue);
    if (glue && wasm) {
      return { glue, wasm };
    }
  }

  throw new Error("Call init() before rendering");
}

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

  const loaded = await ensureWasm();

  await loaded.wasm.init();
  Renderer = loaded.glue.PdfRenderer;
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
  isLoaded: (): boolean => (native ? Renderer !== undefined : (wasm?.isLoaded() ?? false)),
  // `registerFont` passes no options, so the render after it reports the fallback.
  whenLoaded: async (options?: WarningOptions): Promise<unknown> => {
    if (!native || (glue && Renderer === glue.PdfRenderer && wasm?.failure)) {
      return wasm ? wasm.whenLoaded() : Promise.reject(new Error("Call init() before rendering"));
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
  create: (options?: RendererOptions): PdfBinding =>
    new (Renderer ?? ensureWasmSync().glue.PdfRenderer)(options),
};

/** Loads the wasm module for `takumi-pdf/no-init`. The other entries load it automatically. */
export default function init(
  source?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>,
): Promise<InitOutput> {
  if (wasm) {
    return wasm.init(source);
  }

  return ensureWasm().then(({ wasm: module }) => module.init(source));
}

/** Loads the wasm module from its bytes or a compiled `WebAssembly.Module`. */
export function initSync(source: { module: SyncInitInput } | SyncInitInput): InitOutput {
  return ensureWasmSync().wasm.initSync(source);
}
