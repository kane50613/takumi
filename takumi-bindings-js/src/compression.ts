import type * as NodeZlib from "node:zlib";

/** Where the brotli decoder reads its compressed bytes from. */
type BrotliInput = {
  /** Copies up to `count` bytes into `buffer` at `offset`, returning how many it copied. */
  read(buffer: Uint8Array, offset: number, count: number): number;
};

/** Where the brotli decoder writes what it decompresses. */
type BrotliOutput = {
  /** The bytes written so far, which the decoder replaces with a larger copy to grow it. */
  buffer: Uint8Array;
  /** Appends the first `count` bytes of `chunk`, returning `count`. */
  write(chunk: Uint8Array, count: number): number;
};

/**
 * The decoder of the `brotli` package, which `#brotli` maps to in a runtime that cannot decompress
 * brotli itself.
 * <https://github.com/foliojs/brotli.js/blob/v1.3.3/dec/decode.js>
 *
 * @internal
 */
export type BrotliDecoder = { BrotliDecompress(input: BrotliInput, output: BrotliOutput): void };

/**
 * Data a job asks its host to decompress, as a `DecompressionStream` of `format` would, and the
 * exact length it decompresses to.
 *
 * @internal
 */
export type Compressed = { format: "brotli"; data: Uint8Array<ArrayBuffer>; length: number };

/**
 * Data a job asks its host to compress, as a `CompressionStream` of `format` would, at the zlib
 * `level` where the host can choose one.
 *
 * @internal
 */
export type Uncompressed = { format: "deflate"; data: Uint8Array<ArrayBuffer>; level: number };

type Zlib = typeof NodeZlib;

/** `node:zlib`, which Node.js, Bun, Deno, and Cloudflare Workers have. */
function nodeZlib(): Zlib | undefined {
  return globalThis.process?.getBuiltinModule?.("node:zlib");
}

/**
 * `compressed` decompressed with `node:zlib` where the runtime has it, and otherwise with
 * `DecompressionStream`. A browser whose `DecompressionStream` lacks brotli loads the `brotli`
 * package the first time it needs it. Each way stops past `length` bytes, since the data may come
 * from an untrusted font, and data that decompresses to any other length rejects.
 *
 * @internal
 */
export async function decompress({ data, length }: Compressed): Promise<Uint8Array> {
  const zlib = nodeZlib();

  return exactly(
    zlib ? await brotliWithZlib(zlib, data, length) : await brotliInBrowser(data, length),
    length,
  );
}

/**
 * `uncompressed` as a zlib stream, deflated with `node:zlib` where the runtime has it, and
 * otherwise with `CompressionStream`, which picks its own level.
 *
 * @internal
 */
export async function compress({ data, level }: Uncompressed, single = true): Promise<Uint8Array> {
  const zlib = nodeZlib();

  if (!zlib) {
    return deflateInBrowser(data);
  }

  // A PDF or animation can already have several streams in flight on the same host.
  const count = single ? Math.min(Math.floor(data.length / (320 * 1024)), 8) : 1;

  if (count >= 2 && typeof Buffer !== "undefined" && typeof zlib.createDeflate === "function") {
    const result = await deflateSegments(zlib, data, level, count).catch(() => undefined);

    if (result) {
      return result;
    }
  }

  return deflateWithZlib(zlib, data, level);
}

type Segment = { body: Uint8Array; a: number; b: number; length: number };

/** Joins byte-aligned DEFLATE blocks and combines their Adler-32 sums as in zlib's adler32_combine. */
async function deflateSegments(
  zlib: Zlib,
  data: Uint8Array,
  level: number,
  count: number,
): Promise<Uint8Array | undefined> {
  const stride = Math.ceil(data.length / count);
  const parts = await Promise.all(
    Array.from({ length: count }, (_, i) => deflateSegment(zlib, data, level, i * stride, stride)),
  );
  const bodies: Uint8Array[] = [];
  const prime = 65521;
  let a = 1;
  let b = 0;

  for (const part of parts) {
    if (!part) {
      return;
    }

    bodies.push(part.body);
    b = (b + part.b + (a + prime - 1) * (part.length % prime)) % prime;
    a = (a + part.a + prime - 1) % prime;
  }

  bodies.push(Uint8Array.of(b >>> 8, b, a >>> 8, a));

  return Buffer.concat(bodies);
}

