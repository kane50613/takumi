import { describe, expect, test } from "bun:test";

import { fetchOk, shownUrl, type FetchLike } from "../src/fetch";
import { fetchImages } from "../src/fetch/images";
import { fontFromUrl, googleFonts } from "../src/fonts";

const url = "https://example.com/a.png";

async function rejection(promise: Promise<unknown>): Promise<Error> {
  try {
    await promise;
  } catch (error) {
    if (error instanceof Error) {
      return error;
    }
  }
  throw new Error("Expected an Error rejection");
}

function throwing(error: Error): FetchLike {
  return () => Promise.reject(error);
}

describe("a failed download names its URL", () => {
  const paths: [string, (fetch: FetchLike) => Promise<unknown>][] = [
    ["fetchOk", (fetch) => fetchOk(url, { fetch })],
    ["an image", (fetch) => fetchImages({ urls: [url], fetch })],
    [
      "an image in a fetchCache",
      (fetch) => fetchImages({ urls: [url], fetch, fetchCache: new Map() }),
    ],
    ["a font", (fetch) => fontFromUrl(url, { fetch }).data()],
    ["a stylesheet", (fetch) => googleFonts({ families: ["Inter"], baseUrl: url, fetch })],
  ];

  for (const [name, run] of paths) {
    test(name, async () => {
      const cause = new Error("network is off");
      const error = await rejection(run(throwing(cause)));

      expect(error.message).toStartWith(`network is off fetching ${url}`);
      expect(error.cause).toBe(cause);
    });
  }

  test("when the body breaks off", async () => {
    const cause = new Error("connection reset");
    const body = new ReadableStream({
      start(controller) {
        controller.error(cause);
      },
    });
    const fetch: FetchLike = async () => new Response(body);
    const error = await rejection(fetchImages({ urls: [url], fetch }));

    expect(error.message).toBe(`connection reset fetching ${url}`);
    expect(error.cause).toBe(cause);
  });

  test("when the body is over maxBytes", async () => {
    const fetch: FetchLike = async () => new Response(new Uint8Array(20));

    expect((await rejection(fetchImages({ urls: [url], fetch, maxBytes: 10 }))).message).toBe(
      `Response exceeds 10 bytes fetching ${url}`,
    );
  });

  test("keeping the name of a TypeError", async () => {
    const error = await rejection(fetchOk(url, { fetch: throwing(new TypeError("fetch failed")) }));

    expect(error).toBeInstanceOf(TypeError);
    expect(error.message).toBe(`fetch failed fetching ${url}`);
  });

  test("keeping a timeout recognizable", async () => {
    const hanging: FetchLike = (input, init) =>
      new Promise((_, reject) => {
        init?.signal?.addEventListener("abort", () => reject(init.signal?.reason));
      });
    const error = await rejection(fetchOk(url, { fetch: hanging, timeout: 5 }));

    expect(error.name).toBe("TimeoutError");
    expect(error.message).toEndWith(` fetching ${url}`);
  });

  test("but an abort rejects with its reason", async () => {
    const controller = new AbortController();
    const reason = new Error("stopped");
    const fetch: FetchLike = async () => {
      controller.abort(reason);
      throw new Error("socket closed");
    };

    expect(await rejection(fetchOk(url, { fetch, signal: controller.signal }))).toBe(reason);
  });

  test("without credentials", async () => {
    const secret = "https://user:hunter2@example.com/a.png";
    const cause = new TypeError(`Request cannot be constructed from ${secret}`);
    const error = await rejection(fetchOk(secret, { fetch: throwing(cause) }));

    expect(error.message).toBe(`Request cannot be constructed from ${url} fetching ${url}`);
  });

  test("with a data: URL cut short", async () => {
    const data = `data:image/png;base64,${"A".repeat(5000)}`;
    const error = await rejection(fetchOk(data, { fetch: throwing(new Error("no")) }));

    expect(error.message).toBe(`no fetching ${data.slice(0, 64)}…`);
  });

  test("but a body that breaks off after an abort rejects with the reason", async () => {
    const controller = new AbortController();
    const reason = new Error("stopped");
    const body = new ReadableStream(
      {
        pull(stream) {
          controller.abort(reason);
          stream.error(new Error("socket closed"));
        },
      },
      { highWaterMark: 0 },
    );
    const fetch: FetchLike = async () => new Response(body);

    expect(await rejection(fetchImages({ urls: [url], fetch, signal: controller.signal }))).toBe(
      reason,
    );
  });

  test("when it times out waiting for another request's download", async () => {
    const fetch: FetchLike = () => new Promise(() => {});
    const fetchCache = new Map<string, Promise<ArrayBuffer>>();

    void fetchImages({ urls: [url], fetch, fetchCache, timeout: 0 });

    const error = await rejection(fetchImages({ urls: [url], fetch, fetchCache, timeout: 5 }));

    expect(error.name).toBe("TimeoutError");
    expect(error.message).toEndWith(` fetching ${url}`);
  });

  test("without credentials written with backslashes", async () => {
    const secret = "https:\\user:hunter2@example.com/a.png";
    const error = await rejection(fetchOk(secret, { fetch: throwing(new Error("no")) }));

    expect(error.message).toBe(`no fetching ${url}`);
  });

  test("when fetch throws a value with no text form", async () => {
    const cause: unknown = Object.create(null);
    const error = await rejection(fetchOk(url, { fetch: () => Promise.reject(cause) }));

    expect(error.message).toBe(`Unknown error fetching ${url}`);
    expect(error.cause).toBe(cause);
  });

  test("with `$` in the URL kept as written", async () => {
    const dollars = "https://example.com/$&.png";
    const error = await rejection(
      fetchOk(dollars, { fetch: throwing(new Error(`cannot reach ${dollars}`)) }),
    );

    expect(error.message).toBe(`cannot reach ${dollars} fetching ${dollars}`);
  });

  test("when a redirect Location does not parse", async () => {
    const fetch: FetchLike = async () =>
      new Response(null, { status: 302, headers: { location: "http://[" } });
    const error = await rejection(fetchOk(url, { fetch, allowUrl: () => true }));

    expect(error).toBeInstanceOf(TypeError);
    expect(error.message).toEndWith(` fetching ${url}`);
  });

  test("keeps safe URLs as written", () => {
    for (const url of [
      "https://EXAMPLE.com",
      "blob:https://example.com",
      "data:,font",
      "/a/../b",
      "@scope/font.woff2",
      "https://example.com//path@font",
      "file:////path@font",
    ]) {
      expect(shownUrl(url)).toBe(url);
    }
  });

  test("strips URL secrets from opaque paths and data URL suffixes", () => {
    for (const prefix of ["blob:", "view-source:", "filesystem:", "view-source:blob:"]) {
      expect(shownUrl(`${prefix}https://user:p@ss@example.com/font?sig=secret#fragment`)).toBe(
        `${prefix}https://example.com/font`,
      );
    }
    expect(shownUrl("data:,font?sig=secret#fragment")).toBe("data:,font");
    expect(shownUrl("https://example.com?#")).toBe("https://example.com");
  });

  test("keeps a path's @ while stripping special-scheme credentials", () => {
    for (const url of [
      "https://user:p@ss@example.com/@scope/font.woff2",
      "https:user:p@ss@example.com/@scope/font.woff2",
      "https:/user:p@ss@example.com/@scope/font.woff2",
      "https:///user:p@ss@example.com/@scope/font.woff2",
      "ht\ttps:/\t/user:p@ss@example.com/@scope/font.woff2",
      "blob:https:user:p@ss@example.com/@scope/font.woff2",
      "\0\x1f https://user:p@ss@example.com/@scope/font.woff2",
      "\u00a0\ufeffhttps://user:p@ss@example.com/@scope/font.woff2",
      "abc https://user:p@ss@example.com/@scope/font.woff2",
      "blob:https:/user:p@ss@example.com/@scope/font.woff2",
    ]) {
      expect(shownUrl(url)).not.toContain("user:");
      expect(shownUrl(url)).toEndWith("example.com/@scope/font.woff2");
    }
    expect(shownUrl("/@scope/font.woff2")).toBe("/@scope/font.woff2");
  });

  test("strips query, fragment, and credentials from relative and scheme-relative URLs", () => {
    expect(shownUrl("/font.woff2?sig=TOPSECRET#frag")).toBe("/font.woff2");
    expect(shownUrl("fonts/font.woff2?sig=TOPSECRET#frag")).toBe("fonts/font.woff2");
    expect(shownUrl("//example.com/font.woff2?sig=TOPSECRET#frag")).toBe(
      "//example.com/font.woff2",
    );
    expect(shownUrl("//user:p@ss@example.com/font.woff2?sig=TOPSECRET#frag")).toBe(
      "//example.com/font.woff2",
    );
  });
});
