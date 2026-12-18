import { readFileSync } from "node:fs";

export default readFileSync(new URL("../pkg/takumi_wasm_paint.wasm", import.meta.url));