/** Seeds each part with the previous 32 KiB so distances refer to the same bytes after joining. */
function deflateSegment(
  zlib: Zlib,
  data: Uint8Array,
  level: number,
  start: number,
  stride: number,
): Promise<Segment | undefined> {
  const bytes = data.subarray(start, start + stride);
  const last = start + stride >= data.length;

  return new Promise((resolve, reject) => {
    const stream = zlib.createDeflate({
      level,
      chunkSize: 64 * 1024,
      dictionary: start ? data.subarray(start - 32 * 1024, start) : undefined,
      flush: last ? zlib.constants.Z_NO_FLUSH : zlib.constants.Z_SYNC_FLUSH,
    });
    const chunks: Uint8Array[] = [];
    let total = 0;
    let flushed = 0;

    stream.on("error", reject);
    stream.on("data", (chunk: Uint8Array) => {
      chunks.push(chunk);
      total += chunk.length;
    });
    stream.on("end", () => {
      const block = Buffer.concat(chunks, total);
      const header = start ? 6 : 2;

      // RFC 1950 §2.2. Only the first header survives. A nonfinal part must end at the sync flush.
      if (
        total < header + 6 ||
        Boolean(block.readUInt8(1) & 0x20) !== Boolean(start) ||
        (!last &&
          (flushed < header + 4 ||
            flushed > total - 6 ||
            block.readUInt32BE(flushed - 4) !== 0x0000ffff))
      ) {
        resolve(undefined);
        return;
      }

      resolve({
        body: block.subarray(start ? header : 0, last ? total - 4 : flushed),
        a: block.readUInt16BE(total - 2),
        b: block.readUInt16BE(total - 4),
        length: bytes.length,
      });
    });

    if (last) {
      stream.end(bytes);
    } else {
      stream.write(bytes, () => {
        flushed = total;
        stream.end();
      });
    }
  });
}

function deflateWithZlib(zlib: Zlib, data: Uint8Array, level: number): Promise<Uint8Array> {
  return new Promise((resolve, reject) => {
    zlib.deflate(data, { level }, (error, result) => {
      if (error) {
        reject(error);
      } else {
        resolve(new Uint8Array(result.buffer, result.byteOffset, result.byteLength));
      }
    });
  });
}

/**
 * `data` as a zlib stream deflated with `CompressionStream`.
 *
 * @internal
 */
export async function deflateInBrowser(data: Uint8Array<ArrayBuffer>): Promise<Uint8Array> {
  const stream = new Blob([data]).stream().pipeThrough(new CompressionStream("deflate"));

  return new Uint8Array(await new Response(stream).arrayBuffer());
}

/** `data` as it is, rejecting unless it holds `length` bytes. */
function exactly(data: Uint8Array, length: number): Uint8Array {
  if (data.length !== length) {
    throw new RangeError(`The data decompressed to ${data.length} bytes, not ${length}`);
  }

  return data;
}

function brotliWithZlib(zlib: Zlib, data: Uint8Array, length: number): Promise<Uint8Array> {
  return new Promise((resolve, reject) => {
    zlib.brotliDecompress(data, { maxOutputLength: Math.max(length, 1) }, (error, result) => {
      if (error) {
        reject(error);
      } else {
        resolve(new Uint8Array(result.buffer, result.byteOffset, result.byteLength));
      }
    });
  });
}

/**
 * `data` decompressed from brotli without `node:zlib`, stopping past `length` bytes.
 *
 * @internal
 */
export async function brotliInBrowser(
  data: Uint8Array<ArrayBuffer>,
  length: number,
): Promise<Uint8Array> {
  let stream: TransformStream<BufferSource, Uint8Array<ArrayBuffer>>;

  try {
    // TypeScript's DOM library predates the brotli format of the Compression Streams standard.
    // <https://compression.spec.whatwg.org/#supported-formats>
    stream = Reflect.construct(DecompressionStream, ["brotli"]);
  } catch {
    return brotliWithDecoder(data, length);
  }

  return readAtMost(new Blob([data]).stream().pipeThrough(stream), length);
}

/**
 * `data` decompressed from brotli by the `brotli` package, which a browser loads when its
 * `DecompressionStream` lacks brotli. Its own buffer API grows past the size it is given, so the
 * decoder writes into a buffer of `length` bytes that refuses to grow.
 */
async function brotliWithDecoder(data: Uint8Array, length: number): Promise<Uint8Array> {
  const { default: decoder } = await import("#brotli");

  if (!decoder) {
    throw new Error("This runtime has no way to decompress brotli");
  }

  return decodeBrotli(decoder, data, length);
}

/**
 * `data` decompressed by `decoder` into at most `length` bytes.
 *
 * @internal
 */
export function decodeBrotli(decoder: BrotliDecoder, data: Uint8Array, length: number): Uint8Array {
  const out = new Uint8Array(length);
  let read = 0;
  let written = 0;

  decoder.BrotliDecompress(
    {
      read(buffer, offset, count) {
        const bytes = data.subarray(read, read + count);

        buffer.set(bytes, offset);
        read += bytes.length;

        return bytes.length;
      },
    },
    {
      get buffer() {
        return out;
      },
      set buffer(_grown: Uint8Array) {
        throw new RangeError(`The data decompresses past its ${length} bytes`);
      },
      write(chunk, count) {
        if (written + count > length) {
          throw new RangeError(`The data decompresses past its ${length} bytes`);
        }

        out.set(chunk.subarray(0, count), written);
        written += count;

        return count;
      },
    },
  );

  return out.subarray(0, written);
}

/** The bytes `stream` gives, rejecting once they pass `length`. */
async function readAtMost(
  stream: ReadableStream<Uint8Array<ArrayBuffer>>,
  length: number,
): Promise<Uint8Array> {
  const out = new Uint8Array(length);
  const reader = stream.getReader();
  let filled = 0;

  for (;;) {
    const { done, value } = await reader.read();

    if (done) {
      return out.subarray(0, filled);
    }

    if (filled + value.length > length) {
      await reader.cancel();
      throw new RangeError(`The data decompressed past its ${length} bytes`);
    }

    out.set(value, filled);
    filled += value.length;
  }
}
