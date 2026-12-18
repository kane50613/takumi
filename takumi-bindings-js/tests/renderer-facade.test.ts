import { afterEach, describe, expect, mock, spyOn, test } from "bun:test";
import * as reported from "../src/prepared";
import type { Fallback, FallbackAsset } from "../src/fallbacks";
import type { ListedFont, PrepareExtras, Prepared, SourceExtras } from "../src/prepared";
import type { FontLoader, FontRegistry, FontScope, RegisteredFamilyLike } from "../src/renderer";
import { fontFromUrl, googleFonts } from "../src/fonts";
import type { Node } from "../src/types";
import { fontBackend } from "./font-backend";

type Awaitable<T> = T | Promise<T>;
type SourceReader = Parameters<typeof reported.prepareSource>[4];
/** A reader as a test writes it, answering what the source needs without warnings. */
type Read = (
  ...args: Parameters<SourceReader>
) => Awaitable<Awaited<ReturnType<SourceReader>>["output"]>;

/** `read` as a binding answers, with the warnings it gave: none here. */
const unreported =
  <A extends unknown[], T>(read: (...args: A) => Awaitable<T>) =>
  async (...args: A) => ({ output: await read(...args), warnings: [] });

function prepareSource<TFamily extends RegisteredFamilyLike, TSource, TLayout>(
  registry: FontRegistry<TFamily>,
  source: TSource,
  layout: TLayout,
  extras: SourceExtras,
  read: Read,
) {
  return reported.prepareSource(registry, source, layout, extras, unreported(read));
}

function readSource<TFamily extends RegisteredFamilyLike, TSource, TLayout>(
  registry: FontRegistry<TFamily>,
  source: TSource,
  layout: TLayout,
  extras: SourceExtras,
  read: Read,
) {
  return reported.readSource(registry, source, layout, extras, unreported(read));
}

function renderPrepared<
  TFamily extends RegisteredFamilyLike,
  TSource,
  TLayout,
  TOutput extends { signal?: AbortSignal },
  TResult,
>(
  registry: FontRegistry<TFamily>,
  prepared: Prepared<TSource, TLayout>,
  output: TOutput,
  call: (
    ...args: Parameters<
      Parameters<typeof reported.renderPrepared<TFamily, TSource, TLayout, TOutput, TResult>>[3]
    >
  ) => Awaitable<TResult>,
) {
  return reported.renderPrepared(registry, prepared, output, unreported(call));
}

const bytes = () => new Uint8Array([1, 2, 3]);

afterEach(() => mock.restore());

/** Answers the global `fetch` with `fetch`, which goes through the shared store as a caller's own `fetch` would not. */
const answerFetch = (fetch: (input: string | URL | Request) => Promise<Response>) => {
  spyOn(globalThis, "fetch").mockImplementation(
    Object.assign(fetch, { preconnect: globalThis.fetch.preconnect }),
  );
};
const textNode = (text: string): Node => ({ type: "text", text });

/** The warnings among `messages` about characters no font draws. */
const missingOf = (messages: string[]) =>
  messages.filter((message) => message.startsWith("takumi: No font draws"));

/** Silences `console.warn`, returning a function that lists the messages it received. */
const printed = () => {
  const warn = spyOn(console, "warn").mockImplementation(() => {});

  return () => warn.mock.calls.map(([message]) => String(message));
};

/** Renders `prepared` once, which prints the warnings it holds. */
const rendered = async <TSource, TLayout>(
  registry: ReturnType<typeof fontBackend>["fonts"],
  prepared: Prepared<TSource, TLayout>,
) => {
  await renderPrepared(registry, prepared, {}, () => "png");
};

const rangedFont = (name: string, unicodeRange: [number, number][]): FontLoader => ({
  name,
  unicodeRange,
  data: () => bytes(),
});

/** The listed fonts a render of `text` loads, as a backend's needs reports them: each whose range covers a character of it. */
const fontsFor = (text: string, listed: ListedFont[] = []) =>
  listed.flatMap((font, id) =>
    [...text].some((character) => {
      const codepoint = character.codePointAt(0) ?? 0;
      const ranges: [number, number][] = font.unicodeRange ?? [[0, 0x10ffff]];

      return ranges.some(([from, to]) => codepoint >= from && codepoint <= to);
    })
      ? [id]
      : [],
  );

/** Reads `node`, whose text stands in for the characters a backend reads, then renders nothing. */
const render = async (
  fonts: ReturnType<typeof fontBackend>["fonts"],
  extras: PrepareExtras & { fontFamilies?: string[] },
  node: Node,
) =>
  renderPrepared(
    fonts,
    await readSource(fonts, node, {}, extras, ({ fonts: listed }) => ({
      images: [],
      fonts: fontsFor(node.type === "text" ? node.text : "", listed),
    })),
    { signal: extras.signal },
    () => undefined,
  );

