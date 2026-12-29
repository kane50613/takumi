import { expect, spyOn, test } from "bun:test";
import type { TakumiWarning } from "takumi-pdf";
import { useNative } from "../src/binding";
import { PdfRenderer } from "../src/export";

test("registering a font leaves the backend fallback to the render after it", async () => {
  useNative({
    async core() {
      throw new Error("native unavailable");
    },
    wasm: () => Bun.file(new URL("../pkg/takumi_pdf_wasm_bg.wasm", import.meta.url)).arrayBuffer(),
  });
  const printed = spyOn(console, "warn").mockImplementation(() => {});
  const warnings: TakumiWarning[] = [];
  try {
    const renderer = new PdfRenderer();
    const font = new URL("../../assets/fonts/geist/Geist%5Bwght%5D.woff2", import.meta.url);
    await renderer.registerFont(await Bun.file(font).arrayBuffer());
    expect(printed).not.toHaveBeenCalled();

    await renderer.render("<div></div>", { onWarning: (warning) => warnings.push(warning) });
    expect(printed).not.toHaveBeenCalled();
    expect(warnings).toEqual([
      { code: "backend-fallback", message: expect.stringContaining("native unavailable") },
    ]);
  } finally {
    printed.mockRestore();
  }
});
