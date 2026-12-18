import { afterAll, describe, expect, mock, spyOn, test } from "bun:test";
import type { Child } from "@takumi-rs/bindings-js/tools";
import {
  type Fallback,
  type FallbackAsset,
  fontFromUrl,
  type FontLoader,
  type PrepareOptions,
  Renderer,
} from "../src/export";

const monoData = await Bun.file("../assets/fonts/geist/GeistMono[wght].woff2").arrayBuffer();
const cjkData = await Bun.file(
  "../assets/fonts/noto-sans/NotoSansTC-VariableFont_wght.woff2",
).arrayBuffer();

let hookRequests = 0;
const server = Bun.serve({
  port: 0,
  fetch: (request) => {
    if (new URL(request.url).pathname !== "/hook.woff2") {
      return new Response(null, { status: 404 });
    }

    hookRequests++;

    return new Response(cjkData);
  },
});

afterAll(() => server.stop());

const options = { width: 128, height: 64 } as const;
const cjk: FontLoader = { name: "Noto Sans TC", data: cjkData };
const font = (loader: FontLoader): FallbackAsset => ({ type: "font", font: loader });
const line = (content: string, fontFamily?: string): Child => ({
  tag: "div",
  style: `width: 128px; height: 64px; font-size: 24px; background-color: #fff${
    fontFamily ? `; font-family: ${fontFamily}` : ""
  }`,
  children: content,
});

/** The warning for the font at `url` that failed to load. */
const fontFailure = (url: string) =>
  expect.stringContaining(`takumi: Failed to load the font ${url}: `);

const missingGlyphs = "takumi: No font draws";
const unresolvedFamily = "takumi: No font provides the family";

/** The text quoted in each of `warnings` that starts with `prefix`. */
const quotedOf = (warnings: string[], prefix: string) =>
  warnings.flatMap((warning) =>
    warning.startsWith(prefix) ? (/"([^"]*)"/.exec(warning)?.slice(1) ?? []) : [],
  );

/** The characters the missing glyphs warning among `warnings` names, none without one. */
const missingOf = (warnings: string[]) => [...quotedOf(warnings, missingGlyphs).join("")];

/** Calls `run`, returning what it returns with the messages it printed through `console.warn`. */
const printing = async <T>(run: () => Promise<T>) => {
  const warn = spyOn(console, "warn").mockImplementation(() => {});

  try {
    const result = await run();

    return { result, warnings: warn.mock.calls.map(([message]) => String(message)) };
  } finally {
    warn.mockRestore();
  }
};

/** Prepares `node` with `renderer` and renders it once, collecting the warnings the render prints. */
const prepareWarnings = async (
  node: Child,
  prepareOptions: PrepareOptions,
  renderer = new Renderer(),
) => {
  const { result: prepared, warnings } = await printing(async () => {
    const prepared = await renderer.prepare(node, prepareOptions);

    await renderer.render(prepared);

    return prepared;
  });

  return { prepared, warnings };
};

describe("the warnings of a prepare", () => {
  test("is empty when the built-in font draws every character", async () => {
    const { warnings } = await prepareWarnings(line("Hello"), options);

    expect(warnings).toEqual([]);
  });

  test("names each character no font draws once", async () => {
    const { warnings } = await prepareWarnings(line("a中 b中文"), options);

    expect(warnings).toEqual([
      'takumi: No font draws "中文". Add a font that covers them to `fonts`, or return one from `loadFallbacks`.',
    ]);
  });

  test("leaves out the characters a listed font draws", async () => {
    const { warnings } = await prepareWarnings(line("a中"), { ...options, fonts: [cjk] });

    expect(missingOf(warnings)).toEqual([]);
  });

  test("leaves out the characters a listed subset draws, and keeps the ones past its range", async () => {
    const subset: FontLoader = { name: "Mono", data: monoData, unicodeRange: [[0x20, 0x7e]] };
    const { warnings } = await prepareWarnings(line("a中", "Mono"), {
      ...options,
      fonts: [subset],
    });

    expect(missingOf(warnings)).toEqual(["中"]);
  });

  test("names the families no font provides, but no generic keyword", async () => {
    const { warnings } = await prepareWarnings(line("a", "Missing, sans-serif"), {
      ...options,
      fontFamilies: ["Mono", "Absent"],
      fonts: [{ name: "Mono", data: monoData }],
    });

    expect(quotedOf(warnings, unresolvedFamily)).toEqual(["Missing", "Absent"]);
  });

  test("names an optional font that failed to load", async () => {
    const url = `${server.url}missing.woff2`;
    const { warnings } = await prepareWarnings(line("a"), {
      ...options,
      fonts: [fontFromUrl(url, { optional: true })],
    });

    expect(warnings).toEqual([fontFailure(url)]);
  });
});

