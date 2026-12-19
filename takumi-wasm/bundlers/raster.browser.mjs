export default fetch(new URL("../pkg/takumi_wasm_raster.wasm", import.meta.url)).then((response) =>
  response.arrayBuffer(),
);
