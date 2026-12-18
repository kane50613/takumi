import type { InitInput } from "@takumi-rs/wasm";
import { SharedLoad } from "./shared-load";
import type { Backend } from "./types";

/** A WASM binary, or something that resolves to one, for manual initialization. */
export type BackendModule =
  | InitInput
  | { default: InitInput }
  | Promise<InitInput | { default: InitInput }>
  | (() => Promise<InitInput | { default: InitInput }>);

// Overlapping `init` calls each instantiate the binary, and the later one strands every renderer
// made on the earlier one, so all callers share the first.
const initialized = new SharedLoad<Backend>();

/** Initializes the WASM bindings once, from `module`, else `fallback`. */
export function initWasm(module?: BackendModule, fallback?: BackendModule): Promise<Backend> {
  return initialized.get(() => instantiate(module ?? fallback));
}

async function instantiate(source: BackendModule | undefined): Promise<Backend> {
  const resolved = typeof source === "function" ? await source() : await source;
  const input =
    resolved !== null && typeof resolved === "object" && "default" in resolved
      ? resolved.default
      : resolved;

  // Imported as `@takumi-rs/wasm/auto` is, so a CommonJS build initializes the instance that
  // loader initialized, not a second CommonJS one.
  const { init, Renderer, fromHtml } = await import("@takumi-rs/wasm");

  await init(input ? { module_or_path: input } : undefined);

  return { Renderer, fromHtml };
}
