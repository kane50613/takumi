import { $ } from "bun";

const BINARYEN_VERSION = "134";
// Binaryen republished version_134 with its assets under this tag.
const BINARYEN_RELEASE = "version_134.a";

// A package passes its own flags after the file. takumi-pdf-js caps inlining, which otherwise grows
// its render export past 130 KB and costs a reused renderer's TurboFan compile about 18 MiB.
const [wasmFile, ...extraFlags] = process.argv.slice(2);

if (!wasmFile) {
  throw new Error("usage: bun scripts/wasm-opt.mts <file.wasm> [wasm-opt flags...]");
}

const optimize = [
  "-Oz",
  "--converge",
  "--code-folding",
  // The stack grows down from 1 MiB with the data above it, so only a stack within 1 KiB of
  // overflowing reaches the low memory this lets binaryen assume is unused.
  "--low-memory-unused",
  ...extraFlags,
];
const strip = ["--strip-debug", "--strip-dwarf", "--strip-producers"];

const version = await $`wasm-opt --version`.nothrow().quiet();

if (!version.stdout.toString().includes(`version ${BINARYEN_VERSION}`)) {
  throw new Error(
    `wasm-opt from binaryen version_${BINARYEN_VERSION} is required on PATH ` +
      `(https://github.com/WebAssembly/binaryen/releases/tag/${BINARYEN_RELEASE}).`,
  );
}

// CI sets this to keep a copy with function names for `twiggy`.
const namesFile = process.env.WASM_NAMES_OUT;

if (namesFile) {
  await $`wasm-opt ${optimize} -g ${wasmFile} -o ${namesFile}`;
}

// Keep the module's target features until Binaryen has rewritten every function reference.
const optimized = Buffer.from(
  await $`wasm-opt ${optimize} ${strip} ${wasmFile} -o -`.arrayBuffer(),
);
const named = Buffer.concat([optimized, functionNames(optimized)]);
await $`wasm-opt --reorder-functions-by-name --strip-debug --strip-target-features - -o ${wasmFile} < ${named}`;

// https://webassembly.github.io/spec/core/binary/modules.html
function functionNames(wasm: Buffer<ArrayBuffer>): Buffer {
  const imports = WebAssembly.Module.imports(new WebAssembly.Module(wasm)).filter(
    (entry) => entry.kind === "function",
  ).length;
  let offset = 8;
  function readU32(): number {
    let value = 0;
    let shift = 0;
    let byte;
    do {
      byte = wasm.readUInt8(offset++);
      value |= (byte & 127) << shift;
      shift += 7;
    } while (byte & 128);
    return value >>> 0;
  }

  let types: number[] = [];
  while (offset < wasm.length) {
    const section = wasm.readUInt8(offset++);
    const size = readU32();
    const end = offset + size;
    if (section === 3) {
      types = Array.from({ length: readU32() }, readU32);
    }
    if (section === 10) {
      const count = readU32();
      if (count !== types.length) {
        throw new Error("Function and code section lengths differ");
      }

      const functions = types.map((type, index) => {
        const length = readU32();
        const body = wasm.subarray(offset, offset + length);
        offset += length;
        return { type, index: index + imports, body };
      });
      functions.sort((a, b) => a.type - b.type || Buffer.compare(a.body, b.body));

      // Binaryen also sorts imports. Give every function a fixed-width name in rank order.
      const ranks = Array.from({ length: imports }, (_, index) => index);
      for (const [rank, fn] of functions.entries()) {
        ranks[fn.index] = rank + imports;
      }
      const names = u32(ranks.length);
      for (const [index, rank] of ranks.entries()) {
        names.push(...u32(index), 8, ...Buffer.from(rank.toString(16).padStart(8, "0")));
      }
      const subsection = [1, ...u32(names.length), ...names];
      const name = [4, ...Buffer.from("name"), ...subsection];
      return Buffer.from([0, ...u32(name.length), ...name]);
    }
    offset = end;
  }
  throw new Error("Missing WebAssembly code section");
}

function u32(value: number): number[] {
  const bytes = [];
  while (value >= 128) {
    bytes.push((value & 127) | 128);
    value >>>= 7;
  }
  bytes.push(value);
  return bytes;
}
