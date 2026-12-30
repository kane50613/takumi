import { installPacked } from "../harness";

installPacked(import.meta.dir, {
  "takumi-pdf": "takumi-pdf-js",
  core: "takumi-napi",
  helpers: "takumi-helpers",
});
