import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";

import { init, initSync } from "../src/export";

test("init ignores its source after initSync has loaded the module", async () => {
  const bytes = readFileSync(new URL("../pkg/takumi_wasm_bg.wasm", import.meta.url));
  const output = initSync({ module: bytes });

  expect(await init({ module_or_path: new Uint8Array() })).toBe(output);
});
