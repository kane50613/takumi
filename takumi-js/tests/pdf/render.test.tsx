import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, mock, spyOn, test } from "bun:test";
import { PageNumber, Renderer, TakumiError, TotalPages } from "./backend";
import { native } from "./backend";

const renderer = new Renderer();

const decoder = new TextDecoder("latin1");

function pdfHeader(pdf: Uint8Array): string {
  return decoder.decode(pdf.subarray(0, 5));
}

function pageCount(pdf: Uint8Array): number {
  const match = decoder.decode(pdf).match(/\/Count (\d+)/);

  return match ? Number(match[1]) : 0;
}

/** The first page's width and height in pt. */
function mediaBox(pdf: Uint8Array): [number, number] {
  const box = decoder.decode(pdf).match(/\/MediaBox\s*\[0 0 ([\d.]+) ([\d.]+)\]/);

  return [Number(box?.[1]), Number(box?.[2])];
}

function notoSansTc(): Uint8Array {
  return new Uint8Array(
    readFileSync(
      new URL(
        "../../../assets/fonts/noto-sans/NotoSansTC-VariableFont_wght.woff2",
        import.meta.url,
      ),
    ),
  );
}

/** Deliberately invalid input, which the typed API would not let a caller write. */
function invalid(json: string) {
  return JSON.parse(json);
}

function rows(count: number) {
  return {
    tagName: "div",
    style: "display: flex; flex-direction: column; width: 100%",
    children: Array.from({ length: count }, (_, i) => ({
      tagName: "div",
      style: "font-size: 16px",
      children: `Row ${i + 1}`,
    })),
  };
}

const doc = {
  tagName: "div",
  style: "display: flex; width: 100%; height: 100%; background-color: #ffffff",
  children: { tagName: "div", style: "font-size: 32px", children: "Hello PDF" },
};

test("renders a single fixed page", async () => {
  const pdf = await renderer.renderPdf(doc, { viewport: { width: 600, height: 300 } });

  expect(pdf).toBeInstanceOf(Uint8Array);
  expect(pdfHeader(pdf)).toBe("%PDF-");
  expect(pageCount(pdf)).toBe(1);
});

test("defaults to paged A4 without options", async () => {
  const pdf = await renderer.renderPdf(doc);

  expect(pdfHeader(pdf)).toBe("%PDF-");
  expect(pageCount(pdf)).toBe(1);
});

test("renders an HTML string with its own stylesheet", async () => {
  const pdf = await renderer.renderPdf(
    `<style>.title { font-size: 32px }</style><div class="title">Hello PDF</div>`,
    { viewport: { width: 600, height: 300 } },
  );

  expect(pdfHeader(pdf)).toBe("%PDF-");
  expect(pageCount(pdf)).toBe(1);
});

test("object stylesheet rules match CSS strings in render and measure", async () => {
  const node = { tagName: "div", attributes: { class: "card" }, children: "Hello PDF" };
  const viewport = { width: 600, height: 300 };
  const css = [{ selector: ".card", style: { width: 200, height: 100, "--accent": "red" } }];
  const stylesheet = ".card { width: 200px; height: 100px; --accent: red }";
  expect(await renderer.measurePdf(node, { viewport, css })).toEqual({ width: 200, height: 100 });
  expect(await renderer.measurePdf(node, { viewport, css })).toEqual(
    await renderer.measurePdf(node, { viewport, css: stylesheet }),
  );
  expect(await renderer.renderPdf(node, { viewport, css })).toEqual(
    await renderer.renderPdf(node, { viewport, css: stylesheet }),
  );
});

test("css takes one string", async () => {
  const pdf = await renderer.renderPdf(`<div class="title">Hello PDF</div>`, {
    viewport: { width: 600, height: 300 },
    css: ".title { font-size: 32px }",
  });

  expect(pdfHeader(pdf)).toBe("%PDF-");
});

test("paginates and substitutes footer counters", async () => {
  // The bundled face is latin only, and `trad-chinese-informal` counts in
  // Chinese numerals. The face registered for it stays on a renderer of its
  // own so the other tests keep the bundled set.
  using counting = new Renderer({ fonts: [notoSansTc()] });

  const pdf = await counting.renderPdf(rows(60), {
    size: { width: 400, height: 300 },
    margin: 24,
    footer: {
      tagName: "div",
      style: "display: flex; column-gap: 3px; font-size: 12px",
      children: [
        { tagName: "div", children: "Page" },
        { tagName: "div", attributes: { class: "pageNumber" } },
        { tagName: "div", children: "of" },
        { tagName: "div", attributes: { class: "totalPages trad-chinese-informal" } },
      ],
    },
  });

  expect(pageCount(pdf)).toBeGreaterThan(1);
});

