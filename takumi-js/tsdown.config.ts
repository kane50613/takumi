import { fileURLToPath } from "node:url";
import { defineConfig, type UserConfig } from "tsdown";

const selectedBackend = fileURLToPath(new URL("src/backend/index.ts", import.meta.url));
const wasmBackend = fileURLToPath(new URL("src/backend/wasm.ts", import.meta.url));

const shared = {
  entry: { index: "src/index.ts", helpers: "src/helpers.ts", response: "src/response.ts" },
  format: ["esm", "cjs"],
  // `require("takumi-js/response")` keeps the names it exports beside its default.
  cjsDefault: false,
  publint: {
    enabled: "ci-only",
    level: "error",
  },
  // The paint types come from `@takumi-rs/wasm`, an optional peer a Node.js install leaves out.
  deps: {
    neverBundle: [/^#backend\//],
    dts: { alwaysBundle: [/^@takumi-rs\/wasm/] },
  },
} satisfies UserConfig;

// Two builds of one source: `takumi-js` resolves to the native one by default, and to the
// WebAssembly one under the `workerd` and `browser` export conditions. The WebAssembly build swaps
// the module that picks the backend, so the declarations both share are written once.
const config: UserConfig[] = defineConfig([
  {
    ...shared,
    dts: true,
    clean: true,
    outDir: "dist",
  },
  {
    ...shared,
    dts: false,
    clean: false,
    outDir: "dist/wasm",
    plugins: [
      {
        name: "takumi-wasm-backend",
        async resolveId(source, importer, options) {
          const resolved = await this.resolve(source, importer, { ...options, skipSelf: true });

          return resolved?.id === selectedBackend ? wasmBackend : null;
        },
      },
    ],
  },
]);

export default config;