/** Mirrors the per-backend `Renderer` wiring so the shared body is exercised through all methods. */
const stub = () => {
  const { fonts } = fontBackend();
  const inner = {
    render: mock((_node: Node, _options: unknown, _signal?: AbortSignal) => "png"),
    renderSvg: mock((_node: Node, _options: unknown, _signal?: AbortSignal) => "svg"),
    measure: mock((_node: Node, _options: unknown, _signal?: AbortSignal) => "measured"),
    renderAnimation: mock((_options: unknown, _signal?: AbortSignal) => "anim"),
  };
  const characters = (nodes: Node[]) =>
    nodes.map((node) => (node.type === "text" ? node.text : "")).join("");
  const draw =
    (call: typeof inner.render) =>
    async (node: Node, options: { signal?: AbortSignal; fonts?: FontLoader[] } = {}) =>
      renderPrepared(
        fonts,
        await readSource(fonts, node, {}, options, ({ fonts: listed }) => ({
          images: [],
          fonts: fontsFor(characters([node]), listed),
        })),
        { signal: options.signal },
        (source, opts, signal) => call(source, opts, signal),
      );

  return {
    inner,
    render: draw(inner.render),
    renderSvg: draw(inner.renderSvg),
    measure: draw(inner.measure),
    async renderAnimation(options: {
      scenes: { node: Node }[];
      signal?: AbortSignal;
      fonts?: FontLoader[];
    }) {
      const { scenes, ...extras } = options;
      const prepared = await readSource(fonts, scenes, {}, extras, ({ fonts: listed }) => ({
        images: [],
        fonts: fontsFor(characters(scenes.map((scene) => scene.node)), listed),
      }));

      return renderPrepared(fonts, prepared, { signal: options.signal }, (sources, opts, signal) =>
        inner.renderAnimation({ ...opts, scenes: sources }, signal),
      );
    },
  };
};

describe("readSource and renderPrepared abort policy", () => {
  test("a pre-aborted signal rejects before resources resolve", async () => {
    const { fonts } = fontBackend();
    const resolve = spyOn(fonts, "resolveResources");

    await expect(render(fonts, { signal: AbortSignal.abort() }, textNode("A"))).rejects.toThrow();
    expect(resolve).not.toHaveBeenCalled();
  });

  test("a signal aborted during resolution rejects after resources resolve", async () => {
    const { fonts } = fontBackend();
    const resolve = spyOn(fonts, "resolveResources");
    const controller = new AbortController();
    const font: FontLoader = {
      name: "Fam",
      data: () => {
        controller.abort();
        return bytes();
      },
    };

    await expect(
      render(fonts, { fonts: [font], signal: controller.signal }, textNode("A")),
    ).rejects.toThrow();
    expect(resolve).toHaveBeenCalled();
  });
});

test("a signal aborted while images load starts no listed font", async () => {
  const { fonts } = fontBackend();
  const controller = new AbortController();
  const data = mock(bytes);
  const latin: [number, number][] = [[0x41, 0x5a]];
  const font = { name: "Fam", unicodeRange: latin, data };
  const image = {
    src: "logo",
    data: () => {
      controller.abort();

      return bytes();
    },
  };

  await expect(
    prepareSource(
      fonts,
      textNode("A"),
      {},
      { fonts: [font], images: [image], signal: controller.signal },
      () => ({ images: [], fonts: [0] }),
    ),
  ).rejects.toThrow();
  expect(data).not.toHaveBeenCalled();
});

test("a signal aborted while the fonts list resolves starts no image loader", async () => {
  const { fonts } = fontBackend();
  const controller = new AbortController();
  const list = Promise.withResolvers<FontLoader[]>();
  const data = mock(bytes);
  const rendering = render(
    fonts,
    { fonts: list.promise, images: [{ src: "logo", data }], signal: controller.signal },
    textNode("A"),
  );

  controller.abort();
  list.resolve([]);

  await expect(rendering).rejects.toThrow();
  expect(data).not.toHaveBeenCalled();
});

describe("readSource and renderPrepared resource forwarding", () => {
  test("fonts, images and fontFamilies reach resolveResources", async () => {
    const { fonts } = fontBackend();
    const resolve = spyOn(fonts, "resolveResources");
    const font = rangedFont("Fam", [[0x41, 0x5a]]);
    const images = [{ src: "a", data: bytes() }];

    await render(fonts, { fonts: [font], images, fontFamilies: ["Explicit"] }, textNode("A"));

    expect(resolve).toHaveBeenCalledWith(
      [font],
      [{ src: "a", data: bytes(), cache: undefined }],
      ["Explicit"],
      expect.any(Function),
      { files: undefined, implicitFamilies: false, warnings: [] },
    );
  });

  test("fonts accepts a promise of the list", async () => {
    const { fonts } = fontBackend();
    const resolve = spyOn(fonts, "resolveResources");
    const font = rangedFont("Fam", [[0x41, 0x5a]]);

    await render(fonts, { fonts: Promise.resolve([font]) }, textNode("A"));

    expect(resolve).toHaveBeenCalledWith([font], [], undefined, expect.any(Function), {
      files: undefined,
      implicitFamilies: false,
      warnings: [],
    });
  });

  test("the characters the backend reads drive font subsetting", async () => {
    const { fonts } = fontBackend();
    const resolve = spyOn(fonts, "resolveResources");
    const font = rangedFont("Fam", [[0x4e00, 0x4e00]]);

    await render(fonts, { fonts: [font] }, textNode("0"));

    expect(resolve).toHaveBeenCalledWith([], [], undefined, expect.any(Function), {
      files: undefined,
      implicitFamilies: false,
      warnings: [],
    });
  });
});

describe("shared Renderer body", () => {
  test("every method forwards resolved resources to its inner call", async () => {
    const backend = stub();
    const font = rangedFont("Fam", [[0x41, 0x5a]]);
    const node = textNode("A");

    await backend.render(node, { fonts: [font] });
    await backend.renderSvg(node, { fonts: [font] });
    await backend.measure(node, { fonts: [font] });

    for (const call of [backend.inner.render, backend.inner.renderSvg, backend.inner.measure]) {
      expect(call).toHaveBeenCalledWith(
        node,
        { fontFamilies: ["Fam"], fontScope: { listed: ["Fam:::65-90:"] }, images: [] },
        undefined,
      );
    }
  });

  test("a pre-aborted signal keeps the inner call from running", async () => {
    const backend = stub();

    await expect(backend.render(textNode("A"), { signal: AbortSignal.abort() })).rejects.toThrow();
    expect(backend.inner.render).not.toHaveBeenCalled();
  });

  test("renderAnimation subsets fonts across every scene node", async () => {
    const backend = stub();
    const fontA = rangedFont("A", [[0x41, 0x41]]);
    const fontB = rangedFont("B", [[0x42, 0x42]]);

    const scenes = [{ node: textNode("A") }, { node: textNode("B") }];
    await backend.renderAnimation({ scenes, fonts: [fontA, fontB] });

    expect(backend.inner.renderAnimation).toHaveBeenCalledWith(
      {
        scenes,
        fontFamilies: ["A", "B"],
        fontScope: { listed: ["A:::65-65:", "B:::66-66:"] },
        images: [],
      },
      undefined,
    );
  });
});

