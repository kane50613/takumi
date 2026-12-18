import { afterEach, describe, expect, mock, test } from "bun:test";
import { fontFromUrl, googleFonts } from "../../src/fonts";
import {
  cjkData,
  lazyFont,
  line,
  lineOptions,
  monoData,
  printed,
  type ResourceRenderer,
  sansData,
  tinyPng,
} from "./fixtures";

/** The `cache` mode a render forgets its font under once it settles. */
const none: "none" = "none";

const latin: [number, number][] = [[0x41, 0x5a]];
const failure = (name: string) =>
  expect.stringContaining(`takumi: Failed to load the font ${name}`);

/** Runs the font and image loading suites against a binding's `Renderer`. */
export function testFontLoading(Renderer: ResourceRenderer): void {
  afterEach(() => mock.restore());

  testAbort(Renderer);
  testSubsets(Renderer);
  testFontFace(Renderer);
  testTransientFonts(Renderer);
  testOptionalFonts(Renderer);
}

function testAbort(Renderer: ResourceRenderer) {
  const scenes = [{ node: line("A"), durationMs: 100 }];
  const entryPoints = {
    render: (renderer: InstanceType<ResourceRenderer>, extras: object) =>
      renderer.render(line("A"), { ...lineOptions, ...extras }),
    renderSvg: (renderer: InstanceType<ResourceRenderer>, extras: object) =>
      renderer.renderSvg(line("A"), { ...lineOptions, ...extras }),
    measure: (renderer: InstanceType<ResourceRenderer>, extras: object) =>
      renderer.measure(line("A"), { ...lineOptions, ...extras }),
    renderAnimation: (renderer: InstanceType<ResourceRenderer>, extras: object) =>
      renderer.renderAnimation({ ...lineOptions, fps: 10, scenes, ...extras }),
  };

  describe("a render's signal", () => {
    for (const [name, run] of Object.entries(entryPoints)) {
      test(`${name} rejects before it loads anything when already aborted`, async () => {
        const font = lazyFont("Fam", sansData, latin);
        const fetch = mock(async (_url: string) => new Response(await tinyPng(Renderer)));

        await expect(
          run(new Renderer(), {
            fonts: [font],
            images: { fetch },
            signal: AbortSignal.abort(),
          }),
        ).rejects.toThrow();
        expect(font.data).not.toHaveBeenCalled();
        expect(fetch).not.toHaveBeenCalled();
      });
    }

    test("aborted while a font loads rejects the render", async () => {
      const controller = new AbortController();
      const font = {
        name: "Fam",
        data: () => {
          controller.abort();

          return sansData;
        },
      };

      await expect(
        new Renderer().render(line("A", "Fam"), {
          ...lineOptions,
          fonts: [font],
          signal: controller.signal,
        }),
      ).rejects.toThrow();
    });
  });
}

function testSubsets(Renderer: ResourceRenderer) {
  describe("listed font subsets", () => {
    test("fonts accepts a promise of the list", async () => {
      const font = lazyFont("Fam", sansData, latin);

      await new Renderer().render(line("A", "Fam"), {
        ...lineOptions,
        fonts: Promise.resolve([font]),
      });

      expect(font.data).toHaveBeenCalledTimes(1);
    });

    test("the characters the source draws pick which subsets load", async () => {
      const han = lazyFont("Fam", cjkData, [[0x4e00, 0x4e00]]);

      await new Renderer().render(line("0", "Fam"), { ...lineOptions, fonts: [han] });

      expect(han.data).not.toHaveBeenCalled();
    });

    const methods: ("render" | "renderSvg" | "measure")[] = ["render", "renderSvg", "measure"];

    for (const method of methods) {
      test(`${method} loads the subsets its text reaches and no others`, async () => {
        const reached = lazyFont("Fam", sansData, latin);
        const unreached = lazyFont("Fam", sansData, [[0x4e00, 0x4e00]]);

        await new Renderer()[method](line("A", "Fam"), {
          ...lineOptions,
          fonts: [reached, unreached],
        });

        expect(reached.data).toHaveBeenCalledTimes(1);
        expect(unreached.data).not.toHaveBeenCalled();
      });
    }

    test("renderAnimation loads the subsets every scene's text reaches", async () => {
      const fontA = lazyFont("A", sansData, [[0x41, 0x41]]);
      const fontB = lazyFont("B", sansData, [[0x42, 0x42]]);
      const unreached = lazyFont("C", sansData, [[0x43, 0x43]]);

      await new Renderer().renderAnimation({
        ...lineOptions,
        fps: 10,
        scenes: [
          { node: line("A", "A"), durationMs: 100 },
          { node: line("B", "B"), durationMs: 100 },
        ],
        fonts: [fontA, fontB, unreached],
      });

      expect(fontA.data).toHaveBeenCalledTimes(1);
      expect(fontB.data).toHaveBeenCalledTimes(1);
      expect(unreached.data).not.toHaveBeenCalled();
    });

    test("a subset whose range claims a character without drawing it loads the next family", async () => {
      const han: [number, number][] = [[0x4e00, 0x9fff]];
      const sans = lazyFont("Sans", sansData, han);
      const serif = lazyFont("Serif", cjkData, han);

      await new Renderer().render(line("中", "Sans, Serif"), {
        ...lineOptions,
        fonts: [sans, serif],
      });

      expect(sans.data).toHaveBeenCalledTimes(1);
      expect(serif.data).toHaveBeenCalledTimes(1);
    });
  });
}

