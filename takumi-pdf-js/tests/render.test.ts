import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, mock, spyOn, test } from "bun:test";
import { container, text } from "@takumi-rs/helpers";
import init, { PageNumber, PdfRenderer, TotalPages } from "takumi-pdf";

const native = await import("@takumi-rs/core").then(
  () => true,
  () => false,
);
const renderer = new PdfRenderer();

// CI sets this where it built the addon, so one that fails to load cannot pass as WebAssembly.
test.if(process.env.TAKUMI_PDF_EXPECT_NATIVE === "1")("loads the native binding", () => {
  expect(native).toBe(true);
});

test("init resolves without a source", async () => {
  await expect(init()).resolves.toBeDefined();
});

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
      new URL("../../assets/fonts/noto-sans/NotoSansTC-VariableFont_wght.woff2", import.meta.url),
    ),
  );
}

function rows(count: number) {
  return container({
    style: { display: "flex", flexDirection: "column", width: "100%" },
    children: Array.from({ length: count }, (_, i) => text(`Row ${i + 1}`, { fontSize: 16 })),
  });
}

const doc = container({
  style: { display: "flex", width: "100%", height: "100%", backgroundColor: "#ffffff" },
  children: [text("Hello PDF", { fontSize: 32 })],
});

test("renders a single fixed page", async () => {
  const pdf = await renderer.render(doc, { viewport: { width: 600, height: 300 } });

  expect(pdf).toBeInstanceOf(Uint8Array);
  expect(pdfHeader(pdf)).toBe("%PDF-");
  expect(pageCount(pdf)).toBe(1);
});

test("defaults to paged A4 without options", async () => {
  const pdf = await renderer.render(doc);

  expect(pdfHeader(pdf)).toBe("%PDF-");
  expect(pageCount(pdf)).toBe(1);
});

test("renders an HTML string with its own stylesheet", async () => {
  const pdf = await renderer.render(
    `<style>.title { font-size: 32px }</style><div class="title">Hello PDF</div>`,
    { viewport: { width: 600, height: 300 } },
  );

  expect(pdfHeader(pdf)).toBe("%PDF-");
  expect(pageCount(pdf)).toBe(1);
});

test("object stylesheet rules match CSS strings in render and measure", async () => {
  const node = container({ className: "card", children: [text("Hello PDF")] });
  const viewport = { width: 600, height: 300 };
  const css = [{ selector: ".card", style: { width: 200, height: 100, "--accent": "red" } }];
  const stylesheet = ".card { width: 200px; height: 100px; --accent: red }";
  expect(await renderer.measure(node, { viewport, css })).toEqual({ width: 200, height: 100 });
  expect(await renderer.measure(node, { viewport, css })).toEqual(
    await renderer.measure(node, { viewport, css: stylesheet }),
  );
  expect(await renderer.render(node, { viewport, css })).toEqual(
    await renderer.render(node, { viewport, css: stylesheet }),
  );
});

test("css takes one string", async () => {
  const pdf = await renderer.render(`<div class="title">Hello PDF</div>`, {
    viewport: { width: 600, height: 300 },
    css: ".title { font-size: 32px }",
  });

  expect(pdfHeader(pdf)).toBe("%PDF-");
});

test("paginates and substitutes footer counters", async () => {
  // The bundled face is latin only, and `trad-chinese-informal` counts in
  // Chinese numerals. The face registered for it stays on a renderer of its
  // own so the other tests keep the bundled set.
  const counting = new PdfRenderer();

  await counting.registerFont(notoSansTc());

  const pdf = await counting.render(rows(60), {
    size: { width: 400, height: 300 },
    margin: 24,
    footer: container({
      style: { display: "flex", columnGap: 3, fontSize: 12 },
      children: [
        text("Page"),
        container({ className: "pageNumber" }),
        text("of"),
        container({ className: "totalPages trad-chinese-informal" }),
      ],
    }),
  });

  expect(pageCount(pdf)).toBeGreaterThan(1);
});

