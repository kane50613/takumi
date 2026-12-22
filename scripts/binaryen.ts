import { $ } from "bun";
import { rewriteForCompression } from "./wasm-order";

const BINARYEN_VERSION = "134";
// Binaryen republished version_134 with its assets under this tag.
const BINARYEN_RELEASE = "version_134.a";

const defaults = [
  "-Oz",
  "--converge",
  "--code-folding",
  // Brotli and gzip compress runs of zeros better than thousands of data segment headers.
  "--skip-pass=memory-packing",
  // Inlining every function with one caller scatters the instruction sequences Brotli shares.
  "--one-caller-inline-max-function-size=0",
  // The stack grows down from 1 MiB with the data above it, so only a stack within 1 KiB of
  // overflowing reaches the low memory this lets binaryen assume is unused.
  "--low-memory-unused",
];
const strip = ["--strip-debug", "--strip-dwarf", "--strip-producers", "--strip-target-features"];

const version = await $`wasm-opt --version`.nothrow().quiet();

if (!version.stdout.toString().includes(`version ${BINARYEN_VERSION}`)) {
  throw new Error(
    `wasm-opt from binaryen version_${BINARYEN_VERSION} is required on PATH ` +
      `(https://github.com/WebAssembly/binaryen/releases/tag/${BINARYEN_RELEASE}).`,
  );
}

/** Optimizes a module in place or writes a copy with function names for `twiggy`. */
export async function optimizeWasm(
  file: string,
  extraFlags: readonly string[],
  namesFile?: string,
): Promise<void> {
  const debug = namesFile ? ["-g"] : strip;

  await $`wasm-opt ${defaults} ${extraFlags} ${debug} ${file} -o ${namesFile ?? file}`;

  if (!namesFile) {
    await Bun.write(file, rewriteForCompression(await Bun.file(file).bytes()));
  }
}
