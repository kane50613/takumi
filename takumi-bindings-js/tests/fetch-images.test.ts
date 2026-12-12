import { describe, expect, mock, test } from "bun:test";
import { fetchImages } from "../src/fetch/images";

const ok = (url: string) => new Response(new TextEncoder().encode(url).buffer);

const notFound = () => new Response(null, { status: 404 });

const ROCKET = "https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.2/assets/svg/1f680.svg";

describe("fetchImages", () => {
  test("leaves out an emoji image that fails to fetch", async () => {
    const fetchMock = mock(() => Promise.resolve(notFound()));
    const urls = [ROCKET];

    expect(await fetchImages({ urls, fetch: fetchMock })).toEqual({ images: [], failed: [] });
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  test("names an image the markup names that fails, and not an emoji that fails", async () => {
    const fetchMock = mock(() => Promise.resolve(notFound()));
    const urls = ["https://example.com/missing.png", ROCKET];

    const { images, failed } = await fetchImages({ urls, fetch: fetchMock });

    expect(images).toEqual([]);
    expect(failed.map(({ src }) => src)).toEqual(["https://example.com/missing.png"]);
  });

  test("fetches remote images and skips provided sources", async () => {
    const fetchMock = mock((url: string) => Promise.resolve(ok(url)));
    const provided = { src: "https://example.com/a.png", data: new ArrayBuffer(0) };

    const { images } = await fetchImages({
      urls: ["https://example.com/a.png", "https://example.com/b.png"],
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

  test("keeps emoji images across calls", async () => {
    const fetchMock = mock((url: string) => Promise.resolve(ok(url)));
    const emoji = "https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.2/assets/svg/1f600.svg";
    const other = "https://example.com/x.png";

    for (let call = 0; call < 2; call++) {
      await fetchImages({ urls: [emoji, other], fetch: fetchMock });
    }

    expect(fetchMock.mock.calls.map(([url]) => url).sort()).toEqual([emoji, other, other]);
  });

  test("an aborted caller starts no shared emoji fetch", async () => {
    const fetchMock = mock((url: string) => Promise.resolve(ok(url)));
    const urls = ["https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.2/assets/svg/1f4a9.svg"];

    await expect(
      fetchImages({ urls, fetch: fetchMock, signal: AbortSignal.abort() }),
    ).rejects.toThrow();
    expect(fetchMock).not.toHaveBeenCalled();
  });

  test("a failed shared emoji fetch leaves the cache", async () => {
    const fetchMock = mock(() => Promise.resolve(new Response(null, { status: 404 })));
    const urls = ["https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.2/assets/svg/1f4a5.svg"];

    for (let call = 0; call < 2; call++) {
      expect(await fetchImages({ urls, fetch: fetchMock })).toEqual({ images: [], failed: [] });
    }

    expect(fetchMock).toHaveBeenCalledTimes(2);
  });

  test("a provider URL that resolves elsewhere is not shared", async () => {
    const fetchMock = mock((url: string) => Promise.resolve(ok(url)));
    const urls = [
      "https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.2/assets/svg/../../../other/repo/a.svg",
    ];

    for (let call = 0; call < 2; call++) {
      await fetchImages({ urls, fetch: fetchMock });
    }

    expect(fetchMock).toHaveBeenCalledTimes(2);
  });

  test("leaves a failed url out and keeps the rest", async () => {
    const fetchMock = mock((url: string) =>
      url.includes("bad") ? Promise.reject(new Error("nope")) : Promise.resolve(ok(url)),
    );

    const { images, failed } = await fetchImages({
      urls: ["https://example.com/good.png", "https://example.com/bad.png"],
      fetch: fetchMock,
    });

    expect(images.map((i) => i.src)).toEqual(["https://example.com/good.png"]);
    expect(failed.map(({ src }) => src)).toEqual(["https://example.com/bad.png"]);
  });
});