describe("@font-face files", () => {
  test("prepare loads each reached file, and a failed one moves its rule on to the next src", async () => {
    const { fonts, files, backend } = fontBackend();
    const fetch = mock(async (input: string | URL | Request) =>
      String(input).endsWith("missing.woff2")
        ? new Response(null, { status: 404 })
        : new Response(bytes()),
    );
    const reads = mock(({ fontScope: { failed = [] } }: { fontScope: FontScope }) => ({
      images: [],
      fonts: [],
      fontFiles: failed.includes("https://fonts.test/missing.woff2")
        ? ["https://fonts.test/face.woff2"]
        : ["https://fonts.test/missing.woff2"],
    }));
    const call = mock((_source: unknown, _options: { fontScope: FontScope }) => undefined);

    const prepared = await prepareSource(fonts, textNode("a"), {}, { images: { fetch } }, reads);

    await renderPrepared(fonts, prepared, {}, call);

    expect(backend.cacheFontFile).toHaveBeenCalledTimes(1);
    expect(files.has("https://fonts.test/face.woff2")).toBe(true);
    expect(call.mock.calls[0]?.[1].fontScope.failed).toEqual(["https://fonts.test/missing.woff2"]);
  });
});

describe("@font-face files a prepared render loaded", () => {
  const url = "https://fonts.test/face.woff2";
  const prepare = async (
    fonts: ReturnType<typeof fontBackend>["fonts"],
    fetch: (input: string | URL | Request) => Promise<Response>,
  ) => {
    answerFetch(fetch);

    return prepareSource(fonts, textNode("a"), {}, {}, () => ({
      images: [],
      fonts: [],
      fontFiles: [url],
    }));
  };

  test("stay leased while the render runs", async () => {
    const { fonts, backend, leases } = fontBackend();
    const fetch = mock(async () => new Response(bytes()));
    const prepared = await prepare(fonts, fetch);
    let leased: number[] = [];

    await renderPrepared(fonts, prepared, {}, () => {
      leased = [...leases];
    });

    expect(fetch).toHaveBeenCalledTimes(1);
    expect(backend.cachedFontFile).toHaveBeenCalledWith(url, leased[0]);
  });

  test("load again from the store when the renderer evicted them since prepare", async () => {
    const { fonts, files, backend } = fontBackend();
    const fetch = mock(async () => new Response(bytes()));
    const call = mock((_source: unknown, _options: { fontScope: FontScope }) => undefined);
    const prepared = await prepare(fonts, fetch);

    files.clear();
    await renderPrepared(fonts, prepared, {}, call);

    expect(fetch).toHaveBeenCalledTimes(1);
    expect(backend.cacheFontFile).toHaveBeenCalledTimes(2);
    expect(files.has(url)).toBe(true);
    expect(call.mock.calls[0]?.[1].fontScope.failed).toBeUndefined();
  });

  test("move their rule on when loading them again fails", async () => {
    const { fonts, files } = fontBackend();
    const fetch = mock(async () => new Response(bytes()));
    const call = mock((_source: unknown, _options: { fontScope: FontScope }) => undefined);
    // A caller's own `fetch` skips the shared store, so loading the file again downloads it.
    const prepared = await prepareSource(fonts, textNode("a"), {}, { images: { fetch } }, () => ({
      images: [],
      fonts: [],
      fontFiles: [url],
    }));

    files.clear();
    fetch.mockImplementation(async () => new Response(null, { status: 404 }));
    await renderPrepared(fonts, prepared, {}, call);

    expect(call.mock.calls[0]?.[1].fontScope.failed).toEqual([url]);
  });
});

test("prepare loads each @font-face file once even when the cache releases it", async () => {
  const { fonts } = fontBackend();
  const fetch = mock(async () => new Response(bytes()));
  const reads = mock(() => ({
    images: [],
    fonts: [],
    fontFiles: ["https://fonts.test/a.woff2", "https://fonts.test/b.woff2"],
  }));

  await prepareSource(fonts, textNode("a"), {}, { images: { fetch } }, reads);

  expect(fetch).toHaveBeenCalledTimes(2);
  expect(reads).toHaveBeenCalledTimes(2);
});

test("a listed subset without the glyph its unicodeRange claims loads the next family", async () => {
  const { fonts, held } = fontBackend();
  const subset = (name: string) => ({
    name,
    unicodeRange: [[0x100, 0x24f]] as [number, number][],
    data: mock(bytes),
  });
  const sans = subset("Sans");
  const serif = subset("Serif");
  // Sans claims Ĕ but has no glyph for it, which only loading it shows.
  const reads = mock(({ fonts: listed = [] }: { fonts?: ListedFont[] }) => ({
    images: [],
    fonts: listed[0] && held.has(listed[0].key) ? [0, 1] : [0],
  }));
  const call = mock((_source: unknown, _options: { fontFamilies?: string[] }) => undefined);

  await renderPrepared(
    fonts,
    await readSource(fonts, textNode("Ĕ"), {}, { fonts: [sans, serif] }, reads),
    {},
    call,
  );

  expect(sans.data).toHaveBeenCalledTimes(1);
  expect(serif.data).toHaveBeenCalledTimes(1);
  expect(reads).toHaveBeenCalledTimes(3);
  expect(call.mock.calls[0]?.[1].fontFamilies).toEqual(["Sans", "Serif"]);
});

