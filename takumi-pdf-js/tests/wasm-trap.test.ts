import { readFileSync } from "node:fs";
import { testWasmTrap } from "../../takumi-bindings-js/tests/wasm-trap";
// Give this test its own instance so the trap cannot affect the ESM tests.
import { initSync, PdfRenderer } from "../dist/export.cjs";

const module = readFileSync(new URL("../pkg/takumi_pdf_wasm_bg.wasm", import.meta.url));
initSync({ module });
testWasmTrap(
  () => new PdfRenderer(),
  new RangeError("Maximum call stack size exceeded"),
  () => initSync({ module }),
);
