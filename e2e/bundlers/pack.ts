import { installPacked } from "../harness";

installPacked(import.meta.dir, {
  "takumi-js": "takumi-js",
  core: "takumi-napi",
  wasm: "takumi-wasm",
  helpers: "takumi-helpers",
});