describe("loadFallbacks", () => {
  test("loads the fonts it returns into the render, which then raises no warning", async () => {
    const renderer = new Renderer();
    const loadFallbacks = mock((_fallbacks: Fallback[]) => [font(cjk)]);
    const without = await renderer.render(line("a中"), options);
    const { prepared, warnings } = await prepareWarnings(
      line("a中"),
      { ...options, loadFallbacks },
      renderer,
    );

    expect(loadFallbacks.mock.calls).toEqual([[[{ type: "text", grapheme: "中" }]]]);
    expect(warnings).toEqual([]);
    expect(await renderer.render(prepared)).not.toEqual(without);
    expect(await renderer.render(prepared)).toEqual(
      await renderer.render(line("a中"), { ...options, fonts: [cjk] }),
    );
  });

  test("runs for a render without prepare", async () => {
    const renderer = new Renderer();
    const loadFallbacks = mock(() => [font(cjk)]);

    expect(await renderer.render(line("a中"), { ...options, loadFallbacks })).toEqual(
      await renderer.render(line("a中"), { ...options, fonts: [cjk] }),
    );
    expect(loadFallbacks).toHaveBeenCalledTimes(1);
  });

  test("joins an explicit fontFamilies with the families of the fonts it returns", async () => {
    const { warnings } = await prepareWarnings(line("a中"), {
      ...options,
      fontFamilies: ["Mono"],
      fonts: [{ name: "Mono", data: monoData }],
      loadFallbacks: () => [font(cjk)],
    });

    expect(warnings).toEqual([]);
  });

  test("is not called when every character is covered, and keeps what stays uncovered", async () => {
    const covered = mock(() => undefined);

    await new Renderer().prepare(line("abc"), { ...options, loadFallbacks: covered });
    expect(covered).not.toHaveBeenCalled();

    const { warnings } = await prepareWarnings(line("a中"), {
      ...options,
      loadFallbacks: () => [font({ name: "Mono", data: monoData })],
    });

    expect(missingOf(warnings)).toEqual(["中"]);
  });

  test("leaves the warning's characters alone when it changes the list it receives", async () => {
    const { warnings } = await prepareWarnings(line("a中"), {
      ...options,
      loadFallbacks: (fallbacks) => {
        fallbacks.splice(0);

        return undefined;
      },
    });

    expect(missingOf(warnings)).toEqual(["中"]);
  });

  test("loads the @font-face files a family it adds reaches", async () => {
    const node = {
      tag: "div",
      style:
        "width: 128px; height: 64px; font-size: 24px; font-weight: 700; background-color: #fff",
      children: "a中",
    };
    const { warnings } = await prepareWarnings(node, {
      ...options,
      css: [
        `@font-face { font-family: Hook; font-weight: 700; src: url(${server.url}hook.woff2) }`,
      ],
      fontFamilies: ["Mono"],
      fonts: [{ name: "Mono", data: monoData }],
      loadFallbacks: () => [font({ name: "Hook", data: cjkData, weight: 400 })],
    });

    expect(hookRequests).toBe(1);
    expect(warnings).toEqual([]);
  });
});

describe("a render without prepare", () => {
  test("prints what it could not draw when it passes loadFallbacks", async () => {
    const { warnings } = await printing(() =>
      new Renderer().render(line("a中", "Missing"), {
        ...options,
        loadFallbacks: () => undefined,
      }),
    );

    expect(missingOf(warnings)).toEqual(["中"]);
    expect(quotedOf(warnings, unresolvedFamily)).toEqual(["Missing"]);
  });
});

describe("a style attribute's warnings", () => {
  const html = '<div style="width: banana">x</div>';
  const options: { width: number; height: number; report: true } = {
    width: 8,
    height: 8,
    report: true,
  };

  test("give each render of the same source the same report, once", async () => {
    const renderer = new Renderer();
    const first = await renderer.render(html, options);
    const second = await renderer.render(html, options);

    expect(first.warnings.map(({ message }) => message)).toEqual([
      "ignoring invalid value `width: banana` at line 1, column 1 of its `style` attribute",
    ]);
    expect(second.warnings).toEqual(first.warnings);
  });

  test("print once when a prepared source renders", async () => {
    const renderer = new Renderer();
    const prepared = await renderer.prepare(html, { width: 8, height: 8 });
    const rendered = await renderer.render(prepared, { report: true });

    expect(rendered.warnings.map(({ message }) => message)).toEqual([
      "ignoring invalid value `width: banana` at line 1, column 1 of its `style` attribute",
    ]);
  });
});
