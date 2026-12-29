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

test("a band is a node, HTML, or false", async () => {
  const renderer = new Renderer();
  const node = { type: "image", src: "node" };
  const markup = `<img src="html">`;
  const needs = await renderer.pdfNeeds(html, {
    header: node,
    footer: markup,
    pages: { first: { header: false, footer: `<img src="first">` } },
  });

  expect(needs.images.toSorted()).toEqual(["first", "html", "node"]);
  expect(() => renderer.renderPdf(html, { header: true })).toThrow("a node, HTML, or `false`");
});

test("the native layout describes the same bytes", async () => {
  const renderer = new Renderer();
  const { data, pageCount } = await renderer.renderPdfWithLayout(html);

  expect(data).toEqual(await renderer.renderPdf(html));
  expect(pageCount).toBe(1);
});
