import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";

import { init, initSync, Renderer } from "../src/export";

const bytes = readFileSync(new URL("../pkg/takumi_wasm_bg.wasm", import.meta.url));

test("initSync during a pending init keeps the instance its renderers were made on", async () => {
  const pending = init({ module_or_path: bytes });
  const output = initSync({ module: bytes });
  const renderer = new Renderer();

  expect(await pending).toBe(output);
  expect(await init()).toBe(output);
  expect(await renderer.measure("<p>text</p>")).toHaveProperty("width");
});
