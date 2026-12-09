import * as wasm from "../dist/export.mjs";
import url from "./wasm-url.mjs";

wasm.default({ module_or_path: fetch(url).then((response) => response.arrayBuffer()) });

export * from "../dist/export.mjs";
export default wasm.default;
