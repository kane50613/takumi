import initWasm, {
  type InitInput,
  type InitOutput,
  type SyncInitInput,
  initSync as initWasmSync,
  Renderer as RendererInternal,
  type Node,
  type RendererOptions,
} from "../pkg/takumi_wasm";
import {
  ImageRenderer,
  WasmModule,
  type PreparedRenderOptions,
  type PreparedSource,
  type RenderOptions,
} from "@takumi-rs/bindings-js";
export type { TakumiWarning } from "@takumi-rs/bindings-js";
export * from "../pkg/takumi_wasm";
export type {
  RenderOptions,
  RenderAnimationOptions,
  SvgRenderOptions,
  PrepareOptions,
  PreparedRenderOptions,
  PrepareAnimationOptions,
  PreparedSource,
  PreparedAnimation,
  AnimationOutputFormatOptions,
  FontLoader,
  ImageLoader,
  ImagesInput,
  FallbackFontsLoader,
  OutputFormatOptions,
  PrepareImagesInput,
} from "@takumi-rs/bindings-js";
export type {
  DefaultFallbacksOptions,
  Fallback,
  FallbackAsset,
  FallbacksLoader,
} from "@takumi-rs/bindings-js";
export { defaultFallbacks, Prepared } from "@takumi-rs/bindings-js";

const wasm = new WasmModule<InitInput, SyncInitInput, InitOutput>(initWasm, initWasmSync);

/**
 * Loads the wasm module from its bytes, a compiled `WebAssembly.Module`, a `Response` or a URL.
 * Overlapping calls share the first load, and one that fails lets the next call try again.
 */
export function init(
  source?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>,
): Promise<InitOutput> {
  return wasm.init(source);
}

/** Loads the module synchronously, even if a 2.x caller has already started init(). */
export function initSync(source: { module: SyncInitInput } | SyncInitInput): InitOutput {
  return wasm.initSync(source, "allow");
}

export default init;

export class Renderer extends ImageRenderer<Uint8Array<ArrayBuffer>, RendererInternal> {
  constructor(options?: RendererOptions) {
    super(new RendererInternal(options));
  }
  renderAsDataUrl(source: PreparedSource, options?: PreparedRenderOptions): Promise<string>;
  renderAsDataUrl(source: Node | string, options?: RenderOptions): Promise<string>;
  renderAsDataUrl(
    source: PreparedSource | Node | string,
    options: RenderOptions = {},
  ): Promise<string> {
    return this.draw("renderAsDataUrl", source, options, (native, opts) =>
      this.inner.renderAsDataUrl(native, opts),
    );
  }
  /** Releases the underlying wasm renderer's memory. */
  free(): void {
    this.inner.free();
  }

  /** Releases the underlying wasm renderer's memory at the end of a `using` block. */
  [Symbol.dispose](): void {
    this.free();
  }
}
