import { describe, expect, mock, test } from "bun:test";
import { fetchBody, fetchOk, sourceUrlOf } from "../src/fetch";
import { fetchImages, fetchImagesSettled } from "../src/fetch/images";
import { DownloadTotal } from "../src/fetch/total";
import { fontFromUrl } from "../src/fonts";
import { prepareImages } from "../src/images";
import { imageTree } from "./image-tree";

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
  test("rejects past a limit while a clone of the body is unread", async () => {
    let clone: Response | undefined;
    const fetchMock = async () => {
      const response = new Response(streamOf(new Uint8Array(4), new Uint8Array(4)));
      clone = response.clone();
      return response;
    };

    await expect(fetchBody("https://example.com/a", { fetch: fetchMock }, 6)).rejects.toThrow(
      "exceeds 6 bytes",
    );
    expect(clone?.bodyUsed).toBe(false);
  });

  test("rejects an oversized content-length before reading the body", async () => {
    const fetchMock = mock(() =>
      Promise.resolve(new Response(new Uint8Array(8), { headers: { "content-length": "1000" } })),
    );

    await expect(
      prepareImages({
        node: imageTree("https://example.com/big.png"),
        fetch: fetchMock,
        maxBytes: 100,
      }),
    ).rejects.toThrow(/exceeds 100 bytes/);
  });

  test("rejects a streamed body that grows past maxBytes with no content-length", async () => {
    const fetchMock = mock(() =>
      Promise.resolve(new Response(streamOf(new Uint8Array(60), new Uint8Array(60)))),
    );

    await expect(
      prepareImages({
        node: imageTree("https://example.com/stream.png"),
        fetch: fetchMock,
        maxBytes: 100,
      }),
    ).rejects.toThrow(/exceeds 100 bytes/);
  });

  test("resolves a body under the cap with the correct bytes", async () => {
    const payload = new TextEncoder().encode("hello");
    const fetchMock = mock(() => Promise.resolve(new Response(streamOf(payload))));

    const images = await prepareImages({
      node: imageTree("https://example.com/ok.png"),
      fetch: fetchMock,
      maxBytes: 100,
    });

    expect(images.map((image) => new Uint8Array(image.data))).toEqual([payload]);
  });
});

describe("the downloads of one render", () => {
  const urls = Array.from({ length: 40 }, (_, index) => `https://example.com/${index}.png`);

  test("stop once they hold 256 MiB together", async () => {
    const chunk = new Uint8Array(8 * 1024 * 1024);
    let cancelled = 0;
    const fetchMock = () =>
      Promise.resolve(
        new Response(
          new ReadableStream({
            pull(controller) {
              controller.enqueue(chunk);
            },
            cancel() {
              cancelled++;
            },
          }),
        ),
      );
    const total = new DownloadTotal();
    const downloads = urls.map((url) =>
      total.run(() => fetchBody(url, { fetch: fetchMock, total }, Number.POSITIVE_INFINITY)),
    );
    const settled = await Promise.allSettled(downloads);

    expect(settled.map(({ status }) => status)).toEqual(urls.map(() => "rejected"));
    expect(settled[0]).toMatchObject({
      reason: {
        message:
          "Downloads of one render exceed 268435456 bytes fetching https://example.com/0.png",
      },
    });
    expect(cancelled).toBe(urls.length);
  });

  test("count a file that names its source, and one fetched again past a refused copy", async () => {
    const [url = ""] = urls;
    const fetchMock = mock(async () => new Response(new Uint8Array(8)));
    const fetchCache = new Map<string, Promise<ArrayBuffer>>();
    const total = new DownloadTotal();
    let asked = 0;

    total.add(256 * 1024 * 1024 - 16);

    const load = (allowUrl?: (url: string) => boolean) =>
      fetchImages({ urls: [url], fetch: fetchMock, fetchCache, allowUrl, total });
    const [kept] = await load();

    expect(sourceUrlOf(kept?.data)).toBe(url);
    // Allows the request, refuses the kept copy, and allows the request made in its place.
    await load(() => ++asked !== 2);
    expect(fetchMock).toHaveBeenCalledTimes(2);
    await expect(load(() => ++asked !== 5)).rejects.toThrow("Downloads of one render exceed");
  });

  test("run sixteen at a time", async () => {
    let running = 0;
    let most = 0;
    const fetchMock = async () => {
      most = Math.max(most, ++running);
      await new Promise((resolve) => setTimeout(resolve, 1));
      running--;

      return new Response(new Uint8Array(1));
    };

    expect(await fetchImages({ urls, fetch: fetchMock })).toHaveLength(urls.length);
    expect(most).toBe(16);
  });

  test("give their places back when they fail", async () => {
    const { images, failed } = await fetchImagesSettled({
      urls,
      fetch: () => Promise.reject(new RangeError("refused")),
    });

    expect(images).toEqual([]);
    expect(failed).toHaveLength(urls.length);
  });
});

