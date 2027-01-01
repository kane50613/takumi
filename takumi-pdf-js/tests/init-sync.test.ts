import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const root = join(import.meta.dir, "..");
const wasmPath = join(root, "pkg/takumi_pdf_wasm_bg.wasm");

test.each([
  { label: "bun", runtime: "bun", specifier: join(root, "bundlers/bun.mjs"), mode: "esm" },
  { label: "nitro", runtime: "bun", specifier: join(root, "bundlers/nitro.mjs"), mode: "esm" },
  { label: "node esm", runtime: "node", specifier: join(root, "bundlers/node.mjs"), mode: "esm" },
  { label: "node cjs", runtime: "node", specifier: join(root, "bundlers/node.cjs"), mode: "cjs" },
  { label: "no-init esm", runtime: "node", specifier: join(root, "dist/export.mjs"), mode: "esm" },
  { label: "no-init cjs", runtime: "node", specifier: join(root, "dist/export.cjs"), mode: "cjs" },
])("initSync works as the first call in $label", ({ runtime, specifier, mode }) => {
  const script =
    mode === "esm"
      ? `
import { readFileSync } from "node:fs";
const bytes = readFileSync(${JSON.stringify(wasmPath)});
const mod = await import(${JSON.stringify(pathToFileURL(specifier).href)});
const syncOut = mod.initSync({ module: bytes });
const asyncOut = await mod.default();
if (asyncOut !== syncOut) throw new Error("mismatch");
console.log("compared");
`
      : `
const { readFileSync } = require("node:fs");
const bytes = readFileSync(${JSON.stringify(wasmPath)});
const mod = require(${JSON.stringify(specifier)});
const syncOut = mod.initSync({ module: bytes });
Promise.resolve(mod.default()).then((asyncOut) => {
  if (asyncOut !== syncOut) process.exit(1);
  console.log("compared");
});
`;

  const result = Bun.spawnSync([
    runtime,
    ...(mode === "esm" ? ["--input-type=module"] : []),
    "-e",
    script,
  ]);

  expect(result.stderr.toString()).toBe("");
  expect(result.stdout.toString()).toBe("compared\n");
  expect(result.exitCode).toBe(0);
});

test("init attaches rejection handlers before rejecting promises trigger unhandledRejection", () => {
  const script = `
const unhandled = [];
process.on("unhandledRejection", (reason) => unhandled.push(String(reason)));
const { default: init } = await import(${JSON.stringify(pathToFileURL(join(root, "dist/export.mjs")).href)});
const caught = init({ module_or_path: Promise.reject(new Error("boom")) }).catch((err) => err);
await new Promise((resolve) => setTimeout(resolve, 10));
if (unhandled.length > 0) {
  throw new Error("unexpected unhandledRejection: " + unhandled.join(", "));
}
const err1 = await caught;
const err2 = await init(Promise.reject(new Error("bare boom"))).catch((err) => err);
await new Promise((resolve) => setTimeout(resolve, 10));
if (unhandled.length > 0) {
  throw new Error("unexpected unhandledRejection after bare: " + unhandled.join(", "));
}
if (!String(err1).includes("boom") || !String(err2).includes("bare boom")) {
  throw new Error("expected rejections, got: " + String(err1) + " / " + String(err2));
}
`;

  const result = Bun.spawnSync(["node", "--input-type=module", "-e", script]);

  expect(result.stderr.toString()).toBe("");
  expect(result.exitCode).toBe(0);
});

test("init and initSync share one glue instance in node esm", () => {
  const bytes = readFileSync(wasmPath);
  expect(bytes.byteLength).toBeGreaterThan(0);

  const script = `
import { readFileSync } from "node:fs";
const bytes = readFileSync(${JSON.stringify(wasmPath)});
const mod = await import(${JSON.stringify(pathToFileURL(join(root, "bundlers/node.mjs")).href)});
const pending = mod.default({ module_or_path: bytes });
let threw = false;
try {
  mod.initSync({ module: bytes });
} catch (err) {
  threw = String(err).includes("already loading");
}
if (!threw) throw new Error("expected already loading from shared WasmModule");
const asyncOut = await pending;
const syncOut = mod.initSync({ module: bytes });
if (asyncOut !== syncOut) throw new Error("mismatch");
`;

  const result = Bun.spawnSync(["node", "--input-type=module", "-e", script]);

  expect(result.stderr.toString()).toBe("");
  expect(result.exitCode).toBe(0);
});
