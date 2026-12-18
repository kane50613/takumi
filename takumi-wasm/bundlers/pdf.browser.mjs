export default fetch(new URL("../pkg/takumi_wasm_pdf.wasm", import.meta.url)).then((response) =>
  response.arrayBuffer(),
);
