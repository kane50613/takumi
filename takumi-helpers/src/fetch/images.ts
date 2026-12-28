import { defaultMaxFetchBytes, fetchBody, type FetchOptions, namingUrl, shownUrl } from "../fetch";
import { isEmojiImageUrl } from "../emoji-set";
import type { FetchedImage, ImageFetchCache, PrepareImagesOptions } from "../images";
import { fetchBytes } from "./bytes";
import { FetchDeadline } from "./deadline";
import { defaultStore, type MemoryStore } from "./store";

/** Whether `value` is an `http:` or `https:` URL, the only kind fetched without a custom `fetch`. */
export function isRemoteUrl(value: string): boolean {
  return /^https?:\/\//i.test(value);
}

const asciiWhitespace = "\t\n\f\r ";

/** `url` without the ASCII whitespace around it, which the URL standard does not read. */
export function stripAsciiWhitespace(url: string): string {
  let start = 0;
  let end = url.length;

  while (start < end && asciiWhitespace.includes(url.charAt(start))) {
    start++;
  }
  while (end > start && asciiWhitespace.includes(url.charAt(end - 1))) {
    end--;
  }

  return url.slice(start, end);
}

/** A remote `url` without its fragment, which no request sends. */
function withoutFragment(url: string): string {
  return isRemoteUrl(url) ? url.replace(/#.*$/s, "") : url;
}

/** The URL each download a `fetchCache` keeps came from after redirects. */
const finalUrls = new WeakMap<Promise<ArrayBuffer>, string>();

/**
 * Fetches `url` through a deprecated `fetchCache`, which keeps the pending download by URL. A kept
 * download serves the request when its `allowUrl` accepts the URL the bytes came from, and a request
 * it refuses fetches again without dropping it.
 */
async function fetchCached(
  url: string,
  options: FetchOptions,
  fetchCache: ImageFetchCache,
): Promise<ArrayBuffer> {
  if (options.allowUrl && !options.allowUrl(url)) {
    throw new Error(`URL blocked by allowUrl policy: ${shownUrl(url)}`);
  }

  const maxBytes = options.maxBytes ?? defaultMaxFetchBytes;
  const cached = fetchCache.get(url);

  if (cached) {
    const data = await namingUrl(url, options, () => new FetchDeadline(options).waitFor(cached));

    if (options.allowUrl && !options.allowUrl(finalUrls.get(cached) ?? url)) {
      return fetchBytes(url, options);
    }

    if (data.byteLength > maxBytes) {
      throw new Error(`Response exceeds ${maxBytes} bytes fetching ${shownUrl(url)}`);
    }

    return data;
  }

  const download: Promise<ArrayBuffer> = fetchBody(url, options, maxBytes).then((body) => {
    finalUrls.set(download, body.url);

    return body.bytes;
  });

  fetchCache.set(url, download);

  return download.catch((error) => {
    fetchCache.delete(url);
    throw error;
  });
}

/**
 * The store that keeps `url`: `store` when the caller gives one, or else the default store for an
 * emoji SVG, which providers serve at stable URLs.
 */
function storeFor(
  url: string,
  { store, fetch }: Pick<FetchImagesOptions, "store" | "fetch">,
): MemoryStore | null {
  if (store !== undefined) {
    return store;
  }

  return isEmojiImageUrl(url) ? defaultStore(fetch) : null;
}

/**
 * An image URL a fetch left out, and why.
 *
 * @internal
 */
export type FailedImage = { src: string; error: unknown };

/**
 * How {@link fetchImages} fetches.
 *
 * @internal
 */
export type FetchImagesOptions<T extends { src: string } = FetchedImage> = Omit<
  PrepareImagesOptions<T>,
  "node"
> & {
  /**
   * The store that keeps the downloaded bytes. `null` keeps none. Left out, emoji SVGs go to a
   * store for each `fetch` function, 32 MiB at most, and other images to none.
   */
  store?: MemoryStore | null;
  /**
   * The `src` of the images drawn in place of glyphs. One that fails to fetch is left out without
   * rejecting the render, and its cluster falls back to the fonts.
   */
  graphemeImages?: ReadonlySet<string>;
};

/** Whether a failed fetch of `src` leaves the image out instead of rejecting the render. */
function isOptional(src: string, graphemeImages: ReadonlySet<string> | undefined): boolean {
  return isEmojiImageUrl(src) || (graphemeImages?.has(src) ?? false);
}

/**
 * Fetches each of `urls` not already in `sources`, returning the entries with `sources` first.
 *
 * @internal
 */
export async function fetchImages<T extends { src: string } = FetchedImage>({
  throwOnError = true,
  ...options
}: FetchImagesOptions<T>): Promise<(T | FetchedImage)[]> {
  if (!throwOnError) {
    return (await fetchImagesSettled(options)).images;
  }

  const { provided, tasks } = startFetches(options);
  const optional = fulfilled(tasks.filter(({ src }) => isOptional(src, options.graphemeImages)));
  const fetched = await Promise.all(
    tasks
      .filter(({ src }) => !isOptional(src, options.graphemeImages))
      .map(({ fetched }) => fetched),
  );
  const optionalFetched = await optional;

  options.signal?.throwIfAborted();

  return [...provided, ...fetched, ...optionalFetched];
}

/** The images of the `tasks` that fetch, leaving out the ones that fail. */
async function fulfilled(tasks: ImageFetch[]): Promise<FetchedImage[]> {
  return (await Promise.allSettled(tasks.map(({ fetched }) => fetched))).flatMap((result) =>
    result.status === "fulfilled" ? [result.value] : [],
  );
}

/**
 * Fetches as {@link fetchImages} does with `throwOnError: false`, also returning the URLs it left out
 * other than emoji and grapheme images.
 *
 * @internal
 */
export async function fetchImagesSettled<T extends { src: string } = FetchedImage>(
  options: Omit<FetchImagesOptions<T>, "throwOnError">,
): Promise<{ images: (T | FetchedImage)[]; failed: FailedImage[] }> {
  const { provided, tasks } = startFetches(options);
  const settled = await Promise.all(
    tasks.map(({ src, fetched }) =>
      fetched.then(
        (image) => ({ image }),
        (error: unknown) => ({ failure: { src, error } }),
      ),
    ),
  );

  options.signal?.throwIfAborted();

  return {
    images: [...provided, ...settled.flatMap((result) => ("image" in result ? result.image : []))],
    failed: settled.flatMap((result) =>
      "failure" in result && !isOptional(result.failure.src, options.graphemeImages)
        ? result.failure
        : [],
    ),
  };
}

/** A started fetch of the image at `src`. */
type ImageFetch = { src: string; fetched: Promise<FetchedImage> };

/** Starts fetching each of `urls` not already in `sources`, with the `sources` to put first. */
function startFetches<T extends { src: string }>({
  urls = [],
  sources = [],
  fetchCache,
  store,
  fetch,
  timeout,
  signal,
  maxBytes,
  allowUrl,
}: Omit<FetchImagesOptions<T>, "throwOnError">): {
  provided: T[];
  tasks: ImageFetch[];
} {
  const provided = new Map(sources.map((image) => [image.src, image]));
  const registered = new Set(sources.map((image) => stripAsciiWhitespace(image.src)));
  const missing = [...new Set(urls)].filter(
    (url) =>
      !registered.has(stripAsciiWhitespace(url)) && (fetch !== undefined || isRemoteUrl(url)),
  );
  const fetchOptions: FetchOptions = { fetch, timeout, signal, maxBytes, allowUrl };
  const downloads = new Map<string, Promise<ArrayBuffer>>();
  const download = (src: string): Promise<ArrayBuffer> => {
    const resource = withoutFragment(src);
    const started = downloads.get(resource);

    if (started) {
      return started;
    }

    const data = fetchCache
      ? fetchCached(src, fetchOptions, fetchCache)
      : fetchBytes(src, { ...fetchOptions, store: storeFor(src, { store, fetch }) });

    downloads.set(resource, data);

    return data;
  };

  return {
    provided: [...provided.values()],
    tasks: missing.map((src) => ({
      src,
      fetched: download(src).then((data) => ({ src, data })),
    })),
  };
}
