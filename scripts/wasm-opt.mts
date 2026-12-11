import { $ } from "bun";

const BINARYEN_VERSION = "134";
// Binaryen republished version_134 with its assets under this tag.
const BINARYEN_RELEASE = "version_134.a";

const flags = [
  "-Oz",
  "--converge",
  "--code-folding",
  "--strip-debug",
  "--strip-dwarf",
  "--strip-producers",
  "--strip-target-features",
];

const [wasmFile] = process.argv.slice(2);

if (!wasmFile) {
  throw new Error("usage: bun scripts/wasm-opt.mts <file.wasm>");
}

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
  await $`wasm-opt -Oz --converge --code-folding -g ${wasmFile} -o ${namesFile}`;
}

await $`wasm-opt ${flags} ${wasmFile} -o ${wasmFile}`;