test("pageRanges keeps only the listed pages", async () => {
  const content = rows(60);
  const options = { size: { width: 400, height: 300 }, margin: 24 };
  const full = await renderer.renderPdf(content, options);
  const ranged = await renderer.renderPdf(content, { ...options, pageRanges: [1, { from: 3 }] });

  expect(pageCount(full)).toBeGreaterThan(3);
  expect(pageCount(ranged)).toBe(pageCount(full) - 1);
  await expect(
    renderer.renderPdf(content, { ...options, pageRanges: [{ from: 99 }] }),
  ).rejects.toThrow("select none");
  await expect(
    renderer.renderPdf(doc, invalid('{"viewport":{"width":600,"height":300},"pageRanges":[1]}')),
  ).rejects.toThrow("mutually exclusive");
});

// The WebAssembly build reads options field by field, where the native build reads them through serde.
test.skipIf(native)("pageRanges rejects a range it cannot read as invalid input", async () => {
  const unreadable = {
    from: 1,
    get to(): number {
      throw new Error("unavailable");
    },
  };

  const sparse: number[] = [];

  sparse.length = 0x40000000;

  for (const pageRanges of [[unreadable], sparse]) {
    const error = await renderer
      .renderPdf(rows(60), { size: { width: 400, height: 300 }, margin: 24, pageRanges })
      .catch((caught: unknown) => caught);

    expect(error instanceof TakumiError && error.code).toBe("invalid-input");
  }
});

test("page counter primitives fill per page and pull their counter face", async () => {
  let loaded = false;
  const pdf = await renderer.renderPdf(rows(60), {
    size: { width: 400, height: 300 },
    margin: 24,
    fonts: [
      {
        name: "Primitive CJK",
        unicodeRange: [[0x4e00, 0x9fff]],
        data: () => {
          loaded = true;
          return notoSansTc();
        },
      },
    ],
    footer: {
      $$typeof: Symbol.for("react.transitional.element"),
      type: "div",
      props: {
        style: { display: "flex", fontSize: 12 },
        children: [
          // Direct call and JSX element forms both resolve.
          PageNumber({ format: "trad-chinese-informal" }),
          {
            $$typeof: Symbol.for("react.transitional.element"),
            type: TotalPages,
            props: { format: "trad-chinese-informal" },
          },
        ],
      },
    },
  });

  expect(pageCount(pdf)).toBeGreaterThan(1);
  expect(loaded).toBeTrue();
});

test("keeps a face the page counter needs but the document never uses", async () => {
  // `fonts` are filtered by whether their range covers the render, and a
  // chinese counter is the only thing on the page outside latin.
  const pdf = await renderer.renderPdf(rows(60), {
    size: { width: 400, height: 300 },
    margin: 24,
    fonts: [
      {
        name: "Counter CJK",
        unicodeRange: [[0x4e00, 0x9fff]],
        data: () => notoSansTc(),
      },
    ],
    footer: {
      tagName: "div",
      style: "display: flex; font-size: 12px",
      children: { tagName: "div", attributes: { class: "totalPages trad-chinese-informal" } },
    },
  });

  expect(pageCount(pdf)).toBeGreaterThan(1);
});

test("auto-height viewport sizes the page to content", async () => {
  const pdf = await renderer.renderPdf(rows(40), { viewport: { width: 300 } });

  expect(pageCount(pdf)).toBe(1);

  const [width, height] = mediaBox(pdf);

  // Page geometry is written in pt: 300px at 96 dpi is 225pt.
  expect(width).toBe(225);
  // 40 rows of 16px text need at least 40 line boxes of font-size height.
  expect(height).toBeGreaterThanOrEqual(40 * 16 * 0.75);
});

test("letter landscape", async () => {
  const pdf = await renderer.renderPdf(doc, { size: "letter", landscape: true });

  expect(pageCount(pdf)).toBe(1);
  expect(mediaBox(pdf)).toEqual([792, 612]);
});

test("accepts case-insensitive presets and per-side margins", async () => {
  const pdf = await renderer.renderPdf(doc, {
    size: invalid('"A4"'),
    margin: { top: 60, bottom: 40 },
  });

  expect(pageCount(pdf)).toBe(1);
});

test("a side left out of the margin object is auto", async () => {
  const content = rows(40);
  const size = { width: 400, height: 300 };
  const auto = await renderer.renderPdf(content, { size, margin: { left: 0 } });
  const zero = await renderer.renderPdf(content, {
    size,
    margin: { top: 0, right: 0, bottom: 0, left: 0 },
  });

  expect(pageCount(auto)).toBeGreaterThan(pageCount(zero));
});

