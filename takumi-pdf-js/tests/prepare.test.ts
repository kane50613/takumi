import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, mock, test } from "bun:test";
import { text } from "@takumi-rs/helpers";
import { createElement } from "react";
import {
  type RenderOptions,
  type PrepareOptions,
  type MeasureOptions,
  PdfRenderer,
  measure,
  prepare,
  render,
} from "takumi-pdf";

const renderer = new PdfRenderer();
const png = readFileSync(
  join(import.meta.dir, "../../assets/images/luma-cover-0dfbf65d-0f58-4941-947c-d84a5b131dc0.jpeg"),
);
const decoder = new TextDecoder("latin1");

test("fetches the images the document and its bands draw", async () => {
  const fetch = mock(async (_url: string) => new Response(png));
  const prepared = await renderer.prepare(
    '<style>.logo { width: 10px; height: 10px; background-image: url(https://example.com/body.png) }</style><div class="logo"></div>',
    {
      header: '<img src="https://example.com/header.png" width="10" height="10">',
      images: { fetch },
    },
  );

  expect(fetch.mock.calls.map(([url]) => url).sort()).toEqual([
    "https://example.com/body.png",
    "https://example.com/header.png",
  ]);
  expect(decoder.decode((await renderer.render(prepared)).subarray(0, 5))).toBe("%PDF-");
});

test("writes the file with the options render takes", async () => {
  const prepared = await prepare("<h1>Title</h1>");
  const pdf = await render(prepared, { outline: true });

  expect(decoder.decode(pdf)).toContain("/Outlines");
});

test("measures the document it prepared", async () => {
  const html = '<div style="width: 120px; height: 30px"></div>';

  expect(await renderer.measure(await renderer.prepare(html))).toEqual(
    await renderer.measure(html),
  );
});

test("draws the images `loadFallbacks` returns for emoji", async () => {
  const requested: string[] = [];
  const prepared = await renderer.prepare("<p>Hi 👋</p>", {
    images: { fetch: async () => new Response(png) },
    loadFallbacks: (fallbacks) => {
      requested.push(...fallbacks.map(({ grapheme }) => grapheme));

      return fallbacks.map(({ grapheme }) => ({
        type: "image",
        grapheme,
        src: "https://example.com/wave.png",
      }));
    },
  });

  expect(requested).toEqual(["👋"]);
  expect(decoder.decode(await renderer.render(prepared))).toContain("/Subtype/Image");
});

test("stops when its signal aborts", async () => {
  const controller = new AbortController();

  controller.abort();

  await expect(renderer.prepare("<p>hi</p>", { signal: controller.signal })).rejects.toThrow();
});

test("a render stops when its signal aborts before reading the document", async () => {
  const data = mock(() => png);
  const controller = new AbortController();

  controller.abort();

  await expect(
    renderer.render("<p>hi</p>", {
      signal: controller.signal,
      images: [{ src: "https://example.com/a.jpeg", data }],
    }),
  ).rejects.toThrow();
  expect(data).not.toHaveBeenCalled();
});

test("loads the font subsets only the bands' text uses", async () => {
  const bytes = readFileSync(join(import.meta.dir, "../../assets/fonts/geist/Geist[wght].woff2"));
  const subset = (key: string, range: [number, number]) => ({
    name: "Band Subset",
    key,
    unicodeRange: [range],
    data: mock(() => bytes),
  });
  const cyrillic = subset("band-cyrillic", [0x400, 0x4ff]);
  const greek = subset("band-greek", [0x370, 0x3ff]);
  const armenian = subset("band-armenian", [0x530, 0x58f]);

  await new PdfRenderer().prepare("<p>a</p>", {
    footer: "<p>Ж</p>",
    pages: { first: { header: "<p>α</p>" } },
    fonts: [cyrillic, greek, armenian],
  });

  expect(cyrillic.data).toHaveBeenCalledTimes(1);
  expect(greek.data).toHaveBeenCalledTimes(1);
  expect(armenian.data).not.toHaveBeenCalled();
});

test("fonts and jsx apply to measurement, body, and page bands", async () => {
  const jsx = { tailwindClassesProperty: "classes" };
  const fonts = Promise.resolve([
    readFileSync(join(import.meta.dir, "../../assets/fonts/geist/GeistMono[wght].woff2")),
  ]);
  const body = createElement("div", { classes: "w-[80px] h-[40px]" });
  const header = createElement("div", { classes: "bg-red-500 h-[12px]" }, "A");
  const footer = createElement("div", { classes: "bg-blue-500 h-[12px]" }, "B");
  const options = { jsx, fonts, header, pages: { first: { footer } } };

  expect(await renderer.measure(body, { jsx, fonts })).toEqual({ width: 80, height: 40 });
  const prepared = await renderer.prepare(body, options);
  const pdf = await renderer.render(body, options);

  expect(await renderer.render(prepared)).toEqual(pdf);
  expect(pdf).not.toEqual(await renderer.render(body, { ...options, jsx: {} }));
  expect(pdf).not.toEqual(
    await renderer.render(body, { ...options, header: createElement("div", null, "A") }),
  );
  expect(pdf).not.toEqual(
    await renderer.render(body, {
      ...options,
      pages: { first: { footer: createElement("div", null, "B") } },
    }),
  );
  await expect(
    renderer.measure(body, { fonts: Promise.reject(new Error("fonts failed")) }),
  ).rejects.toThrow("fonts failed");
});

test("honors cancellation when measuring a prepared document", async () => {
  const signal = AbortSignal.abort(new Error("cancelled"));
  const source = "<p>Test</p>";
  const document = await prepare(source);
  await expect(measure(document, { signal })).rejects.toThrow("cancelled");
  await expect(renderer.measure(await renderer.prepare(source), { signal })).rejects.toThrow(
    "cancelled",
  );
});

test("observes rejected fonts even when preparation is already cancelled", async () => {
  const signal = AbortSignal.abort(new Error("cancelled"));
  const fonts = Promise.reject(new Error("fonts failed"));
  await expect(renderer.prepare("<p>Test</p>", { signal, fonts })).rejects.toThrow("cancelled");
});

test("the option types keep fonts a list", () => {
  const count = ({ fonts }: RenderOptions | PrepareOptions | MeasureOptions) => fonts?.length;

  expect(count({ fonts: [] })).toBe(0);
});

test.each([false, true])("reads an edited header with a footer present = %s", async (both) => {
  const header = text("Before");
  const options = { header, footer: both ? text("Footer") : undefined, margin: 40 };
  const body = "<p>Body</p>";
  const prepared = await renderer.prepare(body, options);
  header.text = "After";

  const actual = await renderer.render(prepared);
  expect(actual).toEqual(await renderer.render(body, options));
  expect(actual).not.toEqual(await renderer.render(body, { ...options, header: text("Before") }));
});

test("rejectNonObject names the accepted shape for pages", async () => {
  await expect(
    Reflect.apply(renderer.render.bind(renderer), undefined, ["<div>Hi</div>", { pages: "A4" }]),
  ).rejects.toThrow(
    "pages takes an object ({ first?, last?, odd?, even? }). Use `size` for paper size.",
  );

  await expect(
    Reflect.apply(renderer.render.bind(renderer), undefined, [
      "<div>Hi</div>",
      { pages: { first: "bad" } },
    ]),
  ).rejects.toThrow("pages.first takes an object ({ header?, footer? }).");
});
