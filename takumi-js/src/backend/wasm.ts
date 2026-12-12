import type { Backend } from "./types";
import { type BackendModule, initWasm } from "./wasm-init";

/**
 * Loads the WebAssembly backend from `module`, else the binary `@takumi-rs/wasm/auto` picks. The
 * import is lazy, since that loader instantiates its binary as soon as Node.js evaluates it.
 */
export const loadBackend = (module?: BackendModule): Promise<Backend> =>
  initWasm(module, () => import("@takumi-rs/wasm/auto"));
