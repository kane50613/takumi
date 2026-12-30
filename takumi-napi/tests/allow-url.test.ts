import { describe, expect, mock, test } from "bun:test";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { Renderer } from "../src/export";

const fonts = join(import.meta.dir, "../../assets/fonts");
const refused = "https://owner.invalid/private.woff2";
const allowed = "https://open.invalid/public.ttf";
const files: Record<string, Uint8Array<ArrayBuffer>> = {
  [refused]: await readFile(join(fonts, "manrope/manrope-latin-wght-normal.woff2")),
  [allowed]: await readFile(join(fonts, "archivo/Archivo-VariableFont_wdth,wght.ttf")),
};
const options = { width: 200, height: 60, format: "png" as const };
const allowUrl = (url: string) => url !== refused;

function page(...urls: string[]): string {
  const src = urls.map((url) => `url(${url})`).join(", ");
  const rule = src && `@font-face { font-family: Face; src: ${src} }`;

  return `<style>${rule} p { font: 24px Face; margin: 0 }</style><p>Hello</p>`;
}

function serve() {
  return mock(async (url: string) => new Response(files[url]));
}

/** What `renderer` draws of `html` after it loads the files `allow` lets it. */
async function draw(
  renderer: Renderer,
  html: string,
  fetch = serve(),
  allow?: (url: string) => boolean,
): Promise<Buffer> {
  const images = { fetch, allowUrl: allow };

  return Buffer.from(
    await renderer.render(await renderer.prepare(html, { ...options, images }), options),
  );
}

const withRefused = await draw(new Renderer(), page(refused));
const withAllowed = await draw(new Renderer(), page(allowed));
const withNeither = await draw(new Renderer(), page());

describe("a kept @font-face file that a render's allowUrl refuses", () => {
  test("the fonts draw differently", () => {
    expect(withRefused.equals(withAllowed)).toBe(false);
    expect(withRefused.equals(withNeither)).toBe(false);
    expect(withAllowed.equals(withNeither)).toBe(false);
  });

  test("the rule moves on to its next source, and the file stays for other renders", async () => {
    const renderer = new Renderer();
    const fetch = serve();
    const html = page(refused, allowed);

    expect((await draw(renderer, html, fetch)).equals(withRefused)).toBe(true);
    expect((await draw(renderer, html, fetch, allowUrl)).equals(withAllowed)).toBe(true);
    expect((await draw(renderer, html, fetch)).equals(withRefused)).toBe(true);
    expect(fetch.mock.calls.map(([url]) => url)).toEqual([refused, allowed]);
  });

  test("a direct render goes without it", async () => {
    const renderer = new Renderer();
    const direct = async (allow?: (url: string) => boolean) => {
      const images = { sources: [], allowUrl: allow };

      return Buffer.from(await renderer.render(page(refused), { ...options, images }));
    };

    await draw(renderer, page(refused));

    expect((await direct(allowUrl)).equals(withNeither)).toBe(true);
    expect((await direct()).equals(withRefused)).toBe(true);
  });

  test("two renders at once each draw what they may", async () => {
    const html = page(refused, allowed);

    for (const refusedFirst of [false, true]) {
      const renderer = new Renderer();
      const guest = () => draw(renderer, html, serve(), allowUrl);
      const early = refusedFirst ? guest() : undefined;
      const owner = draw(renderer, html);

      expect((await (early ?? guest())).equals(withAllowed)).toBe(true);
      expect((await owner).equals(withRefused)).toBe(true);
    }
  });
});