function testFontFace(Renderer: ResourceRenderer) {
  const missing = "https://fonts.test/missing.woff2";
  const face = "https://fonts.test/face.woff2";
  const page = (css: string) => `<style>${css} p { font-family: Face }</style><p>a</p>`;

  describe("@font-face files", () => {
    test("a render loads each reached file, and a failed one moves its rule on to the next src", async () => {
      const fetch = mock(async (url: string) =>
        url === missing ? new Response(null, { status: 404 }) : new Response(sansData),
      );
      const renderer = new Renderer();
      const html = page(`@font-face { font-family: Face; src: url(${missing}), url(${face}) }`);

      await renderer.render(html, { ...lineOptions, images: { fetch } });

      expect(fetch.mock.calls.map(([url]) => url).sort()).toEqual([face, missing]);
    });

    test("a render loads each file once even when the cache holds nothing", async () => {
      const fetch = mock(async (_url: string) => new Response(sansData));
      const html = `<style>
        @font-face { font-family: One; src: url(https://fonts.test/a.woff2) }
        @font-face { font-family: Two; src: url(https://fonts.test/b.woff2) }
      </style><p style="font-family: One">a</p><p style="font-family: Two">b</p>`;

      await new Renderer({ cache: { fonts: "none" } }).render(html, {
        ...lineOptions,
        images: { fetch },
      });

      expect(fetch.mock.calls.map(([url]) => url).sort()).toEqual([
        "https://fonts.test/a.woff2",
        "https://fonts.test/b.woff2",
      ]);
    });

    test("a fetched SVG image's text names the files its fonts need", async () => {
      const svgFace = "https://fonts.test/svg-face.woff2";
      const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><style>@font-face { font-family: SvgFace; src: url(${svgFace}) }</style><text y="15" style="font-family: SvgFace">a</text></svg>`;
      const fetch = mock(async (url: string) =>
        url.endsWith(".svg") ? new Response(svg) : new Response(sansData),
      );

      await new Renderer().render(
        '<img src="https://images.test/text.svg" width="20" height="20">',
        { ...lineOptions, images: { fetch } },
      );

      expect(fetch.mock.calls.map(([url]) => url)).toContain(svgFace);
    });
  });
}

function testTransientFonts(Renderer: ResourceRenderer) {
  const transient = (name: string, data: ArrayBuffer = sansData) => ({
    ...lazyFont(name, data),
    cache: none,
  });
  const stale = () => ({ ...lineOptions });

  describe("fonts with cache none", () => {
    test("are dropped once the render that loaded them settles", async () => {
      const renderer = new Renderer();
      const once = transient("Noto");

      await renderer.render(line("a", "Noto"), { ...stale(), fonts: [once] });

      expect(renderer.cacheStats().fonts.current).toBe(0);

      await renderer.render(line("a", "Noto"), { ...stale(), fonts: [once] });

      expect(once.data).toHaveBeenCalledTimes(2);
    });

    test("a subset a render loaded but its text did not need goes too", async () => {
      const han: [number, number][] = [[0x4e00, 0x9fff]];
      const sans = { ...lazyFont("Sans", sansData, han), cache: none };
      const serif = { ...lazyFont("Serif", cjkData, han), cache: none };
      const renderer = new Renderer();

      await renderer.render(line("中", "Sans, Serif"), { ...stale(), fonts: [sans, serif] });

      expect(sans.data).toHaveBeenCalledTimes(1);
      expect(serif.data).toHaveBeenCalledTimes(1);
      expect(renderer.cacheStats().fonts.current).toBe(0);
    });

    test("a googleFonts text subset goes under auto, and a range subset stays", async () => {
      const css = (family: string) =>
        `/* latin */ @font-face { font-family: '${family}'; font-weight: 400; src: url(https://fonts.test/${family}.woff2) format('woff2'); unicode-range: U+0000-00FF; }`;
      const fetch = mock(async (url: string) => {
        const requested = new URL(url);

        if (requested.pathname !== "/css2") {
          return new Response(url.endsWith("Title.woff2") ? sansData : monoData);
        }

        return new Response(css(requested.searchParams.get("text") ? "Title" : "Body"));
      });
      const [title] = await googleFonts({ families: ["Title"], text: "a", fetch });
      const [body] = await googleFonts({ families: ["Body"], fetch });
      const node = {
        tagName: "div",
        style: "width: 128px; height: 64px; font-size: 24px",
        children: [
          { tagName: "span", style: "font-family: Title", children: "a" },
          { tagName: "span", style: "font-family: Body", children: "b" },
        ],
      };
      const renderer = new Renderer();

      expect(title?.cache).toBe("none");
      expect(body?.cache).toBeUndefined();

      const fonts = [title, body].flatMap((font) => font ?? []);
      const bodyOnly = new Renderer();

      await bodyOnly.render(line("b", "Body"), { ...lineOptions, fonts: [body ?? ""] });
      await renderer.render(node, { ...lineOptions, fonts });

      const first = renderer.cacheStats().fonts;

      await renderer.render(node, { ...lineOptions, fonts });

      const second = renderer.cacheStats().fonts;

      expect(first.current).toBe(bodyOnly.cacheStats().fonts.current);
      expect(second.hits - first.hits).toBe(1);
      expect(second.misses - first.misses).toBe(1);
    });

    test("use a font the renderer holds without dropping it", async () => {
      const renderer = new Renderer();
      const kept = lazyFont("Inter", sansData);
      const dropping = { ...lazyFont("Inter", sansData), cache: none };

      await renderer.render(line("a", "Inter"), { ...stale(), fonts: [kept] });

      const held = renderer.cacheStats().fonts.current;

      await renderer.render(line("a", "Inter"), { ...stale(), fonts: [dropping] });

      expect(held).toBeGreaterThan(0);
      expect(kept.data).toHaveBeenCalledTimes(1);
      expect(dropping.data).not.toHaveBeenCalled();
      expect(renderer.cacheStats().fonts.current).toBe(held);
    });

    /** Starts a render that holds the font `Noto` loaded with `cache: "none"` until `release`. */
    const holdNoto = async (renderer: InstanceType<ResourceRenderer>, noto: object) => {
      const gate = Promise.withResolvers<void>();
      const reached = Promise.withResolvers<void>();
      const face = "https://fonts.test/held.woff2";
      const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><style>@font-face { font-family: Held; src: url(${face}) }</style><text y="15" style="font-family: Held">a</text></svg>`;
      const fetch = mock(async (url: string) => {
        if (url !== face) {
          return new Response(svg);
        }

        reached.resolve();
        await gate.promise;

        return new Response(monoData);
      });
      const html = `<img src="https://images.test/held.svg" width="20" height="20"><p style="font-family: Noto">a</p>`;
      const holding = renderer.render(html, { ...lineOptions, fonts: [noto], images: { fetch } });

      await reached.promise;

      return { release: () => gate.resolve(), holding };
    };

    test("stay while another render holds their file, and go with the last one", async () => {
      const renderer = new Renderer();
      const { release, holding } = await holdNoto(renderer, transient("Noto"));
      const during = transient("Noto");

      await renderer.render(line("a", "Noto"), { ...stale(), fonts: [during] });

      expect(during.data).not.toHaveBeenCalled();

      release();
      await holding;

      const after = transient("Noto");

      await renderer.render(line("a", "Noto"), { ...stale(), fonts: [after] });

      expect(after.data).toHaveBeenCalledTimes(1);
    });

    test("are kept once a render without the policy uses them", async () => {
      const renderer = new Renderer();
      const { release, holding } = await holdNoto(renderer, transient("Noto"));

      await renderer.render(line("a", "Noto"), { ...stale(), fonts: [lazyFont("Noto", sansData)] });
      release();
      await holding;

      const again = transient("Noto");

      await renderer.render(line("a", "Noto"), { ...stale(), fonts: [again] });

      expect(again.data).not.toHaveBeenCalled();
    });

    test("are dropped when their render is aborted after loading them", async () => {
      const renderer = new Renderer();
      const controller = new AbortController();
      const aborting = {
        ...transient("Noto"),
        data: () => {
          controller.abort(new Error("cancelled"));

          return sansData;
        },
      };

      await expect(
        renderer.render(line("a", "Noto"), {
          ...stale(),
          fonts: [aborting],
          signal: controller.signal,
        }),
      ).rejects.toThrow("cancelled");
      expect(renderer.cacheStats().fonts.current).toBe(0);
    });

    test("are dropped when their render fails while they load", async () => {
      const renderer = new Renderer();
      const failed = renderer.render(line("a", "Inter"), {
        ...stale(),
        fonts: [
          { name: "Noto", cache: "none", data: () => Promise.reject(new Error("unreachable")) },
          { name: "Inter", cache: "none", data: () => Bun.sleep(20).then(() => sansData) },
        ],
      });

      await expect(failed).rejects.toThrow("unreachable");
      await Bun.sleep(10);

      expect(renderer.cacheStats().fonts.current).toBe(0);
    });
  });
}

function testOptionalFonts(Renderer: ResourceRenderer) {
  const broken = (name: string, extra: object = {}) => ({
    name,
    optional: true,
    ...extra,
    data: mock(() => Promise.reject(new Error(`${name} is unreachable`))),
  });
  const inter = () => ({ name: "Inter", data: sansData });

  describe("optional fonts", () => {
    test("leave a render that goes on without them", async () => {
      const renderer = new Renderer();
      const missing = broken("Missing");
      const warnings = printed();
      const without = await renderer.render(line("a", "Inter"), {
        ...lineOptions,
        fonts: [inter()],
      });
      const image = await renderer.render(line("a", "Inter"), {
        ...lineOptions,
        fonts: [inter(), missing],
      });

      expect(image).toEqual(without);
      expect(missing.data).toHaveBeenCalledTimes(1);
      expect(warnings()).toEqual([failure("Missing")]);
    });

    test("that fail during a default render print a warning", async () => {
      const warnings = printed();

      await new Renderer().render(line("a"), { ...lineOptions, fonts: [broken("DefaultPath")] });

      expect(warnings()).toEqual([failure("DefaultPath")]);
    });

    test("that fail with a cause that has no text form still raise a warning", async () => {
      const warnings = printed();
      const cause: unknown = Object.create(null);
      const opaque = { name: "Opaque", optional: true, data: () => Promise.reject(cause) };

      await new Renderer().render(line("a"), { ...lineOptions, fonts: [opaque] });

      expect(warnings()).toEqual([expect.stringContaining("a value that has no text form")]);
    });

    test("that fail are not loaded again within the render once they failed", async () => {
      const missing = broken("Missing", { unicodeRange: [[0x20, 0x7e]] });

      await new Renderer().render(line("a", "Missing"), { ...lineOptions, fonts: [missing] });

      expect(missing.data).toHaveBeenCalledTimes(1);
    });

    test("that fail leave their characters to the next listed family", async () => {
      const missing = broken("Missing", { unicodeRange: [[0x20, 0x7e]] });
      const next = lazyFont("Inter", sansData);
      const warnings = printed();

      await new Renderer().render(line("a", "Missing, Inter"), {
        ...lineOptions,
        fonts: [missing, next],
      });

      expect(next.data).toHaveBeenCalledTimes(1);
      expect(warnings()).toEqual([
        failure("Missing"),
        expect.stringContaining('takumi: No font provides the family "Missing".'),
      ]);
    });

    test("that fail during a render load again in the next one", async () => {
      const renderer = new Renderer();
      const flaky = broken("Flaky");
      const warnings = printed();

      await renderer.render(line("a"), { ...lineOptions, fonts: [flaky] });
      await renderer.render(line("a"), { ...lineOptions, fonts: [flaky] });

      expect(flaky.data).toHaveBeenCalledTimes(2);
      expect(warnings()).toEqual([failure("Flaky"), failure("Flaky")]);
    });

    test("refused by allowUrl leave the render without them", async () => {
      const renderer = new Renderer();
      const url = "https://fonts.test/refused.woff2";
      const refused = { ...fontFromUrl(url, { allowUrl: () => false }), optional: true };
      const warnings = printed();

      await renderer.render(line("a"), { ...lineOptions, fonts: [refused] });

      expect(renderer.cacheStats().fonts.current).toBe(0);
      expect(warnings()).toEqual([failure(url)]);
    });

    test("without optional still reject the render", async () => {
      const { optional: _, ...required } = broken("Required");

      await expect(
        new Renderer().render(line("a"), { ...lineOptions, fonts: [required] }),
      ).rejects.toThrow("Required is unreachable");
    });
  });
}
