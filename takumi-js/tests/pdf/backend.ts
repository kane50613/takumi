// The PDF tests render on whichever build `takumi-js` resolves to: the native addon by default, and
// WebAssembly under the `browser` export condition.
export { cache, isTakumiError, PageNumber, Renderer, renderPdf, TotalPages } from "takumi-js";

/** Whether `takumi-js` resolved to its native build. */
export const native: boolean = !import.meta.resolve("takumi-js").includes("/dist/wasm/");