test("rejects an unknown size keyword", async () => {
  await expect(renderer.renderPdf(doc, { size: invalid('"tabloid"') })).rejects.toThrow(
    "unknown page size",
  );
});

test("measures a band at full page width with counters filled", async () => {
  const footer = {
    tagName: "div",
    style: "display: flex; column-gap: 3px; font-size: 12px",
    children: [
      { tagName: "div", children: "Page" },
      { tagName: "div", attributes: { class: "pageNumber" } },
    ],
  };
  const size = await renderer.measurePdf(footer, { size: { width: 400, height: 300 } });

  expect(size.width).toBe(400);
  expect(size.height).toBeGreaterThanOrEqual(12);
});

test("measure defaults to paged A4", async () => {
  const size = await renderer.measurePdf(doc);

  // A4 at 96 dpi is 793.7px wide; the layout viewport truncates to 793.
  expect(size.width).toBe(793);
  expect(size.height).toBeGreaterThan(0);
});

test("rejects viewport combined with paged options", async () => {
  await expect(
    renderer.renderPdf(doc, invalid('{"viewport":{"width":600,"height":300},"size":"a4"}')),
  ).rejects.toThrow("mutually exclusive");
});

test("embeds attachments from string and Uint8Array data", async () => {
  const pdf = await renderer.renderPdf(doc, {
    pdfa: "3b",
    metadata: { title: "Invoice", creationDate: "2026-08-06" },
    attachments: [
      {
        name: "factur-x.xml",
        data: '<invoice total="1290"/>',
        mimeType: "application/xml",
        description: "Factur-X invoice data",
        relationship: "alternative",
      },
      {
        name: "readings.csv",
        data: new TextEncoder().encode("a,b\n1,2"),
        mimeType: "text/csv",
        description: "Raw readings",
      },
    ],
  });
  const bytes = decoder.decode(pdf);

  expect(bytes).toContain("factur-x.xml");
  expect(bytes).toContain("readings.csv");
  expect(bytes).toContain("/AFRelationship");
});

test("rejects duplicate attachment names", async () => {
  const attachment = { name: "dup.txt", data: "x" };

  await expect(renderer.renderPdf(doc, { attachments: [attachment, attachment] })).rejects.toThrow(
    "Two attachments are named dup.txt",
  );
});

test("rejects an invalid attachment mime type", async () => {
  await expect(
    renderer.renderPdf(doc, { attachments: [{ name: "a.txt", data: "x", mimeType: "nope" }] }),
  ).rejects.toThrow("Attachment mime type is not a type/subtype pair: nope");
});

test("rejects an invalid attachment modificationDate", async () => {
  await expect(
    renderer.renderPdf(doc, {
      attachments: [{ name: "a.txt", data: "x", modificationDate: "yesterday" }],
    }),
  ).rejects.toThrow("modificationDate");
});

test("embeds JPEG and WebP image bytes", async () => {
  const image = (name: string) =>
    new Uint8Array(
      readFileSync(new URL(`../../../takumi-pdf/tests/images/${name}`, import.meta.url)),
    );
  const jpeg = image("checker.jpg");
  const pdf = await renderer.renderPdf(
    `<div style="display:flex"><img src="jpeg" style="width:32px;height:32px" /><img src="webp" style="width:32px;height:32px" /></div>`,
    {
      viewport: { width: 120, height: 48 },
      images: [
        { src: "jpeg", data: jpeg },
        { src: "webp", data: image("checker.webp") },
      ],
    },
  );
  const bytes = decoder.decode(pdf);

  expect(bytes).toContain("/DCTDecode");
  expect(bytes).toContain(decoder.decode(jpeg));
});

// CI sets this where it built the native binary, so a binding that fails to load cannot pass as wasm.
test.if(native)("renders on the native binding", async () => {
  const core = await import("@takumi-rs/core");

  expect(typeof core.renderPdf).toBe("function");
});

test("filters a JPEG", async () => {
  const jpeg = new Uint8Array(
    readFileSync(new URL("../../../takumi-pdf/tests/images/checker.jpg", import.meta.url)),
  );
  const pdf = await renderer.renderPdf(
    `<img src="photo" style="filter:grayscale(1);width:32px;height:32px" />`,
    {
      viewport: { width: 48, height: 48 },
      images: [{ src: "photo", data: jpeg }],
    },
  );

  expect(pdfHeader(pdf)).toBe("%PDF-");
});

test("rejects a filter a PDF cannot express", async () => {
  await expect(
    renderer.renderPdf(
      `<div style="filter:blur(4px);width:40px;height:40px;background:#000"></div>`,
      {
        viewport: { width: 80, height: 80 },
      },
    ),
  ).rejects.toThrow("A PDF cannot draw filter: blur(4px)");
});

