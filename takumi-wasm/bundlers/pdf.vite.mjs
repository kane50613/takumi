import url from "../pkg/takumi_wasm_pdf.wasm?url";
import { readAsset } from "./asset.mjs";

export default readAsset(url, import.meta.url);
