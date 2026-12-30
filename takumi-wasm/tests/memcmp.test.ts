import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";

import { initSync } from "../src/export";

const { memcmp, memory } = initSync({
  module: readFileSync(new URL("../pkg/takumi_wasm_bg.wasm", import.meta.url)),
});
const PAGE = 65_536;
const left = memory.grow(1) * PAGE;
const right = left + PAGE / 2;
const bytes = new Uint8Array(memory.buffer);

test("memcmp orders by the first byte that differs, at any length and alignment", () => {
  const wrong: string[] = [];
  const expectSign = (sign: number, a: number, b: number, length: number, at: number) => {
    if (Math.sign(memcmp(a, b, length)) !== sign) {
      wrong.push(`${length} bytes from ${a % 16} and ${b % 16}, difference at ${at}`);
    }
  };

  for (let length = 0; length <= 40; length++) {
    for (const [a, b] of [
      [left, right],
      [left + 1, right],
      [left + 3, right + 7],
      [left + 15, right + 15],
    ] as const) {
      bytes.fill(7, left, left + PAGE);
      // Bytes past the end differ and do not count.
      bytes[a + length] = 1;
      expectSign(0, a, b, length, length);

      for (let at = 0; at < length; at++) {
        // The bytes after the first difference say the opposite.
        bytes.fill(255, a + at + 1, a + length);
        bytes[a + at] = 1;
        bytes[b + at] = 128;
        expectSign(-1, a, b, length, at);
        expectSign(1, b, a, length, at);
        bytes.fill(7, a, a + length);
        bytes[b + at] = 7;
      }
    }
  }

  expect(wrong).toEqual([]);
});
