import { expect, spyOn, test } from "bun:test";
import { prepareSource, renderPrepared, type TakumiWarning } from "../src";
import { fontBackend } from "./font-backend";

test("a prepared document never retains its caller's receiver", async () => {
  const printed = spyOn(console, "warn").mockImplementation(() => {});
  const read: TakumiWarning[] = [];
  const drawn: TakumiWarning[] = [];
  const { fonts } = fontBackend();
  try {
    const prepared = await prepareSource(
      fonts,
      "a",
      {},
      { onWarning: (warning) => read.push(warning) },
      (request) => {
        request.reportWarning?.("unsupported-css", "read");
        request.reportWarning?.("unresolved-font-family", "Pending");
        return { images: [], fonts: [], missingCharacters: ["中"] };
      },
    );
    await renderPrepared(
      fonts,
      prepared,
      { onWarning: (warning) => drawn.push(warning) },
      (_, options) => {
        options.reportWarning?.("unsupported-css", "draw");
        options.reportWarning?.("unresolved-font-family", "Missing");
      },
    );
    expect(read).toEqual([
      { code: "unsupported-css", message: "read" },
      { code: "missing-glyph", message: expect.stringContaining("中") },
    ]);
    expect(drawn).toEqual([
      { code: "unsupported-css", message: "draw" },
      {
        code: "unresolved-font-family",
        message: expect.stringContaining('No font provides the family "Missing"'),
      },
    ]);
    expect(printed).not.toHaveBeenCalled();
  } finally {
    printed.mockRestore();
  }
});

import type { RenderOptions } from "../src/image-renderer";

function fakeImageBackend() {
  return {
    ...fontBackend().backend,
    registerFont: () => [],
    cacheFont: () => [],
    cachedFonts: () => undefined,
    unregisterFont: () => false,
    clearFonts: () => {},
    render: () => new Uint8Array(),
    renderSvg: () => "",
    measure: () => {
      const transform: [number, number, number, number, number, number] = [1, 0, 0, 1, 0, 0];
      return { width: 0, height: 0, transform, runs: [], children: [] };
    },
    needs: () => ({ images: [], fonts: [] }),
    renderAnimation: () => new Uint8Array(),
    animationNeeds: () => ({ images: [], fonts: [] }),
    cacheStats: () => ({
      memory: { current: 0, high: 0 },
      images: { current: 0, hits: 0, misses: 0, evictions: 0 },
      glyphs: { current: 0, hits: 0, misses: 0, evictions: 0 },
      fonts: { current: 0, hits: 0, misses: 0, evictions: 0 },
    }),
    renderAsDataUrl: () => "",
  };
}

const silentOptionCases: {
  name: string;
  options: RenderOptions;
  expected: { code: TakumiWarning["code"]; text: string }[];
}[] = [
  {
    name: "jpeg quality 200 warns once",
    options: { format: "jpeg", quality: 200 },
    expected: [{ code: "unknown-option", text: "clamped `quality` from 200 to 100" }],
  },
  {
    name: "jpeg quality 300 warns once",
    options: { format: "jpeg", quality: 300 },
    expected: [{ code: "unknown-option", text: "clamped `quality` from 300 to 100" }],
  },
  {
    name: "lossless webp quality 200 stays silent",
    options: { format: "webp", lossless: true, quality: 200 },
    expected: [],
  },
  {
    name: "deprecated floyd-steinberg dithering warns once",
    options: { dithering: "floyd-steinberg" },
    expected: [
      {
        code: "deprecated-option",
        text: '`dithering: "floyd-steinberg"` is treated as `"ordered-bayer"`',
      },
    ],
  },
];

for (const { name, options, expected } of silentOptionCases) {
  test(`render: ${name}`, async () => {
    const { ImageRenderer } = await import("../src/image-renderer");
    const warnings: TakumiWarning[] = [];
    const renderer = new ImageRenderer(fakeImageBackend());
    const prepared = await renderer.prepare("<div></div>", {
      onWarning: (warning) => warnings.push(warning),
    });
    await renderer.render(prepared, {
      ...options,
      onWarning: (warning) => warnings.push(warning),
    });
    expect(warnings).toHaveLength(expected.length);
    for (const item of expected) {
      expect(warnings).toContainEqual({
        code: item.code,
        message: expect.stringContaining(item.text),
      });
    }
  });
}

