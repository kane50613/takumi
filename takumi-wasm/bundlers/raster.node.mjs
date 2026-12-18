import { readFileSync } from "node:fs";

export default readFileSync(new URL("../pkg/takumi_wasm_raster.wasm", import.meta.url));