const uncoveredDoc = {
  tagName: "div",
  style: "display: flex; padding: 24px",
  children: { tagName: "div", style: "font-size: 16px", children: "uncovered क" },
};

const uncoveredViewport = { width: 200, height: 100 };

test("uncoveredText renders through uncovered characters", async () => {
  await expect(renderer.renderPdf(uncoveredDoc, { viewport: uncoveredViewport })).rejects.toThrow(
    "No font the text can use draws क (U+0915)",
  );

  const placeholder = await renderer.renderPdf(uncoveredDoc, {
    viewport: uncoveredViewport,
    uncoveredText: "placeholder",
  });
  const blank = await renderer.renderPdf(uncoveredDoc, {
    viewport: uncoveredViewport,
    uncoveredText: "blank",
  });

  expect(pdfHeader(placeholder)).toBe("%PDF-");
  expect(Buffer.from(placeholder).equals(Buffer.from(blank))).toBe(false);
});

test("only the placeholder policy trips the standard that forbids it", async () => {
  await expect(
    renderer.renderPdf(uncoveredDoc, {
      viewport: uncoveredViewport,
      uncoveredText: "placeholder",
      pdfa: "2b",
    }),
  ).rejects.toThrow("PDF/A-2b forbids the placeholder glyph");

  const blank = await renderer.renderPdf(uncoveredDoc, {
    viewport: uncoveredViewport,
    uncoveredText: "blank",
    pdfa: "2b",
  });

  expect(pdfHeader(blank)).toBe("%PDF-");
});

test("rejects a pages value that is not an object", async () => {
  await expect(renderer.renderPdf(doc, { pages: invalid("false") })).rejects.toThrow(
    "pages takes an object",
  );
  await expect(renderer.renderPdf(doc, { pages: invalid("[]") })).rejects.toThrow(
    "pages takes an object",
  );
  await expect(renderer.renderPdf(doc, { pages: { first: invalid("false") } })).rejects.toThrow(
    "pages.first takes an object",
  );
  await expect(renderer.renderPdf(doc, { pages: invalid('{"nope":{}}') })).rejects.toThrow(
    "unknown page rule: nope",
  );
});

test("loads font subsets for characters only a stylesheet adds", async () => {
  const bytes = readFileSync(
    join(import.meta.dir, "../../../assets/fonts/geist/Geist[wght].woff2"),
  );
  const subset = (key: string, range: [number, number]) => ({
    name: "Subset",
    key,
    unicodeRange: [range],
    data: mock(() => bytes),
  });
  const latin = subset("latin", [0x20, 0x7f]);
  const cyrillic = subset("cyrillic", [0x400, 0x4ff]);
  const greek = subset("greek", [0x370, 0x3ff]);

  await new Renderer().renderPdf(
    { tagName: "div", children: "a" },
    {
      viewport: { width: 100, height: 100 },
      css: ["div::before { content: 'Ж' }"],
      fonts: [latin, cyrillic, greek],
    },
  );

  expect(latin.data).toHaveBeenCalledTimes(1);
  expect(cyrillic.data).toHaveBeenCalledTimes(1);
  expect(greek.data).not.toHaveBeenCalled();
});

test("renders an HTML band with its own <style>", async () => {
  const pdf = await new Renderer().renderPdf("<p>Body</p>", {
    header: '<style>.head { font-size: 20px }</style><div class="head">Head</div>',
  });

  expect(new TextDecoder().decode(pdf.subarray(0, 5))).toBe("%PDF-");
});

test("a render after dispose rejects", async () => {
  const local = new Renderer();

  {
    using _disposed = local;
  }

  await expect(local.renderPdf("<p>a</p>")).rejects.toThrow("disposed");
});

test("a header's invalid style value warns and the PDF still renders", async () => {
  const warn = spyOn(console, "warn").mockImplementation(() => {});

  try {
    const pdf = await renderer.renderPdf(
      { tagName: "div", children: "Body" },
      { header: { tagName: "div", style: "justify-content: star", children: "Header" } },
    );

    expect(pdfHeader(pdf)).toBe("%PDF-");
    expect(warn.mock.calls.map(([message]) => String(message))).toEqual([
      expect.stringContaining("takumi: ignoring invalid value `justify-content: star`"),
    ]);
  } finally {
    warn.mockRestore();
  }
});

test("a renderer registers the fonts it was created with", async () => {
  using withFonts = new Renderer({ fonts: [notoSansTc()] });

  const pdf = await withFonts.renderPdf("<p>繁體中文</p>", { uncoveredText: "error" });

  expect(pdfHeader(pdf)).toBe("%PDF-");
  await expect(renderer.renderPdf("<p>繁體中文</p>", { uncoveredText: "error" })).rejects.toThrow();
});
