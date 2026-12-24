const { readFile } = require("node:fs/promises");
const { createRequire } = require("node:module");
const { join } = require("node:path");
const { setWasmReader } = require("../dist/native-backend.cjs");

// A bundler that inlines this file may leave the binary behind, so look the package up next.
setWasmReader(() =>
  readFile(join(__dirname, "../pkg/takumi_pdf_wasm_bg.wasm")).catch(() =>
    readFile(
      createRequire(__filename).resolve(
        /* turbopackIgnore: true */ "takumi-pdf/takumi_pdf_wasm_bg.wasm",
      ),
    ),
  ),
);

module.exports = require("../dist/native.cjs");
