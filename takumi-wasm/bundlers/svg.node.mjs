import { readFileSync } from "node:fs";

export default readFileSync(new URL("../pkg/takumi_wasm_svg.wasm", import.meta.url));
