export default fetch(new URL("../pkg/takumi_wasm_paint.wasm", import.meta.url)).then((response) =>
  response.arrayBuffer(),
);
