import { defaultMaxFetchBytes, fetchBody, type FetchOptions } from "../fetch";
import { fetchStored, type MemoryStore, type StoredDownload } from "./store";

/**
 * Fetches `url`'s body, rejecting past `options.maxBytes`, else past `fallbackMaxBytes`. With a
 * `store`, it reads and keeps the body there.
 */
export function fetchBytes(
  url: string,
  options: FetchOptions & { init?: RequestInit; store?: MemoryStore | null },
  fallbackMaxBytes: number = defaultMaxFetchBytes,
): Promise<ArrayBuffer> {
  return fetchDownload(url, options, fallbackMaxBytes).then(({ bytes }) => bytes);
}

/** The bytes and the address they came from, also for a cached response. */
export function fetchDownload(
  url: string,
  options: FetchOptions & { init?: RequestInit; store?: MemoryStore | null },
  fallbackMaxBytes: number,
): Promise<StoredDownload> {
  const maxBytes = options.maxBytes ?? fallbackMaxBytes;

  if (options.store) {
    return fetchStored(url, options, options.store, maxBytes);
  }

  return fetchBody(url, options, maxBytes);
}
