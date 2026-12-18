export default fetch(new URL("../pkg/takumi_wasm_font.wasm", import.meta.url)).then((response) =>
  response.arrayBuffer(),
);
