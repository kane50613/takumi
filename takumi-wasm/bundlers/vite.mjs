import url from "../pkg/takumi_wasm_bg.wasm?url";
import { resolveWasm } from "../dist/vite-wasm.mjs";

export default resolveWasm(url, import.meta.url);
