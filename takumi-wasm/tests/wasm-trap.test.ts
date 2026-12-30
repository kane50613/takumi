import { readFileSync } from "node:fs";
import { testWasmTrap } from "../../takumi-bindings-js/tests/wasm-trap";
// Give this test its own instance so the trap cannot affect the ESM tests.
import { initSync, Renderer } from "../dist/export.cjs";

const module = readFileSync(new URL("../pkg/takumi_wasm_bg.wasm", import.meta.url));
initSync({ module });
testWasmTrap(
  () => new Renderer(),
  new WebAssembly.RuntimeError("unreachable"),
  () => initSync({ module }),
);
