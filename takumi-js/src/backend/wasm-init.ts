import type * as wasm from "@takumi-rs/wasm";
import { SharedLoad } from "./shared-load";
import type { Backend } from "./types";

/** The parts of `@takumi-rs/wasm` a renderer needs. */
export type WasmBindings = Pick<typeof wasm, "Renderer" | "fromHtml"> & {
  init(options: { module_or_path: wasm.InitInput }): Promise<unknown>;
};

/** A WebAssembly binary, or a module whose default export is one, as `@takumi-rs/wasm/auto` is. */
export type WasmBinary = wasm.InitInput | { default: wasm.InitInput };

// Overlapping `init` calls each instantiate the binary, and the later one strands every renderer
// made on the earlier one, so all callers share the first.
const initialized = new SharedLoad<Backend>();

/** Initializes the bindings `bindings` loads once, with the binary `binary` loads. */
export function initWasm(
  bindings: () => Promise<WasmBindings>,
  binary: () => Promise<WasmBinary>,
): Promise<Backend> {
  return initialized.get(() => instantiate(bindings, binary));
}

async function instantiate(
  bindings: () => Promise<WasmBindings>,
  binary: () => Promise<WasmBinary>,
): Promise<Backend> {
  const resolved = await binary();
  const input =
    resolved !== null && typeof resolved === "object" && "default" in resolved
      ? resolved.default
      : resolved;
  const { init, Renderer, fromHtml } = await bindings();

  await init({ module_or_path: input });

  return { Renderer, fromHtml };
}
