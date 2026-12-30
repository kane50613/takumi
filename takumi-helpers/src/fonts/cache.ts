import { type FetchOptions, shownUrl } from "../fetch";
import { fetchDownload } from "../fetch/bytes";
import type { MemoryStore } from "../fetch/store";

const chromeUserAgent =
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

const maxCssBytes = 2 * 1024 * 1024;

/** css2 answers a current browser with `woff2` files, so every stylesheet request claims to be one. */
const stylesheetInit: RequestInit = { headers: { "User-Agent": chromeUserAgent } };

/** A cache of stylesheet text by URL. */
export type StylesheetCache = Pick<Map<string, Promise<string>>, "get" | "set" | "delete">;

// A caller's cache holds only text. Keep its base for as long as that entry lives.
const bases = new WeakMap<Promise<string>, string>();

type Stylesheet = { css: string; base?: string };

function readStylesheet(url: string, options: FetchOptions & { store: MemoryStore | null }) {
  return fetchDownload(url, { ...options, init: stylesheetInit }, maxCssBytes).then(
    ({ bytes, url: base }) => ({ css: new TextDecoder().decode(bytes), base }),
  );
}

/**
 * Fetches a font stylesheet through `store`. A `cache` of stylesheet text takes its place, unless
 * a `signal` or `allowUrl` is set.
 */
export function loadFontStylesheet(
  url: string,
  options: FetchOptions & { cache?: StylesheetCache; store: MemoryStore | null },
): Promise<Stylesheet> {
  options.signal?.throwIfAborted();

  const cache = options.cache;

  if (!cache) {
    return readStylesheet(url, options);
  }

  if (options.signal || options.allowUrl) {
    return readStylesheet(url, { ...options, store: null });
  }

  const cached = cache.get(url);

  if (cached) {
    return cached.then((css) => {
      const maxBytes = options.maxBytes ?? maxCssBytes;

      if (new TextEncoder().encode(css).byteLength > maxBytes) {
        throw new Error(`Response exceeds ${maxBytes} bytes fetching ${shownUrl(url)}`);
      }

      return { css, base: bases.get(cached) };
    });
  }

  const stylesheet = readStylesheet(url, { ...options, store: null });
  const pending = stylesheet.then(({ css, base }) => {
    bases.set(pending, base);

    return css;
  });

  cache.set(url, pending);
  pending.catch(() => {
    if (cache.get(url) === pending) {
      cache.delete(url);
    }
  });

  return stylesheet;
}
