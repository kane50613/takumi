import type { Backend } from "./types";

// A dynamic import keeps bundlers from inlining the addon, whose `.node` binary must resolve from
// node_modules at runtime.
const loadNative = (): Promise<Backend> =>
  import("@takumi-rs/core").catch((cause) => {
    throw new Error(
      "Failed to load the native @takumi-rs/core backend. On a runtime without the native addon, render with takumi-js/wasm instead.",
      { cause },
    );
  });

/**
 * Loads the native backend. WebContainer cannot load native addons, so it takes the WebAssembly
 * one, detected as Next.js and SvelteKit do.
 */
export const loadBackend = (): Promise<Backend> =>
  typeof process !== "undefined" && process.versions?.webcontainer
    ? import("./wasm-node").then(({ loadBackend: loadWasm }) => loadWasm())
    : loadNative();