test("a render loads listed subsets but leaves @font-face files to prepare", async () => {
  const { fonts } = fontBackend();
  const fetch = spyOn(globalThis, "fetch");
  const sans = { name: "Sans", unicodeRange: [[0x41, 0x5a]] as [number, number][], data: bytes };
  const reads = mock(() => ({
    images: [],
    fonts: [0],
    fontFiles: ["https://fonts.test/a.woff2"],
  }));

  await readSource(fonts, textNode("A"), {}, { fonts: [sans] }, reads);

  expect(reads).toHaveBeenCalledTimes(2);
  expect(fetch).not.toHaveBeenCalled();
  fetch.mockRestore();
});

describe("fonts with cache none", () => {
  const latin: [number, number][] = [[0x20, 0x7e]];
  const font = (name: string, cache?: "auto" | "none") => ({
    name,
    unicodeRange: latin,
    data: () => bytes(),
    cache,
  });

  test("are dropped once the render that loaded them settles", async () => {
    const { held, backend, fonts } = fontBackend();
    const once = font("Noto", "none");

    await render(fonts, { fonts: [once] }, textNode("a"));

    expect(backend.dropFonts).toHaveBeenCalledTimes(1);
    expect(held.size).toBe(0);

    await render(fonts, { fonts: [once] }, textNode("a"));

    expect(backend.cacheFont).toHaveBeenCalledTimes(2);
  });

  test("a subset a read loaded but the render left out goes too", async () => {
    const { held, fonts } = fontBackend();
    // The first read reaches Sans, which lacks the glyph its range claims, so later reads reach Serif.
    const reads = mock(({ fonts: listed = [] }: { fonts?: ListedFont[] }) => ({
      images: [],
      fonts: listed[0] && held.has(listed[0].key) ? [1] : [0],
    }));

    await renderPrepared(
      fonts,
      await readSource(
        fonts,
        textNode("a"),
        {},
        { fonts: [font("Sans", "none"), font("Serif", "none")] },
        reads,
      ),
      {},
      () => undefined,
    );

    expect(reads).toHaveBeenCalledTimes(3);
    expect(held.size).toBe(0);
  });

  test("a googleFonts text subset goes under auto, and a range subset stays", async () => {
    const css = (family: string) =>
      `/* latin */ @font-face { font-family: '${family}'; font-weight: 400; src: url(https://fonts.test/${family}.woff2) format('woff2'); unicode-range: U+0000-00FF; }`;
    const fetch = mock(async (url: string) => {
      const requested = new URL(url);

      return new Response(
        requested.pathname === "/css2"
          ? css(requested.searchParams.get("text") ? "Title" : "Body")
          : bytes(),
      );
    });
    const { held, fonts } = fontBackend();
    const [title] = await googleFonts({ families: ["Title"], text: "a", fetch });
    const [body] = await googleFonts({ families: ["Body"], fetch });

    expect(title?.cache).toBe("none");
    expect(body?.cache).toBeUndefined();

    await render(fonts, { fonts: [title, body].flatMap((font) => font ?? []) }, textNode("a"));

    expect([...held.keys()]).toEqual([expect.stringMatching(/^Body /)]);
  });

  test("use a font the renderer holds without dropping it", async () => {
    const { held, backend, fonts } = fontBackend();
    const kept = font("Inter");

    await render(fonts, { fonts: [kept] }, textNode("a"));
    await render(fonts, { fonts: [font("Inter", "none")] }, textNode("a"));

    expect(backend.cacheFont).toHaveBeenCalledTimes(1);
    expect(backend.dropFonts).not.toHaveBeenCalled();
    expect(held.size).toBe(1);
  });

  test("stay while another render leases them, and go with the last one", async () => {
    const { held, backend, fonts } = fontBackend();
    const once = font("Noto", "none");
    const lease = backend.leaseFonts();

    await render(fonts, { fonts: [once] }, textNode("a"));

    expect(held.size).toBe(1);

    backend.releaseFonts(lease);
    await render(fonts, { fonts: [once] }, textNode("a"));

    expect(backend.cacheFont).toHaveBeenCalledTimes(1);
    expect(held.size).toBe(0);
  });

  test("are kept once a render without the policy uses them", async () => {
    const { held, fonts } = fontBackend();
    const kept = font("Inter");
    const lease = fonts.leased(() =>
      render(fonts, { fonts: [font("Inter", "none")] }, textNode("a")),
    );

    await render(fonts, { fonts: [kept] }, textNode("a"));
    await lease;
    await render(fonts, { fonts: [font("Inter", "none")] }, textNode("a"));

    expect(held.size).toBe(1);
  });

  test("go with the last render to settle, though it lists other fonts", async () => {
    const { held, fonts } = fontBackend();
    const loading = Promise.withResolvers<void>();
    const later = render(
      fonts,
      { fonts: [{ ...font("Inter", "none"), data: () => loading.promise.then(bytes) }] },
      textNode("a"),
    );

    await render(fonts, { fonts: [font("Noto", "none")] }, textNode("a"));

    expect(held.size).toBe(1);

    loading.resolve();
    await later;

    expect(held.size).toBe(0);
  });

  test("are dropped when prepare is aborted after loading them", async () => {
    const { held, fonts } = fontBackend();
    const controller = new AbortController();
    const aborting = {
      ...font("Noto", "none"),
      data: () => {
        controller.abort(new Error("cancelled"));

        return bytes();
      },
    };
    const prepared = prepareSource(
      fonts,
      textNode("a"),
      {},
      { fonts: [aborting], signal: controller.signal },
      ({ fonts: listed }) => ({ images: [], fonts: fontsFor("a", listed) }),
    );

    await expect(prepared).rejects.toThrow("cancelled");
    expect(held.size).toBe(0);
  });

  test("are dropped when they finish loading after their render failed", async () => {
    const { held, fonts } = fontBackend();
    const loading = Promise.withResolvers<void>();
    const failed = render(
      fonts,
      {
        fonts: [
          { ...font("Noto", "none"), data: () => Promise.reject(new Error("unreachable")) },
          { ...font("Inter", "none"), data: () => loading.promise.then(bytes) },
        ],
      },
      textNode("a"),
    );

    await expect(failed).rejects.toThrow("unreachable");
    loading.resolve();
    await Bun.sleep(0);

    expect(held.size).toBe(0);
  });
});