test("pageRanges keeps only the listed pages", async () => {
  const content = rows(60);
  const options = { size: { width: 400, height: 300 }, margin: 24 } as const;
  const full = await renderer.render(content, options);
  const ranged = await renderer.render(content, { ...options, pageRanges: [1, { from: 3 }] });

  expect(pageCount(full)).toBeGreaterThan(3);
  expect(pageCount(ranged)).toBe(pageCount(full) - 1);
  await expect(
    renderer.render(content, { ...options, pageRanges: [{ from: 99 }] }),
  ).rejects.toThrow("select none");
  await expect(
    renderer.render(doc, {
      viewport: { width: 600, height: 300 },
      pageRanges: [1],
    } as never),
  ).rejects.toThrow("mutually exclusive");
});

test("page counter primitives fill per page and pull their counter face", async () => {
  let loaded = false;
  const pdf = await renderer.render(rows(60), {
    size: { width: 400, height: 300 },
    margin: 24,
    fonts: [
      {
        name: "Primitive CJK",
        ranges: [[0x4e00, 0x9fff]],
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
  const pdf = await renderer.render(rows(60), {
    size: { width: 400, height: 300 },
    margin: 24,
    fonts: [
      {
        name: "Counter CJK",
        ranges: [[0x4e00, 0x9fff]],
        data: () => notoSansTc(),
      },
    ],
    footer: container({
      style: { display: "flex", fontSize: 12 },
      children: [container({ className: "totalPages trad-chinese-informal" })],
    }),
  });

  expect(pageCount(pdf)).toBeGreaterThan(1);
});

test("auto-height viewport sizes the page to content", async () => {
  const pdf = await renderer.render(rows(40), { viewport: { width: 300 } });

  expect(pageCount(pdf)).toBe(1);

  const [width, height] = mediaBox(pdf);

  // Page geometry is written in pt: 300px at 96 dpi is 225pt.
  expect(width).toBe(225);
  // 40 rows of 16px text need at least 40 line boxes of font-size height.
  expect(height).toBeGreaterThanOrEqual(40 * 16 * 0.75);
});

test("letter landscape", async () => {
  const pdf = await renderer.render(doc, { size: "letter", landscape: true });

  expect(pageCount(pdf)).toBe(1);
  expect(mediaBox(pdf)).toEqual([792, 612]);
});

test("page options skip references in unused fields", async () => {
  const size = { width: 320, height: 400 };
  const margin = { left: 4 };
  const range = { from: 1 };
  for (const option of [size, margin, range]) {
    Object.assign(option, { source: option });
  }
  const pdf = await renderer.render(doc, { size, margin, pageRanges: [range], tagged: false });
  expect(mediaBox(pdf)).toEqual([240, 300]);
});

test("accepts case-insensitive presets and per-side margins", async () => {
  const pdf = await renderer.render(doc, {
    size: "A4" as "a4",
    margin: { top: 60, bottom: 40 },
  });

  expect(pageCount(pdf)).toBe(1);
});

test("a side left out of the margin object is auto", async () => {
  const content = rows(40);
  const size = { width: 400, height: 300 } as const;
  const auto = await renderer.render(content, { size, margin: { left: 0 } });
  const zero = await renderer.render(content, {
    size,
    margin: { top: 0, right: 0, bottom: 0, left: 0 },
  });

  expect(pageCount(auto)).toBeGreaterThan(pageCount(zero));
});

test("rejects an unknown size keyword", async () => {
  await expect(renderer.render(doc, { size: "tabloid" })).rejects.toThrow("unknown page size");
});

test("accepts CSS lengths for margin, size, and viewport", async () => {
  const content = rows(40);
  const cmMargin = await renderer.render(content, {
    size: "letter landscape",
    margin: "2cm",
    tagged: false,
  });
  const pxMargin = await renderer.render(content, {
    size: { width: "11in", height: "8.5in" },
    margin: (2 * 96) / 2.54,
    tagged: false,
  });

  expect(mediaBox(cmMargin)).toEqual([792, 612]);
  expect(mediaBox(pxMargin)).toEqual([792, 612]);
  expect(pageCount(cmMargin)).toBe(pageCount(pxMargin));

  const shorthand = await renderer.render(content, {
    size: "210mm 297mm",
    margin: "auto 20mm",
    tagged: false,
  });
  const perSide = await renderer.render(content, {
    size: "a4",
    margin: { top: "auto", bottom: "auto", left: "2cm", right: "20mm" },
    tagged: false,
  });
  expect(pageCount(shorthand)).toBe(pageCount(perSide));

  const receipt = await renderer.render(doc, {
    viewport: { width: "80mm", height: "200mm" },
    tagged: false,
  });
  const [widthPt, heightPt] = mediaBox(receipt);
  expect(Math.round(widthPt)).toBe(227);
  expect(Math.round(heightPt)).toBe(567);

  await expect(renderer.render(doc, { margin: "20" })).rejects.toThrow('"20"');
  await expect(renderer.render(doc, { margin: { top: "1cm 2cm" } })).rejects.toThrow('"1cm 2cm"');
  await expect(renderer.render(doc, { viewport: { width: "80" } })).rejects.toThrow('"80"');
});

test("measures a band at full page width with counters filled", async () => {
  const footer = container({
    style: { display: "flex", columnGap: 3, fontSize: 12 },
    children: [text("Page"), container({ className: "pageNumber" })],
  });
  const size = await renderer.measure(footer, { size: { width: 400, height: 300 } });

  expect(size.width).toBe(400);
  expect(size.height).toBeGreaterThanOrEqual(12);
});

test("measure defaults to paged A4", async () => {
  const size = await renderer.measure(doc);

  // A4 at 96 dpi is 793.7px wide; the layout viewport truncates to 793.
  expect(size.width).toBe(793);
  expect(size.height).toBeGreaterThan(0);
});

test("rejects viewport combined with paged options", async () => {
  await expect(
    renderer.render(doc, {
      viewport: { width: 600, height: 300 },
      size: "a4",
    } as never),
  ).rejects.toThrow("mutually exclusive");
});

test("embeds attachments from string and Uint8Array data", async () => {
  const pdf = await renderer.render(doc, {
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

  await expect(renderer.render(doc, { attachments: [attachment, attachment] })).rejects.toThrow(
    "Two attachments are named dup.txt",
  );
});

test("rejects an invalid attachment mime type", async () => {
  await expect(
    renderer.render(doc, { attachments: [{ name: "a.txt", data: "x", mimeType: "nope" }] }),
  ).rejects.toThrow("Attachment mime type is not a type/subtype pair: nope");
});

test("rejects an invalid attachment modificationDate", async () => {
  await expect(
    renderer.render(doc, {
      attachments: [{ name: "a.txt", data: "x", modificationDate: "yesterday" }],
    }),
  ).rejects.toThrow("modificationDate");
});

test("embeds JPEG and WebP image bytes", async () => {
  const image = (name: string) =>
    new Uint8Array(readFileSync(new URL(`../../takumi-pdf/tests/images/${name}`, import.meta.url)));
  const jpeg = image("checker.jpg");
  const pdf = await renderer.render(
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

test.each(["gradient-lossless.webp", "gradient-alpha.webp"])("embeds %s", async (name) => {
  const data = new Uint8Array(
    readFileSync(new URL(`../../takumi-pdf/tests/images/${name}`, import.meta.url)),
  );
  const pdf = await renderer.render(`<img src="image" style="width:64px;height:64px" />`, {
    viewport: { width: 64, height: 64 },
    images: [{ src: "image", data }],
  });

  expect(decoder.decode(pdf)).toContain("/Subtype/Image");
});

// The wasm build has no JPEG decoder, so it cannot read the pixels a filter changes.
test("filters a JPEG where the binding decodes one", async () => {
  const jpeg = new Uint8Array(
    readFileSync(new URL("../../takumi-pdf/tests/images/checker.jpg", import.meta.url)),
  );
  const rendering = renderer.render(
    `<img src="photo" style="filter:grayscale(1);width:32px;height:32px" />`,
    { viewport: { width: 48, height: 48 }, images: [{ src: "photo", data: jpeg }] },
  );

  if (native) {
    expect(pdfHeader(await rendering)).toBe("%PDF-");
  } else {
    await expect(rendering).rejects.toThrow("Image could not be decoded");
  }
});

test("warns about a filter a PDF cannot draw", async () => {
  const warn = spyOn(console, "warn").mockImplementation(() => {});

  try {
    await renderer.render(
      `<div style="filter:blur(4px);width:40px;height:40px;background:#000"></div>`,
      { viewport: { width: 80, height: 80 } },
    );
    expect(warn.mock.calls.flat().join("\n")).toContain("left out `blur(4px)`");
  } finally {
    warn.mockRestore();
  }
});

const uncoveredDoc = container({
  style: { display: "flex", padding: 24 },
  children: [text("uncovered क", { fontSize: 16 })],
});

const uncoveredViewport = { width: 200, height: 100 };

test("uncoveredText renders through uncovered characters", async () => {
  await expect(renderer.render(uncoveredDoc, { viewport: uncoveredViewport })).rejects.toThrow(
    "No font the text can use draws क (U+0915)",
  );

  const placeholder = await renderer.render(uncoveredDoc, {
    viewport: uncoveredViewport,
    uncoveredText: "placeholder",
  });
  const blank = await renderer.render(uncoveredDoc, {
    viewport: uncoveredViewport,
    uncoveredText: "blank",
  });

  expect(pdfHeader(placeholder)).toBe("%PDF-");
  expect(Buffer.from(placeholder).equals(Buffer.from(blank))).toBe(false);
});

test("only the placeholder policy trips the standard that forbids it", async () => {
  await expect(
    renderer.render(uncoveredDoc, {
      viewport: uncoveredViewport,
      uncoveredText: "placeholder",
      pdfa: "2b",
    }),
  ).rejects.toThrow("PDF/A-2b forbids the placeholder glyph");

  const blank = await renderer.render(uncoveredDoc, {
    viewport: uncoveredViewport,
    uncoveredText: "blank",
    pdfa: "2b",
  });

  expect(pdfHeader(blank)).toBe("%PDF-");
});

test("rejects a pages value that is not an object", async () => {
  await expect(
    renderer.render(doc, { pages: false as unknown as Record<string, never> }),
  ).rejects.toThrow("pages takes an object");
  await expect(
    renderer.render(doc, { pages: [] as unknown as Record<string, never> }),
  ).rejects.toThrow("pages takes an object");
  await expect(
    renderer.render(doc, { pages: { first: false as unknown as Record<string, never> } }),
  ).rejects.toThrow("pages.first takes an object");
  await expect(
    renderer.render(doc, { pages: { nope: {} } as unknown as Record<string, never> }),
  ).rejects.toThrow("unknown page rule: nope");
});

test("loads font subsets for characters only a stylesheet adds", async () => {
  const bytes = readFileSync(join(import.meta.dir, "../../assets/fonts/geist/Geist[wght].woff2"));
  const subset = (key: string, range: [number, number]) => ({
    name: "Subset",
    key,
    unicodeRange: [range],
    data: mock(() => bytes),
  });
  const latin = subset("latin", [0x20, 0x7f]);
  const cyrillic = subset("cyrillic", [0x400, 0x4ff]);
  const greek = subset("greek", [0x370, 0x3ff]);

  await new PdfRenderer().render(container({ tagName: "div", children: [text("a")] }), {
    viewport: { width: 100, height: 100 },
    css: ["div::before { content: 'Ж' }"],
    fonts: [latin, cyrillic, greek],
  });

  expect(latin.data).toHaveBeenCalledTimes(1);
  expect(cyrillic.data).toHaveBeenCalledTimes(1);
  expect(greek.data).not.toHaveBeenCalled();
});

test("renders an HTML band with its own <style>", async () => {
  const pdf = await new PdfRenderer().render("<p>Body</p>", {
    header: '<style>.head { font-size: 20px }</style><div class="head">Head</div>',
  });

  expect(new TextDecoder().decode(pdf.subarray(0, 5))).toBe("%PDF-");
});

test("a using block frees the renderer", () => {
  const local = new PdfRenderer();

  {
    using _disposed = local;
  }

  expect(() => local.clearFonts()).toThrow();
});

test("a header's invalid style value warns and the PDF still renders", async () => {
  const warn = spyOn(console, "warn").mockImplementation(() => {});

  try {
    const pdf = await renderer.render(container({ children: [text("Body")] }), {
      header: container({ children: [text("Header")], style: { justifyContent: "star" } }),
    });

    expect(pdfHeader(pdf)).toBe("%PDF-");
    expect(warn.mock.calls.map(([message]) => String(message))).toEqual([
      expect.stringContaining('takumi: ignoring invalid value for justifyContent near "star"'),
    ]);
  } finally {
    warn.mockRestore();
  }
});

test("warns where size and margin belong when page is passed", async () => {
  const renderWarnings: { code: string; message: string }[] = [];
  const mistaken = { page: { size: "A4" } };
  await renderer.render("<div>Body</div>", {
    ...mistaken,
    onWarning: (warning) => renderWarnings.push(warning),
  });
  expect(renderWarnings.filter(({ code }) => code === "unknown-option")).toEqual([
    {
      code: "unknown-option",
      message:
        "ignored the option `page`, since `render` has no option of that name. Pass `size`, `landscape`, and `margin` at the top level, or set them in a CSS `@page` rule. `pages` is for per-page `header` and `footer` overrides.",
    },
  ]);

  const measureWarnings: { code: string; message: string }[] = [];
  await renderer.measure("<div>Body</div>", {
    ...mistaken,
    onWarning: (warning) => measureWarnings.push(warning),
  });
  expect(measureWarnings.filter(({ code }) => code === "unknown-option")).toEqual([
    {
      code: "unknown-option",
      message:
        "ignored the option `page`, since `measure` has no option of that name. Pass `size` and `landscape` at the top level, or set them in a CSS `@page` rule.",
    },
  ]);
});

test("rejects an invalid margin string with accepted forms", async () => {
  await expect(renderer.render("<div>Body</div>", { margin: "16" })).rejects.toThrow(
    `\`margin\` takes a number in CSS px, a CSS margin such as "2cm" or "1cm 2cm", "auto", or \`{ top?, right?, bottom?, left? }\`, not "16".`,
  );

  await expect(renderer.render("<div>Body</div>", { margin: { top: "1cm 2cm" } })).rejects.toThrow(
    `\`margin\` side takes a number in CSS px, a CSS length such as "20mm" or "1in", or "auto", not "1cm 2cm".`,
  );
});

test("warns about an option it does not have", async () => {
  const warn = spyOn(console, "warn").mockImplementation(() => {});
  const mistaken = { heder: container({ children: [text("Header")] }), stylesheets: ["p {}"] };
  const loading = { loadFallbacks: () => [], signal: AbortSignal.timeout(60_000) };

  try {
    await renderer.render(container({ children: [text("Body")] }), { ...mistaken, ...loading });

    expect(warn.mock.calls).toEqual([
      [
        "takumi: ignored the option `heder`, since `render` has no option of that name. Did you mean `header`?",
      ],
      ["takumi: ignored the option `stylesheets`, since `render` has no option of that name."],
    ]);
  } finally {
    warn.mockRestore();
  }
});

test("onLayout counts the pages written, including prepared documents", async () => {
  const content = rows(60);
  const options = { size: { width: 400, height: 300 }, margin: 24 };
  const counts: number[] = [];
  const onLayout = async ({ pageCount }: { pageCount: number }) => {
    await Promise.resolve();
    counts.push(pageCount);
  };
  const full = await renderer.render(content, { ...options, onLayout });
  const prepared = await renderer.prepare(content, { ...options, pageRanges: [2, 3] });
  const range = await renderer.render(prepared, { onLayout });
  const single = await renderer.render("<div></div>", {
    viewport: { width: 80, height: 40 },
    onLayout,
  });

  expect(counts).toEqual([pageCount(full), 2, 1]);
  expect(pageCount(range)).toBe(2);
  expect(pageCount(single)).toBe(1);
  expect(full).toEqual(await renderer.render(content, options));
  await expect(
    renderer.render(content, { ...options, pageRanges: [999], onLayout }),
  ).rejects.toThrow();
  expect(counts).toHaveLength(3);
});

test("a rejected onLayout rejects the render", async () => {
  await expect(
    renderer.render("<div>Invoice</div>", {
      onLayout: () => Promise.reject(new Error("too many pages")),
    }),
  ).rejects.toThrow("too many pages");
});

test("onLayout reports only body fragments on the selected pages", async () => {
  const source =
    '<div><div id="fixed" style="position:fixed;left:0;top:0;width:20px;height:10px">F</div><div id="body" style="height:400px;background:red"></div></div>';
  const fragments: string[] = [];

  await renderer.render(source, {
    size: { width: 280, height: 180 },
    margin: 30,
    header: '<div id="head">Header</div>',
    footer: '<div id="foot">Footer</div>',
    pageRanges: [2, 4],
    onLayout({ rects }) {
      for (const { id, page } of rects) {
        fragments.push(`${id} on ${page}`);
      }
    },
  });

  expect(fragments).toEqual(["body on 1", "body on 2"]);
});

test("onLayout clips named boxes to the viewport and ancestor overflow", async () => {
  const source =
    '<div style="overflow:hidden;width:60px;height:40px"><div id="wide" style="width:120px;height:80px"></div><div id="below" style="height:20px"></div></div>';
  const viewport = { width: 200, height: 32 };
  const onLayout = mock(() => {});
  const pdf = await renderer.render(source, { viewport, onLayout });

  expect(onLayout).toHaveBeenCalledWith({
    pageCount: 1,
    rects: [{ id: "wide", page: 1, x: 0, y: 0, width: 45, height: 24 }],
  });
  expect(pdf).toEqual(await renderer.render(source, { viewport }));
});

test("imageLimits covers a JPEG the PDF can embed without decoding", async () => {
  const data = readFileSync(new URL("../../takumi-pdf/tests/images/checker.jpg", import.meta.url));
  const options = { viewport: { width: 48, height: 48 }, images: [{ src: "photo", data }] };
  const source = '<img src="photo" style="width:32px;height:32px" />';
  using limited = new PdfRenderer({ imageLimits: { maxDimension: 1 } });

  expect(decoder.decode(await renderer.render(source, options))).toContain("/DCTDecode");
  expect(decoder.decode(await limited.render(source, options))).not.toContain("/DCTDecode");
});

test("warns with hints for common pdf and metadata option mistakes", async () => {
  const warnings: string[] = [];
  const pdfRenderer = new PdfRenderer();
  const options = {
    bookmarks: true,
    metadata: { author: "Jane", subject: "Report", language: "en" },
    onWarning: (w: { message: string }) => warnings.push(w.message),
  };
  await Reflect.apply(pdfRenderer.render, pdfRenderer, ["<p>Hi</p>", options]);

  expect(warnings.some((m) => m.includes("outline: true"))).toBe(true);
  expect(warnings.some((m) => m.includes("authors"))).toBe(true);
  expect(warnings.some((m) => m.includes("description"))).toBe(true);
  expect(warnings.some((m) => m.includes("lang"))).toBe(true);
});
