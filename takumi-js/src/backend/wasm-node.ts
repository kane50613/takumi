import { readFile } from "node:fs/promises";
import wasmUrl from "@takumi-rs/wasm/wasm-url";
import type { Backend } from "./types";
import { initWasm } from "./wasm-init";

// `@takumi-rs/wasm/node` would instantiate the binary when evaluated, so this reads it on demand.
export const loadBackend = (): Promise<Backend> => initWasm(undefined, () => readFile(wasmUrl));
