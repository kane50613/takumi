import module from "@takumi-rs/wasm/takumi_wasm_bg.wasm?module";
import { renderPng } from "./wasm-app";

export default { fetch: () => renderPng(module) };
