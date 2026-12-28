import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { useNative } from "../dist/binding.mjs";
import { core } from "./core.mjs";

useNative({
  core,
  // A bundler that inlines this file may leave the binary behind, so look the package up next.
  wasm: () =>
    readFile(new URL("../pkg/takumi_pdf_wasm_bg.wasm", import.meta.url)).catch(() =>
      readFile(
        createRequire(import.meta.url).resolve(
          /* turbopackIgnore: true */ "takumi-pdf/takumi_pdf_wasm_bg.wasm",
        ),
      ),
    ),
});

export * from "../dist/export.mjs";
export { default } from "../dist/export.mjs";