describe("the download store", () => {
  const url = "https://images.test/a.png";
  const read = () => ({ images: [url], fonts: [] });

  test("serves an image a later render asks for again", async () => {
    const fetch = mock(async () => new Response(bytes()));
    const { fonts } = fontBackend();

    answerFetch(fetch);
    await prepareSource(fonts, textNode("a"), {}, {}, read);
    await prepareSource(fonts, textNode("a"), {}, {}, read);

    expect(fetch).toHaveBeenCalledTimes(1);
  });

  test("keeps nothing a caller's own fetch downloads", async () => {
    const fetch = mock(async () => new Response(bytes()));
    const { fonts } = fontBackend();

    await prepareSource(fonts, textNode("a"), {}, { images: { fetch } }, read);
    await prepareSource(fonts, textNode("a"), {}, { images: { fetch } }, read);

    expect(fetch).toHaveBeenCalledTimes(2);
  });
});

describe("fonts listed as URLs", () => {
  const url = "https://fonts.test/listed.woff2";
  const reads = () => ({ images: [], fonts: [] });
  const prepare = (
    fonts: ReturnType<typeof fontBackend>["fonts"],
    images: NonNullable<PrepareExtras["images"]>,
  ) => prepareSource(fonts, textNode("a"), {}, { fonts: [url], images }, reads);

  test("download with the render's fetch", async () => {
    const global = mock(async () => new Response(bytes()));
    const fetch = mock(async (_input: string | URL | Request) => new Response(bytes()));
    const { fonts, held } = fontBackend();

    answerFetch(global);
    await prepare(fonts, { fetch });

    expect(fetch.mock.calls.map(([input]) => String(input))).toEqual([url]);
    expect(global).not.toHaveBeenCalled();
    expect(held.has(url)).toBe(true);
  });

  test("are refused by the render's allowUrl", async () => {
    const global = mock(async () => new Response(bytes()));
    const { fonts } = fontBackend();

    answerFetch(global);

    await expect(prepare(fonts, { allowUrl: () => false })).rejects.toThrow(
      `URL blocked by allowUrl policy: ${url}`,
    );
    expect(global).not.toHaveBeenCalled();
  });
});

