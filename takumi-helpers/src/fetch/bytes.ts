import { defaultMaxFetchBytes, fetchBody, type FetchOptions } from "../fetch";
import { fetchStored, type MemoryStore } from "./store";

/**
 * Fetches `url`'s body, rejecting past `options.maxBytes`, else past `fallbackMaxBytes`. With a
 * `store`, it reads and keeps the body there.
 */
export function fetchBytes(
  url: string,
  options: FetchOptions & { init?: RequestInit; store?: MemoryStore | null },
  fallbackMaxBytes: number = defaultMaxFetchBytes,
): Promise<ArrayBuffer> {
  const maxBytes = options.maxBytes ?? fallbackMaxBytes;

  if (options.store) {
    return fetchStored(url, options, options.store, maxBytes);
  }

  return fetchBody(url, options, maxBytes).then(({ bytes }) => bytes);
}
