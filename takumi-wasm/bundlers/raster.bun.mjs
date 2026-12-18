import { readFileSync } from "node:fs";
import path from "../pkg/takumi_wasm_raster.wasm";

export default readFileSync(new URL(path, import.meta.url));
