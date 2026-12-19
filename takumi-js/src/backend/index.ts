// The backend the build renders on. The default build renders on the native addon, and the
// WebAssembly build swaps this module for `./wasm` (see `tsdown.config.ts`), so the rest of the
// code is the same in both.
export * from "./native";