describe("optional fonts", () => {
  const font = (name: string) => ({ name, data: () => bytes() });
  const reads = () => ({ images: [], fonts: [] });
  const broken = (name: string) => ({
    name,
    optional: true,
    data: mock(() => Promise.reject(new Error(`${name} is unreachable`))),
  });

  test("leave a render that goes on without them", async () => {
    const { fonts } = fontBackend();
    const missing = broken("Missing");
    const call = mock((_source: unknown, _options: object) => undefined);

    await renderPrepared(
      fonts,
      await readSource(fonts, textNode("a"), {}, { fonts: [font("Inter"), missing] }, reads),
      {},
      call,
    );

    expect(call.mock.calls[0]?.[1]).toEqual({
      fontFamilies: ["Inter"],
      fontScope: {
        listed: [expect.stringMatching(/^Inter/), expect.stringMatching(/^Missing/)],
        failed: [expect.stringMatching(/^Missing/)],
      },
      images: [],
    });
  });

  test("that fail during a default render without prepare print a warning", async () => {
    const { fonts } = fontBackend();
    const warn = spyOn(console, "warn").mockImplementation(() => {});

    await renderPrepared(
      fonts,
      await readSource(fonts, textNode("a"), {}, { fonts: [broken("DefaultPath")] }, reads),
      {},
      () => undefined,
    );

    expect(warn.mock.calls.map(([message]) => String(message))).toEqual([
      expect.stringContaining("Failed to load the font"),
    ]);
  });

  test("that fail with a cause that has no text form still raise a warning", async () => {
    const { fonts } = fontBackend();
    const cause: unknown = Object.create(null);
    const warnings = printed();
    const opaque = { name: "Opaque", optional: true, data: () => Promise.reject(cause) };

    await renderPrepared(
      fonts,
      await readSource(fonts, textNode("a"), {}, { fonts: [opaque] }, reads),
      {},
      () => undefined,
    );

    expect(warnings()).toEqual([expect.stringContaining("a value that has no text form")]);
  });

  test("that a needs pass reaches are not loaded again once they failed", async () => {
    const { fonts } = fontBackend();
    const latin: [number, number][] = [[0x20, 0x7e]];
    const missing = { ...broken("Missing"), unicodeRange: latin };
    const call = mock((_source: unknown, _options: object) => undefined);
    const listedReads = ({ fonts: listed }: { fonts?: ListedFont[] }) => ({
      images: [],
      fonts: fontsFor("a", listed),
    });

    await renderPrepared(
      fonts,
      await prepareSource(fonts, textNode("a"), {}, { fonts: [missing] }, listedReads),
      {},
      call,
    );

    expect(missing.data).toHaveBeenCalledTimes(1);
    expect(call.mock.calls[0]?.[1]).toMatchObject({ fontFamilies: [], images: [] });
  });

  test("that fail leave their characters to the next listed family", async () => {
    const { fonts } = fontBackend();
    const latin: [number, number][] = [[0x20, 0x7e]];
    const missing = { ...broken("Missing"), unicodeRange: latin };
    const inter = { name: "Inter", unicodeRange: latin, data: mock(bytes) };
    const call = mock((_source: unknown, _options: object) => undefined);
    // As the needs pass does, the first named family that claims a character serves it.
    const firstReads = ({ fonts: listed = [] }: { fonts?: ListedFont[] }) => ({
      images: [],
      fonts: fontsFor("a", listed)
        .filter((id) => listed[id]?.name !== undefined)
        .slice(0, 1),
    });

    await renderPrepared(
      fonts,
      await prepareSource(fonts, textNode("a"), {}, { fonts: [missing, inter] }, firstReads),
      {},
      call,
    );

    expect(inter.data).toHaveBeenCalledTimes(1);
    expect(call.mock.calls[0]?.[1]).toMatchObject({ fontFamilies: ["Inter"], images: [] });
  });

  test("that fail during a render load again in the next one", async () => {
    const { fonts, held } = fontBackend();
    const data = mock(async () => bytes());
    const flaky = { name: "Flaky", optional: true, data };
    const prepared = await prepareSource(fonts, textNode("a"), {}, { fonts: [flaky] }, reads);

    data.mockImplementation(() => Promise.reject(new Error("gone")));
    held.clear();
    await renderPrepared(fonts, prepared, {}, () => undefined);
    await renderPrepared(fonts, prepared, {}, () => undefined);

    expect(data).toHaveBeenCalledTimes(3);
  });

  test("refused by allowUrl leave the render without them", async () => {
    const { fonts, held } = fontBackend();
    const url = "https://fonts.test/refused.woff2";
    const refused = { ...fontFromUrl(url, { allowUrl: () => false }), optional: true };

    await prepareSource(fonts, textNode("a"), {}, { fonts: [refused] }, reads);

    expect(held.size).toBe(0);
  });

  test("without optional still reject the render", async () => {
    const { fonts } = fontBackend();
    const { optional: _, ...required } = broken("Required");

    await expect(render(fonts, { fonts: [required] }, textNode("a"))).rejects.toThrow(
      "Required is unreachable",
    );
  });
});

