import { installPacked } from "../harness";

installPacked(import.meta.dir, {
  "takumi-js": "takumi-js",
  "takumi-paint": "takumi-paint",
  "takumi-pdf": "takumi-pdf-js",
  "image-response": "takumi-image-response",
  core: "takumi-napi",
  wasm: "takumi-wasm",
  helpers: "takumi-helpers",
});
