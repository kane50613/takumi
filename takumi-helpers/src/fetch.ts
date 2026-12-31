import { FetchDeadline } from "./fetch/deadline";
import type { DownloadTotal } from "./fetch/total";

const maxRedirectHops = 5;
const redirectStatuses = new Set([301, 302, 303, 307, 308]);
const maxFetchAttempts = 3;
const maxRetryDelay = 1000;
const retryableStatuses = new Set([408, 429, 500, 502, 503, 504]);
export const defaultMaxFetchBytes: number = 32 * 1024 * 1024;

export type FetchLike = (input: string, init?: RequestInit) => Promise<Response>;

export type FetchOptions = {
  /** Custom fetch implementation. @default globalThis.fetch */
  fetch?: FetchLike;
  /** Total request timeout, including retries; `0` or negative disables it. @default 30000 */
  timeout?: number;
  /** Caller abort signal, combined with the timeout. */
  signal?: AbortSignal;
  /** Reject bodies larger than this many bytes. @default 33554432 (32 MiB) */
  maxBytes?: number;
  /**
   * Return false to skip fetching a URL (e.g. SSRF allowlist). It receives the URL as the request
   * is made, normalized the way `new URL(url).href` writes it.
   */
  allowUrl?: (url: string) => boolean;
};

const shownDataUrlLength = 64;

/**
 * `url` as an error prints it, without credentials, query, or fragment, and with a `data:` URL cut short.
 *
 * @internal
 */
