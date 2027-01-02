export type { TakumiWarning } from "@takumi-rs/bindings-js";
import { warnUnknownOptions } from "@takumi-rs/bindings-js";
import { imageResponseOptionNames, renderOptionHints } from "../options";
import { renderImage, type RenderInput, type RenderOptions } from "../render";

export type ImageResponseResult = Response & {
  readonly ready: Promise<void>;
};

export type ImageResponseOptions = RenderOptions &
  ResponseInit & {
    onError?: (error: unknown) => void | Promise<void>;
  };

const contentTypeMap: Record<NonNullable<RenderOptions["format"]>, string> = {
  png: "image/png",
  jpeg: "image/jpeg",
  webp: "image/webp",
  ico: "image/x-icon",
  raw: "application/octet-stream",
};

function defaultErrorHandler(error: unknown) {
  console.error("Failed to render image.");
  console.error(error);
}

/** Streams the rendered image; `ready` settles once the render finishes or fails. */
function renderStream(element: RenderInput, options?: ImageResponseOptions) {
  let resolveReady: (value: void | PromiseLike<void>) => void;
  let rejectReady: (reason?: unknown) => void;
  const ready = new Promise<void>((resolve, reject) => {
    resolveReady = resolve;
    rejectReady = reject;
  });

  // A rejection is also surfaced via controller.error; without this, callers
  // that never await `ready` crash the process with an unhandledRejection.
  ready.catch(() => {});

  const cancellation = new AbortController();
  const signal = options?.signal
    ? AbortSignal.any([options.signal, cancellation.signal])
    : cancellation.signal;

  const stream = new ReadableStream({
    async start(controller) {
      try {
        const image = await renderImage(element, { ...options, signal });

        signal.throwIfAborted();
        controller.enqueue(image);
        controller.close();
        resolveReady();
      } catch (error) {
        controller.error(error);

        rejectReady(error);

        if (cancellation.signal.aborted) {
          return;
        }

        const errorHandler = options?.onError ?? defaultErrorHandler;

        await errorHandler(error);
      }
    },
    cancel(reason) {
      if (!signal.aborted) {
        cancellation.abort(reason);
      }
    },
  });

  return { stream, ready };
}

/**
 * A `Response` with a rendered image, compatible with `next/og`'s `ImageResponse`.
 *
 * @example
 * ```tsx
 * import { ImageResponse } from "takumi-js";
 *
 * export function GET() {
 *   return new ImageResponse(
 *     <div tw="flex h-full w-full items-center justify-center bg-white">
 *       <h1 tw="text-6xl font-bold">Hello World</h1>
 *     </div>,
 *     { width: 1200, height: 630 }
 *   );
 * }
 * ```
 */
export class ImageResponse extends Response {
  /** Settles when the render succeeds or fails. The body streams, so await this to send a fallback on failure. */
  readonly ready: Promise<void>;

  constructor(component: RenderInput, options?: ImageResponseOptions) {
    warnUnknownOptions("ImageResponse", options, imageResponseOptionNames, renderOptionHints);

    const { stream, ready } = renderStream(component, options);
    const headers = new Headers(options?.headers);

    if (!headers.get("content-type")) {
      headers.set("content-type", contentTypeMap[options?.format ?? "png"]);
    }

    if (options?.format === "raw" && !headers.has("x-content-type-options")) {
      headers.set("x-content-type-options", "nosniff");
    }

    super(stream, { headers, status: options?.status, statusText: options?.statusText });
    this.ready = ready;
  }
}

export default ImageResponse;