describe("the warnings of a prepare", () => {
  const missing = (characters: string[]) => ({
    images: [],
    fonts: [],
    missingCharacters: characters,
    fallbacks: characters.map((grapheme): Fallback => ({ type: "text", grapheme })),
    unresolvedFamilies: ["Absent"],
  });

  test("holds what the last read found no font for", async () => {
    const { fonts } = fontBackend();
    const warnings = printed();

    await rendered(
      fonts,
      await prepareSource(fonts, textNode("中"), {}, {}, () => missing(["中"])),
    );

    expect(warnings()).toEqual([
      'takumi: No font draws "中". Add a font that covers it to `fonts`, or return one from `loadFallbacks`.',
      'takumi: No font provides the family "Absent". Add a font named "Absent" to `fonts`, or correct the name.',
    ]);
  });

  test("reads again once the fonts the render lists are loaded", async () => {
    const { fonts, held } = fontBackend();
    const reads = mock((_request: object) => missing(held.size > 0 ? [] : ["中"]));
    const warnings = printed();

    await prepareSource(
      fonts,
      textNode("中"),
      {},
      { fonts: [{ name: "CJK", data: bytes }] },
      reads,
    );

    expect(missingOf(warnings())).toEqual([]);
    expect(reads.mock.calls.at(-1)).toEqual([
      { images: [], fontFamilies: ["CJK"], fontScope: { listed: ["CJK::::"] } },
    ]);
  });

  test("names the images left out and the @font-face files that failed", async () => {
    const { fonts } = fontBackend();
    const fetch = mock(async () => new Response(null, { status: 404 }));
    const warnings = printed();

    await rendered(
      fonts,
      await prepareSource(fonts, textNode("a"), {}, { images: { fetch } }, () => ({
        images: ["https://images.test/a.png"],
        fonts: [],
        fontFiles: ["face.woff2"],
      })),
    );

    expect(warnings()).toEqual([
      expect.stringContaining("takumi: Failed to load the font face.woff2: "),
      expect.stringContaining("takumi: Failed to load the image https://images.test/a.png: "),
    ]);
  });

  test("rejects an image allowUrl refuses, as satori does", async () => {
    const { fonts } = fontBackend();
    const fetch = mock(async () => new Response(bytes()));

    await expect(
      prepareSource(fonts, textNode("a"), {}, { images: { fetch, allowUrl: () => false } }, () => ({
        images: ["https://images.test/a.png"],
        fonts: [],
        fontFiles: [],
      })),
    ).rejects.toThrow("URL blocked by allowUrl policy: https://images.test/a.png");
    expect(fetch).not.toHaveBeenCalled();
  });

  test("finds missing characters in the images it downloaded", async () => {
    const { fonts } = fontBackend();
    const fetch = mock(async () => new Response(bytes()));
    // Text inside an SVG image is read only once the image is in the request.
    const reads = mock(({ images = [] }: { images?: unknown[] }) => ({
      ...missing(images.length > 0 ? ["中"] : []),
      images: ["https://images.test/text.svg"],
    }));
    const loadFallbacks = mock((_fallbacks: Fallback[]) => undefined);

    await prepareSource(fonts, textNode("a"), {}, { images: { fetch }, loadFallbacks }, reads);

    expect(loadFallbacks.mock.calls).toEqual([[[{ type: "text", grapheme: "中" }]]]);
  });

  test("loads the @font-face files that text in a downloaded image names", async () => {
    const { fonts } = fontBackend();
    const face = "https://fonts.test/svg-face.woff2";
    const fetch = mock(async (_input: string | URL | Request) => new Response(bytes()));
    const reads = mock(({ images = [] }: { images?: unknown[] }) => ({
      ...missing([]),
      images: ["https://images.test/text.svg"],
      fontFiles: images.length > 0 ? [face] : [],
    }));

    await prepareSource(fonts, textNode("a"), {}, { images: { fetch } }, reads);

    expect(fetch.mock.calls.map(([input]) => String(input))).toContain(face);
  });

  test("loadFallbacks loads a font under the key of one that failed", async () => {
    const { fonts, held } = fontBackend();
    const reads = mock(() => missing(held.has("cjk") ? [] : ["中"]));
    const replacement = { key: "cjk", name: "CJK", data: mock(bytes) };
    const failing = {
      key: "cjk",
      name: "CJK",
      optional: true,
      data: () => Promise.reject(new Error("down")),
    };
    const warnings = printed();

    await prepareSource(
      fonts,
      textNode("中"),
      {},
      { fonts: [failing], loadFallbacks: () => [{ type: "font", font: replacement }] },
      reads,
    );

    expect(replacement.data).toHaveBeenCalled();
    expect(missingOf(warnings())).toEqual([]);
  });

  test("loadFallbacks fonts join the registered chain when the render names no fonts", async () => {
    const { fonts, held } = fontBackend();
    const reads = mock(() => missing(held.has("cjk") ? [] : ["中"]));
    const call = mock(
      (_source: unknown, _options: { fontFamilies?: string[]; fontScope: FontScope }) => undefined,
    );
    const prepared = await prepareSource(
      fonts,
      textNode("中"),
      {},
      { loadFallbacks: () => [{ type: "font", font: { key: "cjk", name: "CJK", data: bytes } }] },
      reads,
    );

    await renderPrepared(fonts, prepared, {}, call);

    expect(held.has("cjk")).toBe(true);
    expect(call.mock.calls[0]?.[1].fontFamilies).toBeUndefined();
    expect(call.mock.calls[0]?.[1].fontScope.listed).toEqual(["cjk"]);
  });

  test("loadFallbacks adds its fonts to the render and reads once more", async () => {
    const { fonts, held } = fontBackend();
    const reads = mock(() => missing(held.has("cjk") ? [] : ["中"]));
    const loadFallbacks = mock((_fallbacks: Fallback[]): FallbackAsset[] => [
      { type: "font", font: { key: "cjk", name: "CJK", data: bytes } },
    ]);
    const call = mock((_source: unknown, _options: { fontFamilies?: string[] }) => undefined);
    const warnings = printed();
    const prepared = await prepareSource(
      fonts,
      textNode("中"),
      {},
      { fonts: [{ name: "Latin", data: bytes }], fontFamilies: ["Latin"], loadFallbacks },
      reads,
    );

    await renderPrepared(fonts, prepared, {}, call);

    expect(loadFallbacks.mock.calls).toEqual([[[{ type: "text", grapheme: "中" }]]]);
    expect(missingOf(warnings())).toEqual([]);
    expect(reads).toHaveBeenCalledTimes(3);
    expect(call.mock.calls[0]?.[1].fontFamilies).toEqual(["Latin", "CJK"]);
  });
});

describe("a render's warnings", () => {
  const image = "https://images.test/a.png";
  const failing = mock(async () => new Response(null, { status: 404 }));
  /** Reads `characters` as drawn by no font, and an image and a `@font-face` file the fetch fails. */
  const reads = (characters: string[]) => () => ({
    images: [image],
    fonts: [],
    fontFiles: ["face.woff2"],
    missingCharacters: characters,
    unresolvedFamilies: ["Absent"],
  });
  const prepare = async (characters: string[]) => {
    const { fonts } = fontBackend();

    await rendered(
      fonts,
      await prepareSource(
        fonts,
        textNode("a"),
        {},
        { images: { fetch: failing } },
        reads(characters),
      ),
    );
  };

  test("print one for each thing the render could not draw", async () => {
    const warnings = printed();

    await prepare(["中", "文"]);

    expect(warnings()).toEqual([
      expect.stringContaining("takumi: Failed to load the font face.woff2: "),
      'takumi: No font draws "中文". Add a font that covers them to `fonts`, or return one from `loadFallbacks`.',
      'takumi: No font provides the family "Absent". Add a font named "Absent" to `fonts`, or correct the name.',
      expect.stringContaining(`takumi: Failed to load the image ${image}: `),
    ]);
  });

  test("print again on each render", async () => {
    const warnings = printed();
    const message =
      'takumi: No font draws "鬱". Add a font that covers it to `fonts`, or return one from `loadFallbacks`.';

    for (let render = 0; render < 2; render++) {
      const { fonts } = fontBackend();

      await rendered(
        fonts,
        await prepareSource(fonts, textNode("鬱"), {}, {}, () => ({
          images: [],
          fonts: [],
          missingCharacters: ["鬱"],
        })),
      );
    }

    expect(warnings()).toEqual([message, message]);
  });
});