export function shownUrl(url: string): string {
  const address = url.replace(/[?#].*$/s, "");
  const normalized = address.replace(/[\t\n\r]/g, "");
  const safe = withoutCredentials(normalized);
  const shown = safe === normalized ? address : safe;
  return /^\s*(?:[a-z][a-z\d+.-]*:\s*)*data:/i.test(safe) && shown.length > shownDataUrlLength
    ? `${shown.slice(0, shownDataUrlLength)}…`
    : shown;
}

/** Drops what stands before an `@` where an authority can start: after the first two slashes or a special scheme. */
function withoutCredentials(address: string): string {
  let opened = false;
  let passed = false;
  return address.replace(/[/\\]+|[^/\\]+/g, (piece) => {
    if (/^[/\\]/.test(piece)) {
      opened ||= !passed && piece.length === 2;
      return piece;
    }
    const scheme = /(?:https?|wss?|ftp):/i.exec(piece);
    const start = opened ? 0 : scheme ? scheme.index + scheme[0].length : piece.length;
    const at = piece.lastIndexOf("@");
    passed ||= opened;
    opened = /(?:https?|wss?|ftp):$/i.test(piece);
    return at > start ? piece.slice(0, start) + piece.slice(at + 1) : piece;
  });
}

/**
 * Runs a download of `url`. A caller's abort rejects with its reason, and any other error names
 * the URL, keeping its name. Renders that share a download share its error, so it names the URL
 * they asked for, also after a redirect.
 *
 * @internal
 */
export async function namingUrl<T>(
  url: string,
  options: FetchOptions & { init?: RequestInit },
  run: () => Promise<T>,
): Promise<T> {
  try {
    return await run();
  } catch (cause) {
    options.signal?.throwIfAborted();
    options.init?.signal?.throwIfAborted();

    const shown = shownUrl(url);
    const suffix = ` fetching ${shown}`;
    const thrown = cause instanceof Error ? cause.message : cause;
    const reason = typeof thrown === "string" ? thrown : "Unknown error";

    if (cause instanceof Error && reason.endsWith(suffix)) {
      throw cause;
    }

    const Kind = cause instanceof TypeError ? TypeError : Error;
    const error = new Kind(reason.replaceAll(url, () => shown) + suffix, { cause });

    if (cause instanceof Error) {
      error.name = cause.name;
    }

    throw error;
  }
}

/** Stands for the origin of a URL written without one. */
const placeholderOrigin = "http://placeholder.invalid";
/** A segment of the directory a relative address is resolved in, which no address names. */
const placeholderSegment = "~takumi~";

/** `url` as a request reads it. A relative address stays relative. */
function requestUrl(url: string): string {
  try {
    return new URL(url).href;
  } catch {
    return relativeRequestUrl(url);
  }
}

/** `url`, which names no scheme, as any base reads it. One that does not parse stays as written. */
function relativeRequestUrl(url: string): string {
  // Deep enough that no `..` of `url` reaches past it.
  const depth = url.split(/[/\\]/).length;
  const directory = `${placeholderSegment}/`.repeat(depth);
  let parsed: URL;

  try {
    parsed = new URL(url, `${placeholderOrigin}/${directory}`);
  } catch {
    return url;
  }

  if (parsed.origin !== placeholderOrigin) {
    return parsed.href.slice(parsed.protocol.length);
  }

  const tail = parsed.href.slice(parsed.origin.length);
  // The URL standard drops tabs and newlines anywhere, and controls and spaces in front.
  const written = url.replace(/[\t\n\r]/g, "").replace(/^[\0- ]+/, "");

  if (/^[/\\]/.test(written)) {
    return tail;
  }

  const segments = parsed.pathname.slice(1).split("/");
  let kept = 0;

  while (kept < depth && kept < segments.length - 1 && segments[kept] === placeholderSegment) {
    kept++;
  }

  const path = segments.slice(kept).join("/");
  const rest = tail.slice(parsed.pathname.length);

  if (kept < depth) {
    return "../".repeat(depth - kept) + path + rest;
  }

  // Without `./`, these would read as this document, a path from the root, or a scheme.
  const ambiguous = path === "" ? /^[^?#]/.test(written) : /^(\/|[^/]*:)/.test(path);

  return (ambiguous ? "./" : "") + path + rest;
}

/**
 * The URL to request for `url`, which everything about the request reads. Throws unless `allowUrl`
 * lets it be fetched.
 *
 * @internal
 */
export function allowedUrl(url: string, allowUrl: FetchOptions["allowUrl"]): string {
  const request = requestUrl(url);

  if (allowUrl && !allowUrl(request)) {
    throw new Error(`URL blocked by allowUrl policy: ${shownUrl(request)}`);
  }

  return request;
}

/** Symbols are shared by name, so a second copy of this module reads them too. */
const sourceUrlKey = Symbol.for("takumi.sourceUrl");

export function withSourceUrl<T extends object>(value: T, url: string): T {
  Object.defineProperty(value, sourceUrlKey, { value: url });
  return value;
}

/**
 * The URL of a download function, or the URL downloaded bytes came from after redirects.
 *
 * @internal
 */
export function sourceUrlOf(value: unknown): string | undefined {
  return value !== null &&
    (typeof value === "object" || typeof value === "function") &&
    sourceUrlKey in value
    ? String(value[sourceUrlKey])
    : undefined;
}

/**
 * Whether `allowUrl` lets a render use a kept resource that came from `sourceUrl`. One that was not
 * downloaded has none.
 *
 * @internal
 */
export function mayUse(sourceUrl: string | undefined, allowUrl: FetchOptions["allowUrl"]): boolean {
  return !allowUrl || sourceUrl === undefined || allowUrl(sourceUrl);
}

/** The kept `bytes` of `url`, which throws when they are more than `maxBytes`. */
export function withinLimit(bytes: ArrayBuffer, maxBytes: number, url: string): ArrayBuffer {
  if (bytes.byteLength > maxBytes) {
    throw new Error(`Response exceeds ${maxBytes} bytes fetching ${shownUrl(url)}`);
  }

  return bytes;
}

/** Fetches a URL, applying a timeout signal and throwing on a non-OK status. */
export async function fetchOk(
  url: string,
  options: FetchOptions & { init?: RequestInit } = {},
): Promise<Response> {
  return download(url, options, async ({ response }) => response);
}

/** A response, with the URL it came from after redirects. */
type FollowedResponse = { response: Response; url: string };

/** Fetches a URL and reads its response with `read`, as one download. */
async function download<T>(
  url: string,
  options: FetchOptions & { init?: RequestInit },
  read: (followed: FollowedResponse) => Promise<T>,
): Promise<T> {
  const request = new FetchRequest(url, options);

  return namingUrl(request.url, options, async () => read(await request.send()));
}

/**
 * Fetches a URL's body as {@link fetchOk} does, rejecting past `maxBytes`, with the URL it ended
 * at after redirects. The bytes count toward `options.total` as they arrive.
 *
 * @internal
 */
export async function fetchBody(
  url: string,
  options: FetchOptions & { init?: RequestInit; total?: DownloadTotal },
  maxBytes: number,
): Promise<{ bytes: ArrayBuffer; url: string }> {
  return download(url, options, async (followed) => {
    const bytes = await readBodyLimited(followed.response, maxBytes, options.total);

    return { bytes: withSourceUrl(bytes, followed.url), url: followed.url };
  });
}

class FetchRequest {
  readonly url: string;
  private readonly allowUrl: FetchOptions["allowUrl"];
  private readonly fetchImpl: FetchLike;
  private readonly init: RequestInit;

  constructor(url: string, options: FetchOptions & { init?: RequestInit }) {
    this.url = allowedUrl(url, options.allowUrl);
    this.allowUrl = options.allowUrl;
    this.fetchImpl = options.fetch ?? globalThis.fetch;
    this.init = {
      ...options.init,
      signal: new FetchDeadline(options, options.init?.signal).signal,
    };
  }

  async send(): Promise<FollowedResponse> {
    const followed = this.allowUrl
      ? await this.followRedirects(this.allowUrl)
      : await this.attempt(this.url, this.init).then((response) => ({
          response,
          url: response.url || this.url,
        }));
    if (!followed.response.ok) {
      const { body, status, statusText } = followed.response;

      void body?.cancel().catch(() => {});
      throw new Error(`HTTP ${status} ${statusText} fetching ${shownUrl(this.url)}`);
    }
    return followed;
  }

  private async attempt(url: string, init: RequestInit): Promise<Response> {
    const method = init.method?.toUpperCase() ?? "GET";
    const canRetry = method === "GET" || method === "HEAD";
    for (let attempt = 0; ; attempt++) {
      init.signal?.throwIfAborted();
      let delay = 100 * 2 ** attempt;
      try {
        const response = await this.fetchImpl.call(undefined, url, init);
        init.signal?.throwIfAborted();
        if (
          !canRetry ||
          attempt === maxFetchAttempts - 1 ||
          !retryableStatuses.has(response.status)
        ) {
          return response;
        }
        const retryAfter = response.headers.get("retry-after");
        if (retryAfter !== null) {
          const seconds = Number(retryAfter);
          const milliseconds = Number.isFinite(seconds)
            ? seconds * 1000
            : Date.parse(retryAfter) - Date.now();
          if (Number.isFinite(milliseconds)) {
            delay = Math.max(delay, milliseconds);
          }
        }
        if (delay > maxRetryDelay) {
          return response;
        }
        void response.body?.cancel().catch(() => {});
      } catch (error) {
        init.signal?.throwIfAborted();
        if (
          !canRetry ||
          attempt === maxFetchAttempts - 1 ||
          !(error instanceof Error) ||
          (error.name !== "TypeError" && error.name !== "TimeoutError")
        ) {
          throw error;
        }
      }
      await this.wait(delay);
    }
  }

  private wait(delay: number): Promise<void> {
    const signal = this.init.signal;
    signal?.throwIfAborted();
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        signal?.removeEventListener("abort", abort);
        resolve();
      }, delay);
      function abort() {
        clearTimeout(timer);
        reject(signal?.reason);
      }
      signal?.addEventListener("abort", abort, { once: true });
    });
  }

  private async followRedirects(allowUrl: (url: string) => boolean): Promise<FollowedResponse> {
    let current = this.url;
    let init: RequestInit = {
      ...this.init,
      headers: new Headers(this.init.headers),
      redirect: "manual",
    };

    for (let hop = 0; hop < maxRedirectHops; hop++) {
      const response = await this.attempt(current, init);
      const location = response.headers.get("location");

      if (!redirectStatuses.has(response.status) || location === null) {
        return { response, url: current };
      }

      // Cancelling stays pending while a clone of the body is open.
      void response.body?.cancel().catch(() => {});
      const next = redirectTarget(location, current);

      if (!allowUrl(next.href)) {
        throw new Error("URL blocked by allowUrl policy after a redirect");
      }
      if (
        (next.protocol !== "https:" && next.protocol !== "http:") ||
        next.username ||
        next.password
      ) {
        throw new Error("Invalid redirect URL");
      }
      init = FetchRequest.redirectInit(init, response.status, current, next);
      current = next.href;
    }
    throw new Error(`Too many redirects fetching ${shownUrl(this.url)}`);
  }

  // https://fetch.spec.whatwg.org/#http-redirect-fetch
  private static redirectInit(
    init: RequestInit,
    status: number,
    current: string,
    next: URL,
  ): RequestInit {
    if (status !== 303 && init.body instanceof ReadableStream) {
      throw new Error("Cannot replay a streamed request body after a redirect");
    }

    const headers = new Headers(init.headers);
    const method = init.method?.toUpperCase() ?? "GET";
    const changeToGet =
      ((status === 301 || status === 302) && method === "POST") ||
      (status === 303 && method !== "GET" && method !== "HEAD");

    if (changeToGet) {
      for (const header of [
        "content-encoding",
        "content-language",
        "content-location",
        "content-type",
        "content-length",
      ]) {
        headers.delete(header);
      }
    }
    if (new URL(current).origin !== next.origin) {
      for (const header of ["authorization", "proxy-authorization", "cookie", "cookie2"]) {
        headers.delete(header);
      }
    }

    return {
      ...init,
      headers,
      method: changeToGet ? "GET" : init.method,
      body: changeToGet ? undefined : init.body,
    };
  }
}

