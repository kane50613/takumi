export default fetch(new URL("../pkg/takumi_wasm_svg.wasm", import.meta.url)).then((response) =>
  response.arrayBuffer(),
);
