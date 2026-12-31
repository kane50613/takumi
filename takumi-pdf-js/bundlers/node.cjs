const { readFile } = require("node:fs/promises");
const { createRequire } = require("node:module");
const { join } = require("node:path");
const { useNative } = require("../dist/binding.cjs");

useNative({
  // Turbopack fails to bundle a `.node` file, so Next.js leaves this import to the server. A tool that
  // only traces the package follows the other one.
  core: () =>
    Promise.resolve().then(() =>
      process.env.NEXT_RUNTIME
        ? require(/* webpackIgnore: true */ /* turbopackIgnore: true */ "@takumi-rs/core")
        : require("@takumi-rs/core"),
    ),
  // A bundler that inlines this file may leave the binary behind, so look the package up next.
  wasm: () =>
    readFile(join(__dirname, "../pkg/takumi_pdf_wasm_bg.wasm")).catch(() =>
      readFile(
        createRequire(__filename).resolve(
          /* turbopackIgnore: true */ "takumi-pdf/takumi_pdf_wasm_bg.wasm",
        ),
      ),
    ),
  wasmGlue: () => Promise.resolve().then(() => require("../dist/wasm-glue.cjs")),
  wasmGlueSync: () => require("../dist/wasm-glue.cjs"),
});

module.exports = require("../dist/runtime.cjs");
