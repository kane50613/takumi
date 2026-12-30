const trapped = new WeakSet<object>();
const traps = new WeakSet<object>();

/** Optional resources can be skipped only if the instance is still usable. */
export function rethrowWasmTrap(error: unknown): void {
  if (typeof error === "object" && error !== null && traps.has(error)) {
    throw error;
  }
}

/** A trap skips Rust's destructors. Even a finalizer must not re-enter that instance. */
export function wasmFailure(output: unknown): Error | undefined {
  if (typeof output === "object" && output !== null && trapped.has(output)) {
    return new Error(
      "Takumi's WebAssembly instance failed, so reload the module in a fresh context. On Cloudflare Workers, the module loads again when the platform starts a new isolate.",
    );
  }
}

// Firefox reports stack exhaustion as InternalError. Errors from another realm
// have their own constructors, so instanceof misses even a RangeError.
function isTrap(error: object): boolean {
  try {
    const name: unknown = Reflect.get(error, "name");
    return name === "RangeError" || name === "RuntimeError" || name === "InternalError";
  } catch {
    // A throwing getter must not replace the original exception.
    return false;
  }
}

/** wasm-bindgen throws Rust Result errors only after the exported function returns. */
export function guardWasm(exports: WebAssembly.Exports): WebAssembly.Exports {
  const guarded = { ...exports };
  for (const [name, call] of Object.entries(exports)) {
    if (typeof call !== "function") {
      continue;
    }

    guarded[name] = (...args: unknown[]) => {
      if (trapped.has(guarded)) {
        if (name.endsWith("_free") || name.endsWith("_releaseFonts")) {
          return;
        }
        throw wasmFailure(guarded);
      }

      try {
        return call(...args);
      } catch (error) {
        if (typeof error === "object" && error !== null && isTrap(error)) {
          trapped.add(guarded);
          traps.add(error);
        }
        throw error;
      }
    };
  }
  return Object.freeze(guarded);
}
