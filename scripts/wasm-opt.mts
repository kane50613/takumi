import { optimizeWasm } from "./binaryen";

const [file, ...extraFlags] = process.argv.slice(2);
const namesFile = process.env.WASM_NAMES_OUT;

if (!file) {
  throw new Error("usage: bun scripts/wasm-opt.mts <file.wasm> [wasm-opt flags...]");
}

if (namesFile) {
  await optimizeWasm(file, extraFlags, namesFile);
}
await optimizeWasm(file, extraFlags);
