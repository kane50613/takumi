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
 * The decoder of the `brotli` package, in a runtime that cannot decompress brotli itself.
 * <https://github.com/foliojs/brotli.js/blob/v1.3.3/dec/decode.js>
 */
declare const decoder:
  | { BrotliDecompress(input: BrotliInput, output: BrotliOutput): void }
  | undefined;

export default decoder;
