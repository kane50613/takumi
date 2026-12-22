import { describe, expect, mock, test } from "bun:test";
import { defaultDownloadsBytes, defaultStore, downloads, MemoryStore } from "../src/fetch/store";
import { fetchImages } from "../src/fetch/images";
import { fontFromUrl } from "../src/fonts";

const ok = (body: string) => new Response(new TextEncoder().encode(body));
const text = (data: ArrayBuffer) => new TextDecoder().decode(data);

describe("MemoryStore", () => {
  test("drops the downloads used least recently past its size", () => {
    const store = new MemoryStore(300);
    const download = (url: string) => ({ bytes: new ArrayBuffer(100), url });

    store.set("a", download("a"));
    store.set("b", download("b"));
    store.get("a");
    store.set("c", download("c"));

    expect(store.get("a")).toBeDefined();
    expect(store.get("b")).toBeUndefined();
    expect(store.get("c")).toBeDefined();
  });

  test("counts hits, misses, and the downloads it drops to fit", () => {
    const store = new MemoryStore(250);
    const download = (url: string) => ({ bytes: new ArrayBuffer(100), url });

    store.set("a", download("a"));
    store.get("a");
    store.get("b");
    store.set("b", download("b"));
    store.set("c", download("c"));

    expect(store.stats()).toEqual({ current: 208, hits: 1, misses: 1, evictions: 1 });
  });

  test("shrinking drops the downloads used least recently, and clearing drops them all", () => {
    const store = new MemoryStore();
    const download = (url: string) => ({ bytes: new ArrayBuffer(100), url });

    store.set("a", download("a"));
    store.set("b", download("b"));
    store.resize(150);

    expect(store.get("a")).toBeUndefined();
    expect(store.get("b")).toBeDefined();

    store.clear();

    expect(store.stats().current).toBe(0);
  });

  test("keeps nothing at a size of 0", () => {
    const store = new MemoryStore(0);

    store.set("a", { bytes: new ArrayBuffer(1), url: "a" });

    expect(store.get("a")).toBeUndefined();
  });
});

describe("download store", () => {
  const url = "https://example.com/a.png";
  const urls = [url];

  test("serves later requests from the store", async () => {
    const fetch = mock((requested: string) => Promise.resolve(ok(requested)));
    const store = new MemoryStore();

    for (let call = 0; call < 3; call++) {
      await fetchImages({ urls, fetch, store });
    }

    expect(fetch).toHaveBeenCalledTimes(1);
  });

  test("a null store keeps nothing, emoji included", async () => {
    const emoji = "https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.2/assets/svg/1f9ea.svg";
    const fetch = mock((requested: string) => Promise.resolve(ok(requested)));

    for (let call = 0; call < 2; call++) {
      await fetchImages({ urls: [url, emoji], fetch, store: null });
    }

    expect(fetch).toHaveBeenCalledTimes(4);
  });

  test("a failed download is not kept, and a later request fetches again", async () => {
    let attempt = 0;
    const fetch = mock((requested: string) =>
      Promise.resolve(++attempt === 1 ? new Response(null, { status: 404 }) : ok(requested)),
    );
    const store = new MemoryStore();

    const { failed } = await fetchImages({ urls, fetch, store });

    expect(String(failed[0]?.error)).toContain("HTTP 404");
    expect(store.get(url)).toBeUndefined();
    expect((await fetchImages({ urls, fetch, store })).images).toHaveLength(1);
    expect(fetch).toHaveBeenCalledTimes(2);
  });

  test("a stored redirect serves only callers whose allowUrl accepts where it ended", async () => {
    const entry = "https://allowed.example.com/image.png";
    const destination = "https://other.example.com/image.png";
    const fetch = mock((requested: string) =>
      Promise.resolve(
        requested === entry
          ? new Response(null, { status: 302, headers: { location: destination } })
          : ok("redirected"),
      ),
    );
    const store = new MemoryStore();
    const entryOnly = (requested: string) => requested === entry;
    const load = (allowUrl: (url: string) => boolean) =>
      fetchImages({ urls: [entry], fetch, store, allowUrl });

    await load(() => true);
    expect(store.get(entry)?.url).toBe(destination);

    expect(String((await load(entryOnly)).failed[0]?.error)).toContain(
      "URL blocked by allowUrl policy",
    );
    expect(fetch).toHaveBeenCalledTimes(3);

    expect((await load(() => true)).images.map((image) => text(image.data))).toEqual([
      "redirected",
    ]);
    expect(fetch).toHaveBeenCalledTimes(3);
  });

  test("fontFromUrl keeps the font in the store of its fetch", async () => {
    const fetch = mock((requested: string) => Promise.resolve(ok(requested)));
    const font = "https://example.com/font.woff2";

    await fontFromUrl(font, { fetch }).data();
    await fontFromUrl(font, { fetch }).data();

    expect(fetch).toHaveBeenCalledTimes(1);
    expect(defaultStore(fetch).get(font)?.url).toBe(font);
  });
});

describe("downloads", () => {
  const download = (url: string) => ({ bytes: new ArrayBuffer(100), url });

  test("every fetch shares one store, under keys of its own", () => {
    const first = defaultStore(() => Promise.resolve(ok("")));
    const second = defaultStore(() => Promise.resolve(ok("")));

    downloads.clear();
    first.set("u", download("from first"));

    expect(second.get("u")).toBeUndefined();
    expect(first.get("u")?.url).toBe("from first");
    expect(downloads.stats().current).toBeGreaterThan(100);

    downloads.clear();

    expect(downloads.stats().current).toBe(0);
  });

  test("a size that is no count of bytes changes nothing", () => {
    downloads.configure({ maxBytes: 1000 });

    for (const maxBytes of [Number.NaN, -1]) {
      expect(() => downloads.configure({ maxBytes })).toThrow("downloads.maxBytes");
    }

    const store = defaultStore();

    store.set("kept", download("kept"));
    store.set("too large", { bytes: new ArrayBuffer(2000), url: "too large" });

    expect(store.get("kept")).toBeDefined();
    expect(store.get("too large")).toBeUndefined();

    downloads.configure({});
  });

  test("a binding's default leaves a configured size alone", () => {
    const store = defaultStore();

    downloads.configure({ maxBytes: 1000 });
    defaultDownloadsBytes(0);
    store.set("kept", download("kept"));

    expect(store.get("kept")).toBeDefined();

    downloads.configure({});
  });

  test("an omitted size takes the binding's default", () => {
    const store = defaultStore();

    defaultDownloadsBytes(100);
    downloads.configure({});
    store.set("large", download("large"));

    expect(store.get("large")).toBeUndefined();

    defaultDownloadsBytes(32 * 1024 * 1024);
  });
});