/** The URL a `location` header names. */
function redirectTarget(location: string, base: string): URL {
  try {
    return new URL(location, base);
  } catch {
    throw new TypeError("Invalid redirect URL");
  }
}

/** Reads a response body, rejecting once it exceeds `maxBytes` (by content-length or streamed size). */
export async function readBodyLimited(
  response: Response,
  maxBytes: number,
  total?: Pick<DownloadTotal, "add">,
): Promise<ArrayBuffer> {
  const declared = Number(response.headers.get("content-length"));
  if (Number.isFinite(declared) && declared > maxBytes) {
    // Cancelling stays pending while a clone of the body is open.
    void response.body?.cancel().catch(() => {});
    throw new Error(`Response exceeds ${maxBytes} bytes (content-length ${declared})`);
  }

  const body = response.body;
  if (!body) {
    return response.arrayBuffer();
  }

  const reader = body.getReader();
  let bytes = new Uint8Array(Number.isFinite(declared) && declared > 0 ? declared : 65_536);
  let length = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) {
      break;
    }

    const offset = length;
    length += value.byteLength;
    try {
      if (length > maxBytes) {
        throw new Error(`Response exceeds ${maxBytes} bytes`);
      }
      total?.add(value.byteLength);
    } catch (error) {
      // Cancelling stays pending while a clone of the body is open.
      void reader.cancel().catch(() => {});
      throw error;
    }
    if (length > bytes.length) {
      const grown = new Uint8Array(Math.max(length, bytes.length * 2));
      grown.set(bytes.subarray(0, offset));
      bytes = grown;
    }
    bytes.set(value, offset);
  }

  return length === bytes.length ? bytes.buffer : bytes.buffer.slice(0, length);
}
