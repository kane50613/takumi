import { expect, test } from "bun:test";
import { WasmModule } from "./wasm-module";
import { orderModule } from "./wasm-order";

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

/** Encodes a minimal valid module with 4 functions sharing instruction sequences and calls. */
function sampleModule(): Uint8Array {
  const leb = (value: number): number[] => {
    const out: number[] = [];
    let current = value;
    while (current >= 0x80) {
      out.push((current & 0x7f) | 0x80);
      current >>>= 7;
    }
    out.push(current);
    return out;
  };
  const section = (id: number, body: number[]): number[] => [id, ...leb(body.length), ...body];
  const vec = (items: number[][]): number[] => [...leb(items.length), ...items.flat()];

  // Type 0: (i32) -> i32
  const typeSection = section(1, vec([[0x60, 1, 0x7f, 1, 0x7f]]));
  // 4 defined functions, all type 0
  const funcSection = section(3, [4, 0, 0, 0, 0]);
  // Export "run" -> func 3
  const exportSection = section(7, [1, 3, 0x72, 0x75, 0x6e, 0x00, 3]);
  // Bodies: shared arithmetic sequences + calls to func 0
  const body = (ops: number[]): number[] => {
    const full = [0, ...ops, 0x0b];
    return [...leb(full.length), ...full];
  };
  const f0 = body([0x20, 0, 0x41, 1, 0x6a, 0x41, 2, 0x6a, 0x41, 3, 0x6a]);
  const f1 = body([0x20, 0, 0x10, 0, 0x41, 2, 0x6a, 0x41, 3, 0x6a, 0x41, 10, 0x6a]);
  const f2 = body([0x20, 0, 0x41, 7, 0x6c, 0x41, 5, 0x6b]);
  const f3 = body([0x20, 0, 0x10, 1, 0x10, 2, 0x10, 0, 0x41, 2, 0x6a, 0x41, 3, 0x6a]);
  const codeSection = section(10, vec([f0, f1, f2, f3]));

  return Uint8Array.from([
    0x00,
    0x61,
    0x73,
    0x6d,
    0x01,
    0x00,
    0x00,
    0x00,
    ...typeSection,
    ...funcSection,
    ...exportSection,
    ...codeSection,
  ]);
}

test("orderModule is deterministic, input-order invariant, and preserves behavior", async () => {
  const input = sampleModule();
  const mod = new WasmModule(input);
  const first = orderModule(mod, true);
  const second = orderModule(mod, true);

  expect(Buffer.compare(first.output, second.output)).toBe(0);
  expect(WebAssembly.validate(first.output)).toBe(true);
  expect(new Set(first.order).size).toBe(mod.bodies.length);

  // Permuting the input function order should yield the exact same ordered module.
  const permuted = new WasmModule(mod.write({ order: [2, 0, 3, 1] }));
  const fromPermuted = orderModule(permuted, true);
  expect(Buffer.compare(first.output, fromPermuted.output)).toBe(0);

  const origInst = await WebAssembly.instantiate(input);
  const nextInst = await WebAssembly.instantiate(first.output);
  const origRun = origInst.instance.exports.run;
  const nextRun = nextInst.instance.exports.run;
  expect(typeof origRun).toBe("function");
  expect(typeof nextRun).toBe("function");
  if (typeof origRun === "function" && typeof nextRun === "function") {
    for (const x of [0, 1, 7, 42]) {
      expect(nextRun(x)).toBe(origRun(x));
    }
  }
});
