import { expect, test } from "bun:test";
import { WasmModule } from "./wasm-module";

test("merge short zero gaps and update the data count without moving bytes", () => {
  // One memory page. The three bytes at offsets 0, 65 and 131 leave gaps of 64 and 65.
  const header = "0061736d010000000503010001";
  const input = Buffer.from(header + "0c01030b15030041000b01aa0041c1000b01bb004183010b01cc", "hex");
  const expected = Buffer.from(
    header + "0c01020b4f020041000b42aa" + "00".repeat(64) + "bb004183010b01cc",
    "hex",
  );
  const module = new WasmModule(input);
  expect(Buffer.from(module.write({}))).toEqual(input);
  const output = module.write({ mergeSegments: true });
  expect(Buffer.from(output)).toEqual(expected);
  expect(WebAssembly.validate(output)).toBe(true);
});
