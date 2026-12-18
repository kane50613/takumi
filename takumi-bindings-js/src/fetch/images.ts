import type { FetchOptions } from "../fetch";
import { isEmojiImageUrl } from "../emoji";
import { fetchBytes } from "./bytes";
import { defaultStore, type MemoryStore } from "./store";

/** A fetched image entry: its source URL and raw bytes. */
export interface FetchedImage {
  src: string;
  data: ArrayBuffer;
}

/** Whether `value` is an `http:` or `https:` URL, the only kind fetched without a custom `fetch`. */
function isRemoteUrl(value: string): boolean {
  return /^https?:\/\//i.test(value);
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
export type FetchImagesOptions<T extends { src: string } = FetchedImage> = FetchOptions & {
  /** Image URLs to fetch. A relative one is fetched only through a custom `fetch`, which can resolve it. */
  urls?: Iterable<string>;
  /** Entries to use as they are; their URLs are not fetched. */
  sources?: T[];
  /** Throw on any fetch failure; if `false`, failed URLs are dropped. @default true */
  throwOnError?: boolean;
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
  const missing = [...new Set(urls)].filter(
    (url) => !provided.has(url) && (fetch !== undefined || isRemoteUrl(url)),
  );
  const fetchOptions: FetchOptions = { fetch, timeout, signal, maxBytes, allowUrl };

  return {
    provided: [...provided.values()],
    tasks: missing.map((src) => ({
      src,
      fetched: fetchBytes(src, { ...fetchOptions, store: storeFor(src, { store, fetch }) }).then(
        (data) => ({ src, data }),
      ),
    })),
  };
}
