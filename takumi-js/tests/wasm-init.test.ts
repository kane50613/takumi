import { expect, mock, test } from "bun:test";
import { fromHtml, Renderer } from "@takumi-rs/wasm";
import type * as wasmInit from "../src/backend/wasm-init";

// A copy of its own, since a test that paints initializes the one the package shares.
const { initWasm }: typeof wasmInit = await import(`../src/backend/wasm-init?copy=${Date.now()}`);
const binary = new Uint8Array([0, 97, 115, 109]);
const init = mock(async (_options: { module_or_path: unknown }) => {});
// Stands in for `init`, so the test checks how often the bindings initialize without compiling them.
const bindings = async () => ({ init, Renderer, fromHtml });

test("initWasm shares one load between overlapping calls, and loads again after a failure", async () => {
  init.mockRejectedValueOnce(new Error("compile failed"));

  await expect(initWasm(bindings, async () => binary)).rejects.toThrow("compile failed");

  await Promise.all([
    initWasm(bindings, async () => binary),
    initWasm(bindings, async () => binary),
    initWasm(bindings, async () => ({ default: new Uint8Array([1]) })),
  ]);
  await initWasm(bindings, async () => binary);

  expect(init).toHaveBeenCalledTimes(2);
  expect(init).toHaveBeenLastCalledWith({ module_or_path: binary });
});
