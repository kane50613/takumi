import type { Node } from "@takumi-rs/helpers";
import { expect, spyOn, test } from "bun:test";
import { testWarnings, testRasterWarnings } from "../../takumi-bindings-js/tests/on-warning";
import { Renderer, type PreparedSource } from "../bundlers/node";

const renderer = new Renderer();
const size = { width: 24, height: 24 };

testWarnings((source, options) => renderer.render(source, { ...size, ...options }));

testRasterWarnings<PreparedSource>(renderer);

test("a wasm trap during a read leaves no receiver for the next call", async () => {
  // (module (func (export "trap") unreachable))
  const module = new WebAssembly.Module(
    Buffer.from("0061736d0100000001040160000003020100070801047472617000000a05010300000b", "hex"),
  );
  const { trap } = new WebAssembly.Instance(module).exports;
  if (typeof trap !== "function") {
    throw new Error("missing trap");
  }

  // Skip the JSON fast path. The wasm deserializer enumerates the nested node.
  const child: Node = {
    type: "container",
    get style(): never {
      trap();
      throw new Error("expected a trap");
    },
  };
  const source: Node & { toJSON(): never } = {
    type: "container",
    children: [child],
    toJSON() {
      throw new Error("read as an object");
    },
  };
  const printed = spyOn(console, "warn").mockImplementation(() => {});
  const received: string[] = [];
  try {
    await expect(
      renderer.render(source, { ...size, onWarning: (warning) => received.push(warning.message) }),
    ).rejects.toBeInstanceOf(WebAssembly.RuntimeError);
    await renderer.render('<div style="after-trap: 1"></div>', size);
    expect(printed).toHaveBeenCalledWith(expect.stringContaining("after-trap"));
    expect(received).toEqual([]);
    await renderer.render('<div style="fresh-call: 1"></div>', {
      ...size,
      onWarning: (warning) => received.push(warning.message),
    });
    expect(received).toEqual([expect.stringContaining("fresh-call")]);
    expect(printed).toHaveBeenCalledTimes(1);
  } finally {
    printed.mockRestore();
  }
});
