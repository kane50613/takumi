import {
  fetchFollowed,
  type FetchLike,
  type FetchOptions,
  readBodyLimited,
  UrlBlockedError,
} from "../fetch";
import type { CacheKindStats } from "../types";

/** Bytes a store keeps for the URL they were requested at. */
type StoredDownload = {
  bytes: ArrayBuffer;
  /** The URL the bytes came from after redirects, which a later request's `allowUrl` checks. */
  url: string;
};

/** The bytes a {@link MemoryStore} holds unless it is built with another size. */
const defaultMaxStoreBytes = 32 * 1024 * 1024;

/** What a store does with downloads: keep one for a URL, and hand it back. */
export type DownloadStore = Pick<MemoryStore, "get" | "set">;

/**
 * Downloads in memory by the URL they were requested at, dropping the ones used least recently
 * once it holds more than `maxBytes`. Sizes are estimates that add two bytes for each character of
 * the URLs to the bytes.
 *
 * @internal
 */
export class MemoryStore {
  constructor(private maxBytes: number = defaultMaxStoreBytes) {}

  private readonly entries = new Map<string, { download: StoredDownload; bytes: number }>();
  private current = 0;
  private hits = 0;
  private misses = 0;
  private evictions = 0;

  get(url: string): StoredDownload | undefined {
    const entry = this.entries.get(url);

    if (!entry) {
      this.misses++;

      return undefined;
    }

    this.hits++;
    this.entries.delete(url);
    this.entries.set(url, entry);

    return entry.download;
  }

  set(url: string, download: StoredDownload): void {
    this.delete(url);

    const bytes = download.bytes.byteLength + (url.length + download.url.length) * 2;

    if (bytes > this.maxBytes) {
      return;
    }

    this.entries.set(url, { download, bytes });
    this.current += bytes;
    this.evictOverflow();
  }

  /** Holds at most `maxBytes` from now on, dropping the downloads used least recently to fit. */
  resize(maxBytes: number): void {
    this.maxBytes = maxBytes;
    this.evictOverflow();
  }

  /** Drops every download. */
  clear(): void {
    this.entries.clear();
    this.current = 0;
  }

  /** What the store holds and how its lookups went. */
  stats(): CacheKindStats {
    return {
      current: this.current,
      hits: this.hits,
      misses: this.misses,
      evictions: this.evictions,
    };
  }

  private evictOverflow() {
    for (const oldest of this.entries.keys()) {
      if (this.current <= this.maxBytes) {
        break;
      }

      this.delete(oldest);
      this.evictions++;
    }
  }

  private delete(url: string) {
    const entry = this.entries.get(url);

    if (entry) {
      this.current -= entry.bytes;
      this.entries.delete(url);
    }
  }
}

/** The process's one download store, and what tells apart the `fetch` functions it serves. */
type DownloadsState = {
  store: MemoryStore;
  scopes: WeakMap<FetchLike, number>;
  /** The scope the next `fetch` function gets. */
  nextScope: number;
  /** The bytes the store keeps when `downloads.configure` sets no size, which a binding may lower. */
  defaultBytes: number;
  /** Whether `downloads.configure` set the size, which a binding's default leaves alone. */
  configured: boolean;
};

/**
 * Shared through the global object, since each takumi package bundles its own copy of this module
 * and every copy has to fill and count the same store.
 */
const stateKey = Symbol.for("takumi.downloads");

function isDownloadsState(value: unknown): value is DownloadsState {
  return typeof value === "object" && value !== null && "store" in value && "scopes" in value;
}

function downloadsState(): DownloadsState {
  const shared: unknown = Reflect.get(globalThis, stateKey);

  if (isDownloadsState(shared)) {
    return shared;
  }

  const state: DownloadsState = {
    store: new MemoryStore(),
    scopes: new WeakMap(),
    nextScope: 0,
    defaultBytes: defaultMaxStoreBytes,
    configured: false,
  };

  Reflect.set(globalThis, stateKey, state);

  return state;
}

/**
 * The store downloads made with `fetch` go through. Every `fetch` shares the process's one store,
 * under keys of its own, since a custom `fetch` can answer the same URL differently.
 *
 * @internal
 */
export function defaultStore(fetch: FetchLike = globalThis.fetch): DownloadStore {
  const state = downloadsState();
  let scope = state.scopes.get(fetch);

  if (scope === undefined) {
    scope = state.nextScope++;
    state.scopes.set(fetch, scope);
  }

  const key = (url: string) => `${scope} ${url}`;

  return {
    get: (url) => state.store.get(key(url)),
    set: (url, download) => state.store.set(key(url), download),
  };
}

/** The options for the store downloads go through. */
export type DownloadsOptions = {
  /**
   * The bytes the store keeps, shared by every `fetch` function. `0` keeps nothing.
   * @default 32 MiB, 16 MiB with WebAssembly
   */
  maxBytes?: number;
};

/** The store fonts, images, and style sheets fetched by URL go through, shared by the process. */
export const downloads: {
  /** Sets the bytes the store keeps, dropping the downloads used least recently to fit. */
  configure(options: DownloadsOptions): void;
  /** What the store holds and how often renders found a download in it. */
  stats(): CacheKindStats;
  /** Drops every download. */
  clear(): void;
} = {
  configure({ maxBytes }: DownloadsOptions): void {
    if (maxBytes !== undefined && !(maxBytes >= 0)) {
      throw new RangeError(`\`downloads.maxBytes\` must be a number from 0, got ${maxBytes}`);
    }

    const state = downloadsState();

    state.configured = maxBytes !== undefined;
    state.store.resize(maxBytes ?? state.defaultBytes);
  },
  stats: (): CacheKindStats => downloadsState().store.stats(),
  clear: (): void => downloadsState().store.clear(),
};

/**
 * Sets the bytes the store keeps unless `downloads.configure` already did, for a binding whose
 * host has less memory.
 *
 * @internal
 */
export function defaultDownloadsBytes(maxBytes: number): void {
  const state = downloadsState();

  state.defaultBytes = maxBytes;

  if (!state.configured) {
    state.store.resize(maxBytes);
  }
}

/**
 * Fetches `url` through `store`. A kept download serves the request when its `allowUrl` accepts
 * the URL the bytes came from, and a request it refuses fetches again without dropping it.
 */
export async function fetchStored(
  url: string,
  options: FetchOptions & { init?: RequestInit },
  store: DownloadStore,
  maxBytes: number,
): Promise<ArrayBuffer> {
  if (options.allowUrl && !options.allowUrl(url)) {
    throw new UrlBlockedError(url);
  }

  options.signal?.throwIfAborted();

  const stored = store.get(url);

  if (stored && (!options.allowUrl || options.allowUrl(stored.url))) {
    if (stored.bytes.byteLength > maxBytes) {
      throw new Error(`Response exceeds ${maxBytes} bytes`);
    }

    return stored.bytes;
  }

  const followed = await fetchFollowed(url, options);
  const bytes = await readBodyLimited(followed.response, maxBytes);

  store.set(url, { bytes, url: followed.url });

  return bytes;
}
