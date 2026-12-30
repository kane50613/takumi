import { describe, expect, mock, test } from "bun:test";
import { extractEmojis } from "../src/emoji";
import { container, image, text } from "../src/helpers";
import type { Node } from "../src/types";
import { prepareImages } from "../src/images";
import { imageTree } from "./image-tree";

const ok = (url: string) => new Response(new TextEncoder().encode(url).buffer);

const notFound = () => new Response(null, { status: 404 });

describe("prepareImages", () => {
  test("lets go of the body of a failed response", async () => {
    const cancel = mock(() => {});
    const fetch = () =>
      Promise.resolve(new Response(new ReadableStream({ cancel }), { status: 404 }));
    const node = image({ src: "https://example.com/a.png" });

    await expect(prepareImages({ node, fetch })).rejects.toThrow("HTTP 404");
    expect(cancel).toHaveBeenCalledTimes(1);
  });

  test("leaves out an emoji image that fails to fetch", async () => {
    const fetchMock = mock(() => Promise.resolve(notFound()));
    const node = extractEmojis(text("launch 🚀"), "twemoji");

    expect(await prepareImages({ node, fetch: fetchMock })).toEqual([]);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  test("rejects when an image the markup names fails, beside an emoji that fails", async () => {
    const fetchMock = mock(() => Promise.resolve(notFound()));
    const node = container({
      children: [
        image({ src: "https://example.com/missing.png" }),
        extractEmojis(text("launch 🚀"), "twemoji"),
      ],
    });

    await expect(prepareImages({ node, fetch: fetchMock })).rejects.toThrow();
  });

  test("fetches remote images and skips provided sources", async () => {
    const fetchMock = mock((url: string) => Promise.resolve(ok(url)));
    const provided = { src: "https://example.com/a.png", data: new ArrayBuffer(0) };

    const images = await prepareImages({
      node: imageTree("https://example.com/a.png", "https://example.com/b.png"),
      sources: [provided],
      fetch: fetchMock,
    });

    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(fetchMock.mock.calls[0]?.[0]).toBe("https://example.com/b.png");
    expect(images.map((i) => i.src).sort()).toEqual([
      "https://example.com/a.png",
      "https://example.com/b.png",
    ]);
  });

  test("single-flight cache coalesces concurrent fetches of the same url", async () => {
    const fetchMock = mock((url: string) => Promise.resolve(ok(url)));
    const fetchCache = new Map<string, Promise<ArrayBuffer>>();
    const node = imageTree("https://example.com/x.png");

    await Promise.all([
      prepareImages({ node, fetchCache, fetch: fetchMock }),
      prepareImages({ node, fetchCache, fetch: fetchMock }),
    ]);

    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  test("keeps emoji images across calls without a fetchCache", async () => {
    const fetchMock = mock((url: string) => Promise.resolve(ok(url)));
    const emoji = "https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.2/assets/svg/1f600.svg";
    const other = "https://example.com/x.png";

    for (let call = 0; call < 2; call++) {
      await prepareImages({ node: imageTree(emoji, other), fetch: fetchMock });
    }

    expect(fetchMock.mock.calls.map(([url]) => url).sort()).toEqual([emoji, other, other]);
  });

  test("an aborted caller starts no shared emoji fetch", async () => {
    const fetchMock = mock((url: string) => Promise.resolve(ok(url)));
    const node = imageTree(
      "https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.2/assets/svg/1f4a9.svg",
    );

    await expect(
      prepareImages({ node, fetch: fetchMock, signal: AbortSignal.abort() }),
    ).rejects.toThrow();
    expect(fetchMock).not.toHaveBeenCalled();
  });

  test("a failed shared emoji fetch leaves the cache", async () => {
    const fetchMock = mock(() => Promise.resolve(new Response(null, { status: 404 })));
    const node = imageTree(
      "https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.2/assets/svg/1f4a5.svg",
    );

    for (let call = 0; call < 2; call++) {
      expect(await prepareImages({ node, fetch: fetchMock })).toEqual([]);
    }

    expect(fetchMock).toHaveBeenCalledTimes(2);
  });

  test("a provider URL that resolves elsewhere is not shared", async () => {
    const fetchMock = mock((url: string) => Promise.resolve(ok(url)));
    const node = imageTree(
      "https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.2/assets/svg/../../../other/repo/a.svg",
    );

    for (let call = 0; call < 2; call++) {
      await prepareImages({ node, fetch: fetchMock });
    }

    expect(fetchMock).toHaveBeenCalledTimes(2);
  });

  test("a rejected fetch is evicted so a later call retries", async () => {
    let attempt = 0;
    const fetchMock = mock((url: string) =>
      ++attempt === 1 ? Promise.reject(new Error("boom")) : Promise.resolve(ok(url)),
    );
    const fetchCache = new Map<string, Promise<ArrayBuffer>>();
    const node = imageTree("https://example.com/y.png");

    await expect(prepareImages({ node, fetchCache, fetch: fetchMock })).rejects.toThrow("boom");
    expect(fetchCache.size).toBe(0);

    const images = await prepareImages({ node, fetchCache, fetch: fetchMock });
    expect(images).toHaveLength(1);
    expect(fetchMock).toHaveBeenCalledTimes(2);
  });

  test("extracts urls from backgroundImage, maskImage, and tw", async () => {
    const fetchMock = mock((url: string) => Promise.resolve(ok(url)));
    const node: Node = {
      type: "container",
      style: {
        backgroundImage: "url(https://example.com/bg.png)",
        maskImage: "url('https://example.com/mask.png')",
      },
      children: [{ type: "container", tw: "bg-[url(https://example.com/tw.png)]" }],
    };

    const images = await prepareImages({ node, fetch: fetchMock });

    expect(images.map((i) => i.src).sort()).toEqual([
      "https://example.com/bg.png",
      "https://example.com/mask.png",
      "https://example.com/tw.png",
    ]);
  });

  test("throwOnError false drops failed urls", async () => {
    const fetchMock = mock((url: string) =>
      url.includes("bad") ? Promise.reject(new Error("nope")) : Promise.resolve(ok(url)),
    );

    const images = await prepareImages({
      node: imageTree("https://example.com/good.png", "https://example.com/bad.png"),
      fetch: fetchMock,
      throwOnError: false,
    });

    expect(images.map((i) => i.src)).toEqual(["https://example.com/good.png"]);
  });
});

describe("prepareImages with whitespace around a URL", () => {
  const url = "https://example.com/a.png";

  test("fetches an image src without it", async () => {
    const fetchMock = mock((input: string) => Promise.resolve(ok(input)));
    const images = await prepareImages({ node: imageTree(` \t${url}\n`), fetch: fetchMock });

    expect(images.map((image) => image.src)).toEqual([url]);
  });

  test("does not fetch a URL the caller registered with it", async () => {
    const fetchMock = mock(() => Promise.resolve(notFound()));
    const sources = [{ src: ` ${url}\n`, data: new ArrayBuffer(1) }];

    expect(await prepareImages({ urls: [url], sources, fetch: fetchMock })).toEqual(sources);
    expect(fetchMock).not.toHaveBeenCalled();
  });
});

test("reads each url() of a style once, quoted or not", async () => {
  const fetch = mock(async (_url: string) => new Response(new Uint8Array(4)));
  const backgroundImage = [
    "url(https://a.test/1.png)",
    `url( "https://a.test/2).png" )`,
    "/* url(https://a.test/no.png) */ url('https://a.test/3.png')",
    `url(${" ".repeat(100_000)}https://a.test/4.png)`,
  ].join(", ");

  await prepareImages({ node: { type: "container", style: { backgroundImage } }, fetch });

  expect(fetch.mock.calls.map(([url]) => url)).toEqual([
    "https://a.test/1.png",
    "https://a.test/2).png",
    "https://a.test/3.png",
    "https://a.test/4.png",
  ]);
});
