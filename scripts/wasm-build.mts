import { $ } from "bun";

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
  CARGO_UNSTABLE_BUILD_STD: "std,panic_abort",
  CARGO_UNSTABLE_BUILD_STD_FEATURES: "optimize_for_size",
  RUSTFLAGS: flags.filter(Boolean).join(" "),
};

await $`wasm-pack build --no-pack --release --out-dir pkg --target web -- --locked --config release.toml`.env(
  env,
);
await $`bun ../scripts/wasm-split.mts pkg takumi_wasm chunks.json`.env(env);
