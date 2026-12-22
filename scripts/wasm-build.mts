import { join } from "node:path";
import { $ } from "bun";

// The nightly's LLVM 22 emits 4% less code than LLVM 23, but reads a pair a function returned
// before the call (https://github.com/llvm/llvm-project/pull/200429). LLD generates the code here,
// so only it needs the fix.
const LINKER_TOOLCHAIN = "1.100.1";

/** The path of `rust-lld` in the toolchain that links the module. */
async function linker(): Promise<string> {
  const rustc = ["rustup", "run", LINKER_TOOLCHAIN, "rustc"];
  const version = await $`${rustc} -vV`.nothrow().quiet().text();
  const host = /^host: (.+)$/m.exec(version)?.[1];

  if (!host) {
    throw new Error(
      `the release build links with Rust ${LINKER_TOOLCHAIN}. Run \`rustup toolchain install ${LINKER_TOOLCHAIN} --profile minimal\``,
    );
  }

  const sysroot = (await $`${rustc} --print sysroot`.text()).trim();

  return join(sysroot, "lib/rustlib", host, "bin/rust-lld");
}

const flags = [
  process.env.RUSTFLAGS,
  "-Zunstable-options",
  "-Zfmt-debug=none",
  "-Zmir-opt-level=1",
  "-Cpanic=immediate-abort",
  // RUSTFLAGS takes precedence over the target flags in .cargo/config.toml.
  "-Ctarget-feature=+simd128",
  // A merged function could take a chunk's name even when the core calls it.
  "-Zmerge-functions=disabled",
];
const env = {
  ...process.env,
  CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER: await linker(),
  CARGO_UNSTABLE_BUILD_STD: "std,panic_abort",
  CARGO_UNSTABLE_BUILD_STD_FEATURES: "optimize_for_size",
  RUSTFLAGS: flags.filter(Boolean).join(" "),
};

await $`wasm-pack build --no-pack --release --out-dir pkg --target web -- --locked --config release.toml`.env(
  env,
);
await $`bun ../scripts/wasm-split.mts pkg takumi_wasm chunks.json`.env(env);
