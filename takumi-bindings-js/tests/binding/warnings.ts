import { afterEach, describe, expect, mock, test } from "bun:test";
import { isTakumiError } from "../../src/error";
import {
  cjkData,
  line,
  lineOptions,
  monoData,
  printed,
  type ResourceRenderer,
  sansData,
} from "./fixtures";

const missingGlyph = (characters: string) =>
  `takumi: No font draws "${characters}". Add a font that covers ${characters.length > 1 ? "them" : "it"} to \`fonts\`, or return one from \`loadFallbacks\`.`;
const unresolvedFamily = (family: string) =>
  `takumi: No font provides the family "${family}". Add a font named "${family}" to \`fonts\`, or correct the name.`;
const failedFont = (url: string) =>
  expect.stringContaining(`takumi: Failed to load the font ${url}: `);
const failedImage = (url: string) =>
  expect.stringContaining(`takumi: Failed to load the image ${url}: `);
const notFound = async (_url: string) => new Response(null, { status: 404 });

/** The warnings among `messages` about characters no font draws. */
const missingOf = (messages: string[]): string[] =>
  messages.filter((message) => message.startsWith("takumi: No font draws"));

/** Runs the warning suites against a binding's `Renderer`. */
export function testWarnings(Renderer: ResourceRenderer): void {
  afterEach(() => mock.restore());

  testRenderWarnings(Renderer);
  testFallbacks(Renderer);
  testStrict(Renderer);
}

function testRenderWarnings(Renderer: ResourceRenderer) {
  const image = "https://images.test/a.png";
  const face = "https://fonts.test/face.woff2";
  const page = (text: string, family: string) =>
    `<style>@font-face { font-family: Face; src: url(${face}) }</style><img src="${image}" width="2" height="2"><p style="font-family: ${family}">${text}</p>`;

  describe("a render's warnings", () => {
    test("name what the last read found no font for", async () => {
      const warnings = printed();

      await new Renderer().render(line("中", "Absent"), lineOptions);

      expect(warnings()).toEqual([missingGlyph("中"), unresolvedFamily("Absent")]);
    });

    test("are read again once the fonts the render lists are loaded", async () => {
      const warnings = printed();

      await new Renderer().render(line("中", "CJK"), {
        ...lineOptions,
        fonts: [{ name: "CJK", data: cjkData }],
      });

      expect(warnings()).toEqual([]);
    });

    test("name the images left out and the @font-face files that failed", async () => {
      const warnings = printed();

      await new Renderer().render(page("a", "Face"), {
        ...lineOptions,
        images: { fetch: notFound },
      });

      expect(warnings()).toEqual([failedFont(face), unresolvedFamily("Face"), failedImage(image)]);
    });

    test("print one for each thing the render could not draw", async () => {
      const warnings = printed();

      await new Renderer().render(page("中文", "Face, Absent"), {
        ...lineOptions,
        images: { fetch: notFound },
      });

      expect(warnings()).toEqual([
        failedFont(face),
        missingGlyph("中文"),
        unresolvedFamily("Face"),
        unresolvedFamily("Absent"),
        failedImage(image),
      ]);
    });

    test("print again on each render", async () => {
      const warnings = printed();
      const renderer = new Renderer();

      await renderer.render(line("鬱"), lineOptions);
      await renderer.render(line("鬱"), lineOptions);

      expect(warnings()).toEqual([missingGlyph("鬱"), missingGlyph("鬱")]);
    });

    test("give a source's own warning once however many times the render reads it", async () => {
      const warnings = printed();
      const missing = "https://fonts.test/missing.woff2";
      const fetch = mock(async (url: string) =>
        url === missing ? new Response(null, { status: 404 }) : new Response(sansData),
      );
      const html = `<style>@font-face { font-family: Face; src: url(${missing}), url(${face}) }</style><p style="font-family: Face; width: banana">a</p>`;

      await new Renderer().render(html, { ...lineOptions, images: { fetch } });

      expect(fetch.mock.calls.map(([url]) => url).sort()).toEqual([face, missing]);
      expect(
        warnings().filter((message) => message.includes("ignoring invalid value `width: banana`")),
      ).toHaveLength(1);
    });

    test("print as many as the report holds", async () => {
      const warnings = printed();
      const html = '<div style="width: banana; width: banana">x</div>';
      const reported = await new Renderer().render(html, { width: 8, height: 8, report: true });
      const messages = reportedMessages(reported);

      expect(messages.length).toBeGreaterThan(0);
      expect(warnings()).toEqual(messages.map((message) => `takumi: ${message}`));
    });

    test("name an optional font that failed when the render goes on to fail", async () => {
      const warnings = printed();
      const flaky = {
        name: "Flaky",
        optional: true,
        data: () => Promise.reject(new Error("gone")),
      };

      await expect(
        new Renderer().render(line("a"), { ...lineOptions, fonts: [flaky], lang: "not a tag!" }),
      ).rejects.toThrow();
      expect(warnings()).toEqual([
        expect.stringContaining("takumi: Failed to load the font Flaky"),
      ]);
    });

    test("name an optional font when a required one rejects the render", async () => {
      const warnings = printed();
      const optional = {
        name: "Flaky",
        optional: true,
        data: () => Promise.reject(new Error("gone")),
      };
      const required = { name: "Needed", data: () => Promise.reject(new Error("missing")) };

      await expect(
        new Renderer().render(line("a"), { ...lineOptions, fonts: [optional, required] }),
      ).rejects.toThrow("missing");
      expect(warnings()).toEqual([
        expect.stringContaining("takumi: Failed to load the font Flaky"),
      ]);
    });

    test("name an optional font that fails after a required one rejects the render", async () => {
      const warnings = printed();
      const optional = {
        name: "Late",
        optional: true,
        data: () =>
          new Promise<never>((_, reject) => setTimeout(() => reject(new Error("late")), 5)),
      };
      const required = { name: "Needed", data: () => Promise.reject(new Error("missing")) };

      await expect(
        new Renderer().render(line("a"), { ...lineOptions, fonts: [optional, required] }),
      ).rejects.toThrow("missing");
      expect(warnings()).toEqual([expect.stringContaining("takumi: Failed to load the font Late")]);
    });
  });
}

