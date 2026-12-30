import type { FetchOptions } from "../fetch";

const defaultFetchTimeout = 30_000;

export class FetchDeadline {
  readonly signal: AbortSignal | undefined;

  constructor(options: FetchOptions, initSignal?: AbortSignal | null) {
    const timeout = options.timeout ?? defaultFetchTimeout;
    const signals = [
      options.signal,
      initSignal,
      timeout <= 0 ? undefined : AbortSignal.timeout(timeout),
    ].filter((signal): signal is AbortSignal => signal != null);

    this.signal = signals.length > 1 ? anySignal(signals) : signals[0];
  }

  waitFor<T>(promise: Promise<T>): Promise<T> {
    const signal = this.signal;

    if (!signal) {
      return promise;
    }

    return new Promise((resolve, reject) => {
      const abort = () => reject(signal.reason);

      signal.addEventListener("abort", abort, { once: true });
      promise.then(resolve, reject).finally(() => signal.removeEventListener("abort", abort));
      if (signal.aborted) {
        abort();
      }
    });
  }
}

/** A signal that aborts with the first of `signals`. Node.js has `AbortSignal.any` from 18.17 on. */
function anySignal(signals: AbortSignal[]): AbortSignal {
  if ("any" in AbortSignal) {
    return AbortSignal.any(signals);
  }

  const controller = new AbortController();

  for (const signal of signals) {
    const abort = () => controller.abort(signal.reason);

    if (signal.aborted) {
      abort();
      break;
    }

    signal.addEventListener("abort", abort, { once: true, signal: controller.signal });
  }

  return controller.signal;
}
