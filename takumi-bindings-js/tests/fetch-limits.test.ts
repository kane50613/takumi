import { describe, expect, mock, test } from "bun:test";
import { fontFromUrl } from "../src/fonts";
import { fetchImages } from "../src/fetch/images";

/** The error the one url of `options` failed with. */
const failure = async (options: Parameters<typeof fetchImages>[0]) =>
  String((await fetchImages(options)).failed[0]?.error);

const streamOf = (...chunks: Uint8Array[]): ReadableStream<Uint8Array> =>
  new ReadableStream({
    start(controller) {
      for (const chunk of chunks) {
        controller.enqueue(chunk);
      }
      controller.close();
    },
  });

describe("fetch byte caps", () => {
  test("fails an oversized content-length before reading the body", async () => {
    const fetchMock = mock(() =>
      Promise.resolve(new Response(new Uint8Array(8), { headers: { "content-length": "1000" } })),
    );

    expect(
      await failure({
        urls: ["https://example.com/big.png"],
        fetch: fetchMock,
        maxBytes: 100,
      }),
    ).toMatch(/exceeds 100 bytes/);
  });

  test("fails a streamed body that grows past maxBytes with no content-length", async () => {
    const fetchMock = mock(() =>
      Promise.resolve(new Response(streamOf(new Uint8Array(60), new Uint8Array(60)))),
    );

    expect(
      await failure({
        urls: ["https://example.com/stream.png"],
        fetch: fetchMock,
        maxBytes: 100,
      }),
    ).toMatch(/exceeds 100 bytes/);
  });

  test("resolves a body under the cap with the correct bytes", async () => {
    const payload = new TextEncoder().encode("hello");
    const fetchMock = mock(() => Promise.resolve(new Response(streamOf(payload))));

    const { images } = await fetchImages({
      urls: ["https://example.com/ok.png"],
      fetch: fetchMock,
      maxBytes: 100,
    });

    expect(images.map((image) => new Uint8Array(image.data))).toEqual([payload]);
  });
});

describe("allowUrl policy", () => {
  test("never calls fetch for a blocked url", async () => {
    const fetchMock = mock(() => Promise.resolve(new Response(new Uint8Array())));

    expect(
      await failure({
        urls: ["https://blocked.example.com/a.png"],
        fetch: fetchMock,
        allowUrl: () => false,
      }),
    ).toMatch(/blocked by allowUrl/);
    expect(fetchMock).not.toHaveBeenCalled();
  });

  const redirectTo = (location: string) =>
    new Response(null, { status: 302, headers: { location } });

  const routedFetch = (routes: Record<string, () => Response>) =>
    mock((url: string) => {
      const route = routes[url];
      if (!route) {
        throw new Error(`unexpected fetch: ${url}`);
      }
      return Promise.resolve(route());
    });

  test("fails a redirect to a disallowed url without fetching it", async () => {
    const fetchMock = routedFetch({
      "https://allowed.example.com/a.png": () => redirectTo("http://169.254.169.254/meta"),
    });

    expect(
      await failure({
        urls: ["https://allowed.example.com/a.png"],
        fetch: fetchMock,
        allowUrl: (url) => url.startsWith("https://allowed.example.com/"),
      }),
    ).toMatch(/blocked by allowUrl/);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  test("follows an allowed redirect chain and checks every hop", async () => {
    const payload = new TextEncoder().encode("pixels");
    const fetchMock = routedFetch({
      "https://allowed.example.com/a.png": () => redirectTo("/b.png"),
      "https://allowed.example.com/b.png": () => new Response(streamOf(payload)),
    });
    const checked: string[] = [];

    const { images } = await fetchImages({
      urls: ["https://allowed.example.com/a.png"],
      fetch: fetchMock,
      allowUrl: (url) => {
        checked.push(url);
        return url.startsWith("https://allowed.example.com/");
      },
    });

    expect(images.map((image) => new Uint8Array(image.data))).toEqual([payload]);
    expect(checked).toEqual([
      "https://allowed.example.com/a.png",
      "https://allowed.example.com/b.png",
    ]);
  });

  test("fails a redirect chain longer than the hop cap", async () => {
    const fetchMock = mock((url: string) =>
      Promise.resolve(redirectTo(`${url.split("?")[0]}?hop=${Math.random()}`)),
    );

    expect(
      await failure({
        urls: ["https://allowed.example.com/loop.png"],
        fetch: fetchMock,
        allowUrl: () => true,
      }),
    ).toMatch(/Too many redirects/);
  });

  test("without allowUrl a redirecting fetch keeps default handling", async () => {
    const payload = new TextEncoder().encode("pixels");
    const fetchMock = mock((_url: string, init?: RequestInit) => {
      expect(init?.redirect).toBeUndefined();
      return Promise.resolve(new Response(streamOf(payload)));
    });

    const { images } = await fetchImages({
      urls: ["https://anywhere.example.com/a.png"],
      fetch: fetchMock,
    });

    expect(images.map((image) => new Uint8Array(image.data))).toEqual([payload]);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });
});

describe("fetch timeout", () => {
  test("fontFromUrl rejects a hanging host within the timeout", async () => {
    const fetchMock = mock(
      (_url: string, init?: RequestInit) =>
        new Promise<Response>((_resolve, reject) => {
          init?.signal?.addEventListener("abort", () => reject(new Error("aborted")));
        }),
    );

    const loader = fontFromUrl("https://slow.example.com/font.woff2", {
      fetch: fetchMock,
      timeout: 50,
    });

    await expect(loader.data()).rejects.toThrow();
  });
});
