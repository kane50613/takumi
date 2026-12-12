import type { Backend } from "./types";

// A dynamic import keeps bundlers from inlining the addon, whose `.node` binary must resolve from
// node_modules at runtime.
export const loadBackend = (): Promise<Backend> =>
  import("@takumi-rs/core").catch((cause) => {
    throw new Error(
      "Failed to load the native @takumi-rs/core backend. On a runtime without the native addon, such as a WebContainer, render with takumi-js/wasm instead.",
      { cause },
    );
  });
