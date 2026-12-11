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
const strip = ["--strip-debug", "--strip-dwarf", "--strip-producers", "--strip-target-features"];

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

await $`wasm-opt ${optimize} ${strip} ${wasmFile} -o ${wasmFile}`;
