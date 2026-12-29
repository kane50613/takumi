import type { TakumiWarning } from "takumi-pdf";
import { useNative } from "../src/binding";
import { PdfRenderer } from "../src/export";

useNative({
  async core() {
    throw new Error("native unavailable");
  },
  wasm: () => Bun.file(new URL("../pkg/takumi_pdf_wasm_bg.wasm", import.meta.url)).arrayBuffer(),
});

const warnings: TakumiWarning[] = [];
const renderer = new PdfRenderer();
const font = new URL("../../assets/fonts/geist/Geist%5Bwght%5D.woff2", import.meta.url);
await renderer.registerFont(await Bun.file(font).arrayBuffer());
await renderer.render("<div></div>", { onWarning: (warning) => warnings.push(warning) });
console.log(JSON.stringify(warnings));