test("prints the warnings the read and the render gave, once", async () => {
  const { fonts } = fontBackend();
  const warnings = printed();
  const prepared = await reported.prepareSource(fonts, textNode("a"), {}, {}, () => ({
    output: { images: [], fonts: [] },
    warnings: [
      { code: "unsupported-css", message: "read" },
      { code: "unresolved-font-family", message: "family" },
    ],
  }));
  const render = () => ({
    output: "png",
    warnings: [{ code: "image-decode-failed", message: "render" }],
  });

  await reported.renderPrepared(fonts, prepared, {}, render);
  await reported.renderPrepared(fonts, prepared, {}, render);

  expect(warnings()).toEqual(["takumi: read", "takumi: render", "takumi: render"]);
});

test("prints a warning the read gave once when the render reads the source again", async () => {
  const { fonts } = fontBackend();
  const warnings = printed();
  const twice = [
    { code: "invalid-css", message: "same" },
    { code: "invalid-css", message: "same" },
  ];
  const prepared = await reported.prepareSource(fonts, textNode("a"), {}, {}, () => ({
    output: { images: [], fonts: [] },
    warnings: twice,
  }));

  await reported.renderPrepared(fonts, prepared, {}, () => ({
    output: "png",
    warnings: [...twice, { code: "image-decode-failed", message: "render" }],
  }));

  expect(warnings()).toEqual(["takumi: same", "takumi: same", "takumi: render"]);
});

test("prints the warnings of a source read more than once a single time", async () => {
  const { fonts } = fontBackend();
  const warnings = printed();
  const fetch = mock(async (input: string | URL | Request) =>
    String(input).endsWith("missing.woff2")
      ? new Response(null, { status: 404 })
      : new Response(bytes()),
  );
  const reads = mock(({ fontScope: { failed = [] } }: { fontScope: FontScope }) => ({
    output: {
      images: [],
      fonts: [],
      fontFiles: failed.includes("https://fonts.test/missing.woff2")
        ? ["https://fonts.test/face.woff2"]
        : ["https://fonts.test/missing.woff2"],
    },
    warnings: [{ code: "invalid-css", message: "read" }],
  }));
  const prepared = await reported.prepareSource(
    fonts,
    textNode("a"),
    {},
    { images: { fetch } },
    reads,
  );

  await reported.renderPrepared(fonts, prepared, {}, () => ({ output: "png", warnings: [] }));

  expect(reads.mock.calls.length).toBeGreaterThan(1);
  expect(warnings().filter((message) => message === "takumi: read")).toHaveLength(1);
});

test("keeps a warning an earlier read gave that a later read leaves out", async () => {
  const { fonts } = fontBackend();
  const warnings = printed();
  const fetch = mock(async (input: string | URL | Request) =>
    String(input).endsWith("missing.woff2")
      ? new Response(null, { status: 404 })
      : new Response(bytes()),
  );
  const reads = mock(({ fontScope: { failed = [] } }: { fontScope: FontScope }) => {
    const reread = failed.includes("https://fonts.test/missing.woff2");

    return {
      output: {
        images: [],
        fonts: [],
        fontFiles: reread
          ? ["https://fonts.test/face.woff2"]
          : ["https://fonts.test/missing.woff2"],
      },
      warnings: reread ? [] : [{ code: "invalid-css", message: "first read only" }],
    };
  });
  const prepared = await reported.prepareSource(
    fonts,
    textNode("a"),
    {},
    { images: { fetch } },
    reads,
  );

  await reported.renderPrepared(fonts, prepared, {}, () => ({ output: "png", warnings: [] }));

  expect(reads.mock.calls.length).toBeGreaterThan(1);
  expect(warnings()).toContain("takumi: first read only");
});

test("prints the warnings loading the fonts gave when the render rejects", async () => {
  const { fonts } = fontBackend();
  const warnings = printed();
  const failing = { name: "Flaky", optional: true, data: () => Promise.reject(new Error("gone")) };
  const prepared = await reported.readSource(
    fonts,
    textNode("a"),
    {},
    { fonts: [failing] },
    () => ({
      output: { images: [], fonts: [] },
      warnings: [],
    }),
  );

  await expect(
    reported.renderPrepared(fonts, prepared, {}, () => {
      throw new Error("render failed");
    }),
  ).rejects.toThrow("render failed");
  expect(warnings()).toEqual([expect.stringContaining("takumi: Failed to load the font Flaky")]);
});

test("prints the warning of an optional font when a required one rejects the render", async () => {
  const { fonts } = fontBackend();
  const warnings = printed();
  const optional = { name: "Flaky", optional: true, data: () => Promise.reject(new Error("gone")) };
  const required = { name: "Needed", data: () => Promise.reject(new Error("missing")) };
  const prepared = await reported.readSource(
    fonts,
    textNode("a"),
    {},
    { fonts: [optional, required] },
    () => ({ output: { images: [], fonts: [] }, warnings: [] }),
  );

  await expect(
    reported.renderPrepared(fonts, prepared, {}, () => ({ output: "png", warnings: [] })),
  ).rejects.toThrow("missing");
  expect(warnings()).toEqual([expect.stringContaining("takumi: Failed to load the font Flaky")]);
});

test("prints the warning of an optional font that fails after a required one rejects", async () => {
  const { fonts } = fontBackend();
  const warnings = printed();
  const optional = {
    name: "Late",
    optional: true,
    data: () => new Promise<never>((_, reject) => setTimeout(() => reject(new Error("late")), 5)),
  };
  const required = { name: "Needed", data: () => Promise.reject(new Error("missing")) };
  const prepared = await reported.readSource(
    fonts,
    textNode("a"),
    {},
    { fonts: [optional, required] },
    () => ({ output: { images: [], fonts: [] }, warnings: [] }),
  );

  await expect(
    reported.renderPrepared(fonts, prepared, {}, () => ({ output: "png", warnings: [] })),
  ).rejects.toThrow("missing");
  expect(warnings()).toEqual([expect.stringContaining("takumi: Failed to load the font Late")]);
});