describe("allowUrl policy", () => {
  test("never calls fetch for a blocked url", async () => {
    const fetchMock = mock(() => Promise.resolve(new Response(new Uint8Array())));

    await expect(
      prepareImages({
        node: imageTree("https://blocked.example.com/a.png"),
        fetch: fetchMock,
        allowUrl: () => false,
      }),
    ).rejects.toThrow(/blocked by allowUrl/);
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

  test("rejects a redirect to a disallowed url without fetching it", async () => {
    const fetchMock = routedFetch({
      "https://allowed.example.com/a.png": () => redirectTo("http://169.254.169.254/meta"),
    });

    await expect(
      prepareImages({
        node: imageTree("https://allowed.example.com/a.png"),
        fetch: fetchMock,
        allowUrl: (url) => url.startsWith("https://allowed.example.com/"),
      }),
    ).rejects.toThrow(/blocked by allowUrl/);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  test("follows an allowed redirect chain and checks every hop", async () => {
    const payload = new TextEncoder().encode("pixels");
    const fetchMock = routedFetch({
      "https://allowed.example.com/a.png": () => redirectTo("/b.png"),
      "https://allowed.example.com/b.png": () => new Response(streamOf(payload)),
    });
    const checked: string[] = [];

    const images = await prepareImages({
      node: imageTree("https://allowed.example.com/a.png"),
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

  test("rejects a redirect chain longer than the hop cap", async () => {
    const fetchMock = mock((url: string) =>
      Promise.resolve(redirectTo(`${url.split("?")[0]}?hop=${Math.random()}`)),
    );

    await expect(
      prepareImages({
        node: imageTree("https://allowed.example.com/loop.png"),
        fetch: fetchMock,
        allowUrl: () => true,
      }),
    ).rejects.toThrow(/Too many redirects/);
  });

  test("without allowUrl a redirecting fetch keeps default handling", async () => {
    const payload = new TextEncoder().encode("pixels");
    const fetchMock = mock((_url: string, init?: RequestInit) => {
      expect(init?.redirect).toBeUndefined();
      return Promise.resolve(new Response(streamOf(payload)));
    });

    const images = await prepareImages({
      node: imageTree("https://anywhere.example.com/a.png"),
      fetch: fetchMock,
    });

    expect(images.map((image) => new Uint8Array(image.data))).toEqual([payload]);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });
});

describe("shared fetchCache policy enforcement", () => {
  test("a cached redirect serves only a caller whose allowUrl accepts where it ended", async () => {
    const entry = "https://allowed.example.com/image.png";
    const destination = "https://other.example.com/image.png";
    const payload = new Uint8Array([1, 2, 3]);
    const fetchMock = mock((url: string) =>
      Promise.resolve(
        url === entry
          ? new Response(null, { status: 302, headers: { location: destination } })
          : new Response(payload),
      ),
    );
    const node = imageTree(entry);
    const fetchCache = new Map<string, Promise<ArrayBuffer>>();
    await prepareImages({ node, fetchCache, fetch: fetchMock, allowUrl: () => true });
    const checked: string[] = [];
    const allowUrl = (url: string) => {
      checked.push(url);
      return url === entry;
    };

    await expect(prepareImages({ node, fetchCache, fetch: fetchMock, allowUrl })).rejects.toThrow(
      "URL blocked by allowUrl policy",
    );
    expect(checked).toEqual([entry, destination, entry, destination]);
    expect(fetchMock).toHaveBeenCalledTimes(3);

    const images = await prepareImages({
      node,
      fetchCache,
      fetch: fetchMock,
      allowUrl: () => true,
    });
    expect(images.map((image) => new Uint8Array(image.data))).toEqual([payload]);
    expect(fetchMock).toHaveBeenCalledTimes(3);
  });

  test("a cache hit re-runs a stricter maxBytes and keeps the entry reusable", async () => {
    const fetchMock = mock(() => Promise.resolve(new Response(streamOf(new Uint8Array(60)))));
    const fetchCache = new Map<string, Promise<ArrayBuffer>>();
    const node = imageTree("https://example.com/cached.png");

    await prepareImages({ node, fetchCache, fetch: fetchMock, maxBytes: 100 });

    await expect(
      prepareImages({ node, fetchCache, fetch: fetchMock, maxBytes: 50 }),
    ).rejects.toThrow(/exceeds 50 bytes/);

    const images = await prepareImages({ node, fetchCache, fetch: fetchMock, maxBytes: 100 });

    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(images.map((image) => image.data.byteLength)).toEqual([60]);
  });

  test("a cache hit re-runs a stricter allowUrl and keeps the entry reusable", async () => {
    const payload = new TextEncoder().encode("pixels");
    const fetchMock = mock(() => Promise.resolve(new Response(streamOf(payload))));
    const fetchCache = new Map<string, Promise<ArrayBuffer>>();
    const node = imageTree("https://allowed.example.com/cached.png");

    await prepareImages({ node, fetchCache, fetch: fetchMock, allowUrl: () => true });

    await expect(
      prepareImages({ node, fetchCache, fetch: fetchMock, allowUrl: () => false }),
    ).rejects.toThrow(/blocked by allowUrl/);

    const images = await prepareImages({
      node,
      fetchCache,
      fetch: fetchMock,
      allowUrl: () => true,
    });

    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(images.map((image) => new Uint8Array(image.data))).toEqual([payload]);
  });

  test("an entry fetched without allowUrl is still checked against its entry url", async () => {
    const fetchMock = mock(() => Promise.resolve(new Response(new Uint8Array(8))));
    const fetchCache = new Map<string, Promise<ArrayBuffer>>();
    const node = imageTree("http://169.254.169.254/meta.png");

    await prepareImages({ node, fetchCache, fetch: fetchMock });

    await expect(
      prepareImages({
        node,
        fetchCache,
        fetch: fetchMock,
        allowUrl: (url) => new URL(url).hostname === "allowed.example.com",
      }),
    ).rejects.toThrow(/blocked by allowUrl/);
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

describe("the URL a request is made for", () => {
  const png = () => Promise.resolve(new Response(new Uint8Array([1])));

  test.each([
    ["https://example.com/public/../private/a.png", "https://example.com/private/a.png"],
    ["https://EXAMPLE.com:443", "https://example.com/"],
    ["https://example.com/a b.png", "https://example.com/a%20b.png"],
    ["/public/%2e%2e/private/a.png", "/private/a.png"],
    ["//example.com/public/../a.png", "//example.com/a.png"],
    ["relative/a.png", "relative/a.png"],
    ["img/../private/a.png", "private/a.png"],
    ["../a/./b.png", "../a/b.png"],
    ["a\\..\\..\\b.png", "../b.png"],
    [".\ta/.\n./b.png", "b.png"],
    ["a/..//b.png", ".//b.png"],
    ["a/../c:d.png", "./c:d.png"],
    ["a/..", "./"],
    ["a/../..", "../"],
    ["?size=1", "?size=1"],
  ])("%s is asked about and fetched as %s", async (written, requested) => {
    const fetchMock = mock((_url: string) => png());
    const allowUrl = mock((_url: string) => true);

    await fetchOk(written, { fetch: fetchMock, allowUrl });

    expect(allowUrl.mock.calls).toEqual([[requested]]);
    expect(fetchMock.mock.calls[0]?.[0]).toBe(requested);
  });

  test("an address that does not parse is asked about as written", async () => {
    const fetchMock = mock(png);

    await expect(
      prepareImages({
        node: imageTree("https://[broken"),
        fetch: fetchMock,
        allowUrl: (url) => new URL(url).hostname === "example.com",
      }),
    ).rejects.toThrow();
    expect(fetchMock).not.toHaveBeenCalled();
  });

  test("an image keeps the src the document wrote", async () => {
    const written = "https://example.com/a b.png";
    const fetchMock = mock((_url: string) => png());

    const images = await prepareImages({ node: imageTree(written), fetch: fetchMock });

    expect(fetchMock.mock.calls[0]?.[0]).toBe("https://example.com/a%20b.png");
    expect(images.map((image) => image.src)).toEqual([written]);
  });
});
