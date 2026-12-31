/** Guard calls at the boundary between wasm-bindgen's glue and the Wasm exports. */
export const wasmInstance = {
  name: "takumi-wasm-instance",
  transform(source: string, id: string): string | undefined {
    const binding = /[/\\]pkg[/\\](takumi(?:_pdf|_paint)?_wasm)\.js$/.exec(id);
    if (!binding) {
      return;
    }

    const init = "wasm = instance.exports;";
    const drop = "dropFonts(keys) {";
    // Bundler entries supply the binary. Drop the URL fallback before tsdown
    // turns import.meta.url into different expressions for ESM and CommonJS.
    const fallback = `if (module_or_path === undefined) {
        module_or_path = new URL('${binding[1]}_bg.wasm', import.meta.url);
    }`;
    if (!source.includes(fallback) || !source.includes(init) || !source.includes(drop)) {
      throw new Error(`Unexpected wasm-bindgen glue in ${id}`);
    }

    // dropFonts allocates an array before calling its export, even during cleanup.
    return `import { guardWasm, wasmFailure } from "../../takumi-bindings-js/src/wasm-instance";
${source
  .replace(fallback, "")
  .replace(init, "wasm = guardWasm(instance.exports);")
  .replace(drop, drop + " if (wasmFailure(wasm)) { return []; }")}`;
  },
};
