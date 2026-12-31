import initWasm, {
  initSync as initWasmSync,
  PdfRenderer as WasmPdfRenderer,
} from "../pkg/takumi_pdf_wasm";
import { useWasm, type WasmGlue } from "./binding";

export const wasmGlue: WasmGlue = {
  init: initWasm,
  initSync: initWasmSync,
  PdfRenderer: WasmPdfRenderer,
};

useWasm(wasmGlue);
