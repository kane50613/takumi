import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { brotliCompressSync } from "node:zlib";
import { createRequire } from "node:module";
import { brotliInBrowser, decodeBrotli, decompress } from "../src/compression";

const font = new Uint8Array(
  readFileSync(new URL("../../assets/fonts/geist/geist-latin-wght-300-800.ttf", import.meta.url)),
);
const compressed = new Uint8Array(brotliCompressSync(font));

describe("decompress", () => {
  test("decompresses brotli to its exact length", async () => {
    expect(await decompress({ format: "brotli", data: compressed, length: font.length })).toEqual(
      font,
    );
  });

  test("rejects data that decompresses past its length", async () => {
    await expect(
      decompress({ format: "brotli", data: compressed, length: font.length - 1 }),
    ).rejects.toThrow();
  });

  test("rejects data that decompresses short of its length", async () => {
    await expect(
      decompress({ format: "brotli", data: compressed, length: font.length + 1 }),
    ).rejects.toThrow();
  });
});

describe("brotliInBrowser", () => {
  test("decompresses brotli with DecompressionStream", async () => {
    expect(await brotliInBrowser(compressed, font.length)).toEqual(font);
  });

  test("stops reading a stream that decompresses past its length", async () => {
    await expect(brotliInBrowser(compressed, 1024)).rejects.toThrow(RangeError);
  });
});

describe("decodeBrotli", () => {
  /** The decoder `#brotli` gives a browser, which these tests run outside of. */
  const decoder: Parameters<typeof decodeBrotli>[0] = createRequire(import.meta.url)(
    "brotli/dec/decode.js",
  );

  test("decodes what node:zlib does", () => {
    expect(decodeBrotli(decoder, compressed, font.length)).toEqual(font);
  });

  test("stops writing past the length it is given", () => {
    expect(() => decodeBrotli(decoder, compressed, 1024)).toThrow(RangeError);
  });
});
