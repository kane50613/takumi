import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { brotliCompressSync, constants, inflateSync } from "node:zlib";
import { createRequire } from "node:module";
import {
  brotliInBrowser,
  compress,
  decodeBrotli,
  decompress,
  deflateInBrowser,
} from "../src/compression";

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

describe("compress", () => {
  test.each([655359, 655360, 655361, 983041, 2621441])(
    "deflates %i bytes into one stream with the original checksum",
    async (length) => {
      const data = new Uint8Array(length);
      const count = Math.min(Math.floor(length / (320 * 1024)), 8);
      const stride = Math.ceil(length / count);

      for (let i = 1; i < count; i++) {
        data.set([i, 255, 128, 1], i * stride - 2);
      }
      data[length - 1] = 42;

      const single = await compress({ format: "deflate", data, level: 6 }, false);
      const stream = Buffer.from(await compress({ format: "deflate", data, level: 6 }));

      expect(stream.subarray(-4)).toEqual(Buffer.from(single.subarray(-4)));
      expect(inflateSync(stream).equals(data)).toBe(true);

      if (count === 1) {
        expect(stream.equals(single)).toBe(true);
        return;
      }

      const boundary = stream.indexOf(Buffer.from([0, 0, 255, 255]));

      expect(boundary).toBeGreaterThan(0);
      const first = inflateSync(stream.subarray(0, boundary + 4), {
        finishFlush: constants.Z_SYNC_FLUSH,
      });

      expect(first.equals(data.subarray(0, stride))).toBe(true);
    },
  );

  test("deflates to a zlib stream of the data", async () => {
    const deflated = await compress({ format: "deflate", data: font, level: 6 });

    expect(deflated[0]).toBe(0x78);
    expect(new Uint8Array(inflateSync(deflated))).toEqual(font);
  });

  test("deflates to a zlib stream with CompressionStream", async () => {
    const deflated = await deflateInBrowser(font);

    expect(deflated[0]).toBe(0x78);
    expect(new Uint8Array(inflateSync(deflated))).toEqual(font);
  });
});