/** The messages of the warnings a `report: true` render gave. */
function reportedMessages(reported: unknown): string[] {
  if (typeof reported !== "object" || reported === null || !("warnings" in reported)) {
    throw new Error("the render did not report its warnings");
  }

  const { warnings } = reported;

  if (!Array.isArray(warnings)) {
    throw new Error("the render did not report its warnings");
  }

  return warnings.flatMap((warning: unknown) =>
    typeof warning === "object" && warning !== null && "message" in warning
      ? [String(warning.message)]
      : [],
  );
}

function testFallbacks(Renderer: ResourceRenderer) {
  const cjk = { name: "CJK", key: "cjk", data: cjkData };

  describe("loadFallbacks", () => {
    test("loads a font under the key of one that failed", async () => {
      const replacement = { ...cjk, data: mock(() => cjkData) };
      const failing = {
        key: "cjk",
        name: "CJK",
        optional: true,
        data: () => Promise.reject(new Error("down")),
      };
      const warnings = printed();

      await new Renderer().render(line("中", "CJK"), {
        ...lineOptions,
        fonts: [failing],
        loadFallbacks: () => [{ type: "font", font: replacement }],
      });

      expect(replacement.data).toHaveBeenCalled();
      expect(missingOf(warnings())).toEqual([]);
    });

    test("fonts join the registered chain when the render names no fonts", async () => {
      const renderer = new Renderer();
      const reference = new Renderer();
      const mono = { name: "Mono", data: new Uint8Array(monoData) };
      const warnings = printed();

      await renderer.registerFont(mono);
      await reference.registerFont(mono);
      await reference.registerFont({ name: "CJK", data: new Uint8Array(cjkData) });

      const image = await renderer.render(line("a中"), {
        ...lineOptions,
        loadFallbacks: () => [{ type: "font", font: cjk }],
      });

      expect(missingOf(warnings())).toEqual([]);
      expect(Buffer.compare(image, await reference.render(line("a中"), lineOptions))).toBe(0);
    });

    test("adds its fonts to the render and reads once more", async () => {
      const renderer = new Renderer();
      const loadFallbacks = mock((_fallbacks: unknown) => [{ type: "font", font: cjk }]);
      const warnings = printed();
      const latin = { name: "Latin", data: monoData };
      const image = await renderer.render(line("a中", "Latin, CJK"), {
        ...lineOptions,
        fonts: [latin],
        fontFamilies: ["Latin"],
        loadFallbacks,
      });
      const explicit = await renderer.render(line("a中", "Latin, CJK"), {
        ...lineOptions,
        fonts: [latin, cjk],
        fontFamilies: ["Latin", "CJK"],
      });

      expect(loadFallbacks.mock.calls).toEqual([[[{ type: "text", grapheme: "中" }]]]);
      expect(missingOf(warnings())).toEqual([]);
      expect(Buffer.compare(image, explicit)).toBe(0);
    });
  });
}

function testStrict(Renderer: ResourceRenderer) {
  const codesOf = (error: unknown): string[] =>
    isTakumiError(error) ? (error.warnings?.map(({ code }) => code) ?? []) : [];

  describe("strict", () => {
    test("rejects with the warnings it names", async () => {
      printed();

      const error = await new Renderer()
        .render(line("中"), { ...lineOptions, strict: ["missing-glyph"] })
        .catch((caught: unknown) => caught);

      expect(isTakumiError(error) && error.code).toBe("warnings");
      expect(codesOf(error)).toEqual(["missing-glyph"]);
    });

    test("renders when it names none of the warnings", async () => {
      printed();

      expect(
        (await new Renderer().render(line("中"), { ...lineOptions, strict: ["unsupported-css"] }))
          .length,
      ).toBeGreaterThan(0);
    });

    test("fails on any warning when true and on none when false", async () => {
      printed();

      const strict = await new Renderer()
        .render(line("中"), { ...lineOptions, strict: true })
        .catch((caught: unknown) => caught);

      expect(codesOf(strict)).toEqual(["missing-glyph"]);
      expect(
        (await new Renderer().render(line("中"), { ...lineOptions, strict: false })).length,
      ).toBeGreaterThan(0);
    });
  });
}
