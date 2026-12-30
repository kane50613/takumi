/** Guard calls at the boundary between wasm-bindgen's glue and the Wasm exports. */
export const wasmInstance = {
  name: "takumi-wasm-instance",
  transform(source: string, id: string): string | undefined {
    if (!/[/\\]pkg[/\\]takumi(?:_pdf|_paint)?_wasm\.js$/.test(id)) {
      return;
    }

    const init = "wasm = instance.exports;";
    const drop = "dropFonts(keys) {";
    if (!source.includes(init) || !source.includes(drop)) {
      throw new Error(`Unexpected wasm-bindgen glue in ${id}`);
    }

    // dropFonts allocates an array before calling its export, even during cleanup.
    return `import { guardWasm, wasmFailure } from "../../takumi-bindings-js/src/wasm-instance";
${source
  .replace(init, "wasm = guardWasm(instance.exports);")
  .replace(drop, drop + " if (wasmFailure(wasm)) { return []; }")}`;
  },
};
