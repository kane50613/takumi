import { expect, mock, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createRenderer } from "takumi-js/wasm";
import { paint } from "takumi-js/paint";
import { render as renderPdf } from "takumi-js/wasm/pdf";

const bytes = readFileSync(join(import.meta.dir, "../../../assets/fonts/geist/Geist[wght].woff2"));

test("a renderer from createRenderer writes images, PDFs, and paint trees on one font registration", async () => {
  const data = mock(() => bytes);

  using renderer = createRenderer({ fonts: [{ name: "Held", data }] });
  const node = <p style={{ fontFamily: "Held" }}>Held</p>;
  const png = await renderer.render(node, { width: 120, height: 40 });
  const pdf = await renderPdf(node, { renderer, viewport: { width: 120, height: 40 } });
  const tree = await paint(node, { renderer, width: 120, height: 40 });

  expect(png.subarray(1, 4)).toEqual(new TextEncoder().encode("PNG"));
  expect(new TextDecoder().decode(pdf.subarray(0, 5))).toBe("%PDF-");
  expect(tree.fonts.map((font) => font.family)).toContain("Held");
  expect(data).toHaveBeenCalledTimes(1);
});

test("a renderer from another backend's createRenderer rejects", async () => {
  const native = await import("takumi-js");

  using renderer = native.createRenderer();

  await expect(renderPdf("<p>a</p>", { renderer })).rejects.toThrow(
    "createRenderer of the same backend",
  );
});
