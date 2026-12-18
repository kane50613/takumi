// Writes a font as a wasm module that holds its bytes in an exported memory and its length in an
// exported global, so a bundler or Workers loads it as it loads a chunk of the core binary.
// Usage: bun scripts/wasm-font.mts <font file> <wasm file>
import { readFileSync, writeFileSync } from "node:fs";

const [fontFile, wasmFile] = process.argv.slice(2);

if (!wasmFile) {
  throw new Error("usage: bun scripts/wasm-font.mts <font file> <wasm file>");
}

const PAGE_BYTES = 65536;

/** `value` as an unsigned LEB128 integer. */
function unsigned(value: number): number[] {
  const bytes: number[] = [];
  let rest = value;

  do {
    const byte = rest & 0x7f;

    rest >>>= 7;
    bytes.push(rest === 0 ? byte : byte | 0x80);
  } while (rest !== 0);

  return bytes;
}

/** `value` as a signed LEB128 integer. */
function signed(value: number): number[] {
  const bytes: number[] = [];
  let rest = value;

  for (;;) {
    const byte = rest & 0x7f;

    rest >>= 7;

    if ((rest === 0 && (byte & 0x40) === 0) || (rest === -1 && (byte & 0x40) !== 0)) {
      bytes.push(byte);

      return bytes;
    }

    bytes.push(byte | 0x80);
  }
}

/** The bytes of a vector of `items`. */
function vector(items: number[][]): number[] {
  return [...unsigned(items.length), ...items.flat()];
}

/** The bytes of `name`, as a length and its UTF-8. */
function name(text: string): number[] {
  const bytes = [...new TextEncoder().encode(text)];

  return [...unsigned(bytes.length), ...bytes];
}

/** The bytes of the section `id` holding `content`. */
function section(id: number, content: number[]): number[] {
  return [id, ...unsigned(content.length), ...content];
}

const font = readFileSync(fontFile);
const I32 = 0x7f;
const I32_CONST = 0x41;
const END = 0x0b;
const MEMORY = 0x02;
const GLOBAL = 0x03;
const module = [
  0x00,
  0x61,
  0x73,
  0x6d,
  0x01,
  0x00,
  0x00,
  0x00,
  // One memory of the pages the font fills.
  ...section(5, vector([[0x00, ...unsigned(Math.ceil(font.length / PAGE_BYTES))]])),
  // The font's length, as an immutable i32.
  ...section(6, vector([[I32, 0x00, I32_CONST, ...signed(font.length), END]])),
  ...section(
    7,
    vector([
      [...name("memory"), MEMORY, 0x00],
      [...name("length"), GLOBAL, 0x00],
    ]),
  ),
  // The font, an active segment at the memory's start.
  ...section(11, vector([[0x00, I32_CONST, 0x00, END, ...unsigned(font.length), ...font]])),
];

writeFileSync(wasmFile, Uint8Array.from(module));
