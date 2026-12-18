import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { defineConfig, type UserConfig } from "tsdown";

const config: UserConfig = defineConfig({
  entry: {
    export: "src/export.ts",
    preload: "src/preload.ts",
    native: "src/native.ts",
    primitives: "src/primitives.ts",
  },
  format: ["esm", "cjs"],
  // Each runtime resolves `#brotli` through this package's `imports`, so only a browser bundles
  // the brotli decoder.
  deps: { neverBundle: ["#brotli"] },
  dts: true,
  publint: {
    enabled: "ci-only",
    level: "error",
  },
  clean: true,
  outDir: "dist",
  outputOptions: {
    exports: "named",
  },
  hooks: {
    // Drop wasm-bindgen's default `module_or_path` fallback; the binary only
    // ever comes through the bundler entries. Verify every shipped output.
    "build:done": () => {
      const outputs = readdirSync(new URL("dist", import.meta.url)).filter((name) =>
        /\.(mjs|cjs)$/.test(name),
      );
      for (const name of outputs) {
        const file = new URL(`dist/${name}`, import.meta.url);
        const patched = patchGeneratedExportScript(readFileSync(file, "utf8"));
        writeFileSync(file, patched);

        if (patched.includes('new URL("takumi_pdf_wasm_bg.wasm"')) {
          throw new Error(`module_or_path fallback not removed from dist/${name}`);
        }
      }
    },
  },
});

export default config;

function patchGeneratedExportScript(content: string) {
  return content
    .replace(
      'if (module_or_path === void 0) module_or_path = new URL("takumi_pdf_wasm_bg.wasm", import.meta.url);\n',
      "",
    )
    .replace(
      'if (module_or_path === void 0) module_or_path = new URL("takumi_pdf_wasm_bg.wasm", require("url").pathToFileURL(__filename).href);\n',
      "",
    );
}
