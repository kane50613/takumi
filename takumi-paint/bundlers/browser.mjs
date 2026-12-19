import { preload } from "../dist/preload.mjs";
import url from "./wasm-url.mjs";

preload(fetch(url).then((response) => response.arrayBuffer()));

export * from "../dist/export.mjs";
