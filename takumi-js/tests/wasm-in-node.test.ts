import { expect, test } from "bun:test";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const dist = join(import.meta.dir, "../dist");

const loaders = [
  {
    format: "esm",
    load: (
      entry: string,
    ) => `const { render } = await import(${JSON.stringify(pathToFileURL(join(dist, `${entry}.mjs`)).href)});
const { readFile } = await import("node:fs/promises");
const { default: wasmUrl } = await import("@takumi-rs/wasm/wasm-url");`,
  },
  {
    format: "cjs",
    load: (
      entry: string,
    ) => `const { render } = require(${JSON.stringify(join(dist, `${entry}.cjs`))});
const { readFile } = require("node:fs/promises");
const wasmUrl = require("@takumi-rs/wasm/wasm-url");`,
  },
];

// `takumi-js/wasm` renders through WASM with or without a `module`. Given one, it never loads the
// binary `@takumi-rs/wasm/auto` reads from disk.
const runtimes = [
  { runtime: "no module", entry: "wasm", options: "", autoReads: true },
  {
    runtime: "a module",
    entry: "wasm",
    options: "module: readFile(wasmUrl),",
    autoReads: false,
  },
];

// Counts the synchronous reads of the packaged binary, which only `@takumi-rs/wasm/auto` makes.
const watchAutoReads = `const fs = require("node:fs");
const readFileSync = fs.readFileSync;
let autoReads = 0;
fs.readFileSync = (path, ...rest) => {
  if (String(path).endsWith("takumi_wasm_bg.wasm")) autoReads++;
  return readFileSync(path, ...rest);
};
require("node:module").syncBuiltinESMExports();`;

// Prints the PNG signature and whether the process loaded a native addon.
const renderSquare = (options: string) => `const dlopen = process.dlopen;
let native = false;
process.dlopen = (...args) => {
  native = true;
  return dlopen.apply(process, args);
};
render(
  { type: "container", style: { width: 8, height: 8, backgroundColor: "red" }, children: [] },
  { width: 8, height: 8, ${options} },
).then((png) => process.stdout.write(Buffer.from(png.subarray(1, 4)).toString() + " native=" + native + " auto=" + (autoReads > 0)))`;

// Runs under Node, after `bun run build`.
test.each(runtimes.flatMap((runtime) => loaders.map((loader) => ({ ...runtime, ...loader }))))(
  "takumi-js/wasm renders through WASM with $runtime ($format)",
  ({ entry, options, autoReads, format, load }) => {
    const result = Bun.spawnSync(
      [
        "node",
        `--input-type=${format === "esm" ? "module" : "commonjs"}`,
        "-e",
        `${format === "esm" ? 'import { createRequire } from "node:module"; const require = createRequire(import.meta.url);' : ""}\n${watchAutoReads}\n${load(entry)}\n${renderSquare(options)};`,
      ],
      { cwd: join(import.meta.dir, "..") },
    );

    expect(result.stderr.toString()).toBe("");
    expect(result.stdout.toString()).toBe(`PNG native=false auto=${autoReads}`);
  },
  60_000,
);
