import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { Renderer } from "../index";

const mono = readFileSync(join(import.meta.dir, "../../assets/fonts/geist/GeistMono[wght].woff2"));
const html = `<div style="width:max-content;font-family:Mono,sans-serif">iiiiiiiiii</div>`;

test("a PDF measure and needs read keep the fonts they started with", async () => {
  const renderer = new Renderer();

  await renderer.registerFont({ name: "Mono", data: mono });

  const before = await renderer.measurePdf(html);
  const measuring = renderer.measurePdf(html);
  const reading = renderer.pdfNeeds(html);

  renderer.clearFonts();

  expect(await measuring).toEqual(before);
  expect((await reading).fallbacks).toEqual([]);
  expect(await renderer.measurePdf(html)).not.toEqual(before);
});
