import { afterEach, describe, expect, mock, spyOn, test } from "bun:test";
import { monoData, lineOptions, line, type ResourceRenderer, sansData, tinyPng } from "./fixtures";

/** Answers the global `fetch` with `fetch`, which goes through the shared store as a caller's own `fetch` would not. */
const answerFetch = (fetch: (input: string | URL | Request) => Promise<Response>) =>
  spyOn(globalThis, "fetch").mockImplementation(
    Object.assign(fetch, { preconnect: globalThis.fetch.preconnect }),
  );

/** Runs the download suites against a binding's `Renderer`. */
export function testDownloads(Renderer: ResourceRenderer): void {
  afterEach(() => mock.restore());

  const imageOptions = { width: 2, height: 2 };
  const page = (url: string) => `<img src="${url}" width="2" height="2">`;

  describe("the download store", () => {
    test("serves an image a later render asks for again", async () => {
      const url = `https://images.test/stored-${crypto.randomUUID()}.png`;
      const image = await tinyPng(Renderer);
      const fetch = mock(async () => new Response(image));

      answerFetch(fetch);
      await new Renderer().render(page(url), imageOptions);
      await new Renderer().render(page(url), imageOptions);

      expect(fetch).toHaveBeenCalledTimes(1);
    });

    test("keeps nothing a caller's own fetch downloads", async () => {
      const url = `https://images.test/own-${crypto.randomUUID()}.png`;
      const image = await tinyPng(Renderer);
      const fetch = mock(async (_url: string) => new Response(image));

      await new Renderer().render(page(url), { ...imageOptions, images: { fetch } });
      await new Renderer().render(page(url), { ...imageOptions, images: { fetch } });

      expect(fetch).toHaveBeenCalledTimes(2);
    });
  });

  describe("allowUrl", () => {
    test("rejects an image it refuses, as satori does", async () => {
      const url = "https://images.test/refused.png";
      const fetch = mock(async (_url: string) => new Response(await tinyPng(Renderer)));

      await expect(
        new Renderer().render(page(url), {
          ...imageOptions,
          images: { fetch, allowUrl: () => false },
        }),
      ).rejects.toThrow(`URL blocked by allowUrl policy: ${url}`);
      expect(fetch).not.toHaveBeenCalled();
    });
  });

  describe("fonts listed as URLs", () => {
    const url = "https://fonts.test/listed.woff2";

    test("download with the render's fetch", async () => {
      const global = mock(async () => new Response(sansData));
      const fetch = mock(async (_input: string) => new Response(monoData));
      const renderer = new Renderer();

      answerFetch(global);
      await renderer.render(line("a"), { ...lineOptions, fonts: [url], images: { fetch } });

      expect(fetch.mock.calls.map(([input]) => input)).toEqual([url]);
      expect(global).not.toHaveBeenCalled();
      expect(renderer.cacheStats().fonts.current).toBeGreaterThan(0);
    });

    test("are refused by the render's allowUrl", async () => {
      const global = mock(async () => new Response(sansData));

      answerFetch(global);

      await expect(
        new Renderer().render(line("a"), {
          ...lineOptions,
          fonts: [url],
          images: { allowUrl: () => false },
        }),
      ).rejects.toThrow(`URL blocked by allowUrl policy: ${url}`);
      expect(global).not.toHaveBeenCalled();
    });
  });
}
