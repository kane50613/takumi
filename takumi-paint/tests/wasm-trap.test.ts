import { readFileSync } from "node:fs";
import { testWasmTrap } from "../../takumi-bindings-js/tests/wasm-trap";
// Give this test its own instance so the trap cannot affect the ESM tests.
import { initSync, Painter } from "../dist/export.cjs";

const module = readFileSync(new URL("../pkg/takumi_paint_wasm_bg.wasm", import.meta.url));
initSync({ module });
testWasmTrap(
  () => {
    const painter = new Painter();
    return Object.assign(painter, { render: painter.paint });
  },
  Object.assign(new Error("too much recursion"), { name: "InternalError" }),
  () => initSync({ module }),
);
