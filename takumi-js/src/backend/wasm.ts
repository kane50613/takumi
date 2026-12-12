import autoModule from "@takumi-rs/wasm/auto";
import type { Backend } from "./types";
import { type BackendModule, initWasm } from "./wasm-init";

/** Loads the WebAssembly backend from `module`, else the binary `@takumi-rs/wasm/auto` picks. */
export const loadBackend = (module?: BackendModule): Promise<Backend> =>
  initWasm(module, autoModule);