test("prepareAnimation + renderAnimation warns on the present call's onWarning", async () => {
  const { ImageRenderer } = await import("../src/image-renderer");
  const prepareWarnings: TakumiWarning[] = [];
  const renderWarnings: TakumiWarning[] = [];
  const renderer = new ImageRenderer(fakeImageBackend());
  const prepared = await renderer.prepareAnimation({
    scenes: [{ node: "<div></div>", durationMs: 100 }],
    fps: 10,
    width: 10,
    height: 10,
    format: "webp",
    quality: 200,
    onWarning: (warning) => prepareWarnings.push(warning),
  });
  await renderer.renderAnimation(prepared, {
    onWarning: (warning) => renderWarnings.push(warning),
  });
  expect(prepareWarnings).toEqual([]);
  expect(renderWarnings).toContainEqual({
    code: "unknown-option",
    message: expect.stringContaining("clamped `quality` from 200 to 100"),
  });
});

test("measure ignores quality and dithering warnings", async () => {
  const { ImageRenderer } = await import("../src/image-renderer");
  const warnings: TakumiWarning[] = [];
  const renderer = new ImageRenderer(fakeImageBackend());
  await renderer.measure("<div></div>", {
    format: "jpeg",
    quality: 200,
    dithering: "floyd-steinberg",
    onWarning: (warning) => warnings.push(warning),
  });
  expect(warnings).toEqual([]);
});

test("render(prepared) uses the format fixed by prepare()", async () => {
  const { ImageRenderer } = await import("../src/image-renderer");
  const renderer = new ImageRenderer(fakeImageBackend());

  const run = async (prep: RenderOptions, draw: Record<string, unknown>) => {
    const pw: TakumiWarning[] = [];
    const rw: TakumiWarning[] = [];
    const p = await renderer.prepare("<div></div>", { ...prep, onWarning: (w) => pw.push(w) });
    await Reflect.apply(renderer.render.bind(renderer), undefined, [
      p,
      { ...draw, onWarning: (w: TakumiWarning) => rw.push(w) },
    ]);
    return { pw, rw };
  };

  // (a) prepare jpeg + quality 300 -> warns on render()
  const a = await run({ format: "jpeg", quality: 300 }, {});
  expect(a.pw).toEqual([]);
  expect(a.rw).toContainEqual({
    code: "unknown-option",
    message: expect.stringContaining("clamped `quality` from 300 to 100"),
  });

  // (b) prepare jpeg, render quality 300 -> warns on render()
  const b = await run({ format: "jpeg" }, { quality: 300 });
  expect(b.rw).toContainEqual({
    code: "unknown-option",
    message: expect.stringContaining("clamped `quality` from 300 to 100"),
  });

  // (c) prepare png, render jpeg + quality 300 -> png wins, no quality warning
  const cRes = await run({ format: "png" }, { format: "jpeg", quality: 300 });
  expect(cRes.rw).toEqual([]);
});

test("prints each option warning once across renderers without a receiver", async () => {
  const { ImageRenderer } = await import("../src/image-renderer");
  const printed = spyOn(console, "warn").mockImplementation(() => {});
  try {
    const options: RenderOptions = { format: "jpeg", quality: 201, dithering: "floyd-steinberg" };
    for (const quality of [201, 202, 203]) {
      const renderer = new ImageRenderer(fakeImageBackend());
      await renderer.render("<div></div>", { ...options, quality });
    }
    expect(printed).toHaveBeenCalledTimes(2);
  } finally {
    printed.mockRestore();
  }
});

test("renderAnimation reports dithering only as an unknown option", async () => {
  const { ImageRenderer } = await import("../src/image-renderer");
  const renderer = new ImageRenderer(fakeImageBackend());
  const warnings: TakumiWarning[] = [];
  const options = {
    scenes: [{ node: "<div></div>", durationMs: 100 }],
    fps: 10,
    width: 10,
    height: 10,
    dithering: "floyd-steinberg",
    onWarning: (warning: TakumiWarning) => warnings.push(warning),
  };
  await renderer.renderAnimation(options);
  const prepared = await renderer.prepareAnimation(options);
  await renderer.renderAnimation(prepared, options);
  const warning: TakumiWarning = {
    code: "unknown-option",
    message: "ignored the option `dithering`, since `renderAnimation` has no option of that name.",
  };
  expect(warnings).toEqual([warning, warning]);

  const printed = spyOn(console, "warn").mockImplementation(() => {});
  try {
    const { onWarning: _, ...withoutReceiver } = options;
    await renderer.renderAnimation(withoutReceiver);
    await renderer.renderAnimation(withoutReceiver);
    expect(printed).toHaveBeenCalledTimes(1);
    expect(printed).toHaveBeenCalledWith(`takumi: ${warning.message}`);
  } finally {
    printed.mockRestore();
  }
});
