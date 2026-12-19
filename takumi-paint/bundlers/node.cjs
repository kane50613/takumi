const wasm = require("../dist/export.cjs");
const { preload } = require("../dist/preload.cjs");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");

preload(readFileSync(join(__dirname, "../pkg/takumi_paint_wasm_bg.wasm")));

module.exports = wasm;
