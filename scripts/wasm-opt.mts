import { rewriteForCompression } from "./wasm-order";
import { $ } from "bun";

const BINARYEN_VERSION = "134";
// Binaryen republished version_134 with its assets under this tag.
const BINARYEN_RELEASE = "version_134.a";

// A package passes its own flags after the file. takumi-pdf-js caps inlining, which otherwise grows
// its render export past 130 KB and costs a reused renderer's TurboFan compile about 18 MiB.
const [wasmFile, ...extraFlags] = process.argv.slice(2);

if (!wasmFile) {
  throw new Error(
    "usage: bun scripts/wasm-opt.mts <file.wasm> [--build [--gzip-order]] [wasm-opt flags...]",
  );
}

const build = extraFlags[0] === "--build";
if (build) {
  extraFlags.shift();
}
const gzipOrder = build && extraFlags[0] === "--gzip-order";
if (gzipOrder) {
  extraFlags.shift();
}
if (build) {
  // RUSTFLAGS overrides the target's SIMD setting. The LLVM flag turns a
  // copy of a known length into one `memory.copy` instead of a run of loads and stores.
  // The stack holds a tree of the deepest nesting `MAXIMUM_DOM_TREE_DEPTH` allows.
  const flags = [
    process.env.RUSTFLAGS,
    "-Ctarget-feature=+simd128",
    "-Clink-arg=-zstack-size=4194304",
    "-Cllvm-args=-max-store-memcpy=1",
  ];
  await $`wasm-pack build --no-pack --release --out-dir pkg --target web -- --locked --config ../scripts/wasm-release.toml`.env(
    {
      ...process.env,
      RUSTFLAGS: flags.filter(Boolean).join(" "),
    },
  );
}
const optimize = [
  "-Oz",
  "--converge",
  "--code-folding",
  // The stack grows down from 4 MiB with the data above it, so only a stack within 1 KiB of
  // overflowing reaches the low memory this lets binaryen assume is unused.
  "--low-memory-unused",
  // A large function put into its only caller compresses worse than one beside its like.
  "--one-caller-inline-max-function-size=0",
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

if (namesFile && !build) {
  await $`wasm-opt ${optimize} -g ${wasmFile} -o ${namesFile}`;
}
const debug = namesFile && build ? ["-g"] : strip;
await $`wasm-opt ${optimize} ${debug} ${wasmFile} -o ${wasmFile}`;

if (build) {
  const result = rewriteForCompression(await Bun.file(wasmFile).bytes(), gzipOrder);
  await Bun.write(wasmFile, result.output);
  if (namesFile) {
    await Bun.write(namesFile, result.named());
  }
  // Binaryen validates on input. Keep its output out of the shipped module.
  await $`wasm-opt ${wasmFile} --all-features --quiet`;
}
