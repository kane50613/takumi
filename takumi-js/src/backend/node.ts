import type { LoadBackend } from "./types";

// A dynamic import keeps bundlers from inlining the addon, whose `.node` binary must resolve from
// node_modules at runtime.
const loadNative: LoadBackend = () =>
  import("@takumi-rs/core").catch((cause) => {
    throw new Error(
      "Failed to load the native @takumi-rs/core backend. Keep @takumi-rs/core out of the bundle and install its package for this platform, see https://takumi.kane.tw/docs/troubleshooting#cannot-find-native-binding. On a runtime without the native addon, pass a `module` (a WASM binary) to render with the WASM backend instead.",
      { cause },
    );
  });

// WebContainer cannot load native addons, so it takes the WASM backend, detected as Next.js and
// SvelteKit do. The WASM glue loads only there, so a native-only deployment can leave
// `@takumi-rs/wasm` out.
export const loadBackend: LoadBackend = (module) =>
  typeof process !== "undefined" && process.versions?.webcontainer
    ? import("./wasm-node").then(({ loadBackend: loadWasm }) => loadWasm(module))
    : loadNative(module);
