import type { Node } from "@takumi-rs/helpers";
import { expect, spyOn, test } from "bun:test";
import { testWarnings, testRasterWarnings } from "../../takumi-bindings-js/tests/on-warning";
import { Renderer, type PreparedSource } from "../bundlers/node";

const renderer = new Renderer();
const size = { width: 24, height: 24 };

testWarnings((source, options) => renderer.render(source, { ...size, ...options }));

testRasterWarnings<PreparedSource>(renderer);

test("reports a selector over the matching limit and applies the rest of the list", async () => {
  const messages: string[] = [];
  const pixels = await renderer.render('<div class="title"></div>', {
    ...size,
    format: "raw",
    css: [`.title, ${"li + ".repeat(193)}li { background: red; width: 24px; height: 24px }`],
    onWarning: ({ message }) => messages.push(message),
  });

  expect(messages.filter((message) => message.includes("combinators"))).toHaveLength(1);
  expect(pixels.subarray(0, 4)).toEqual(new Uint8Array([255, 0, 0, 255]));
});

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

test("equal declarations on different elements each warn", async () => {
  const codes: string[] = [];
  await renderer.render('<div style="colr:1"></div><p style="colr:1"></p><b style="colr:1"></b>', {
    ...size,
    fonts: [],
    onWarning: ({ code }) => codes.push(code),
  });
  expect(codes).toEqual(Array(3).fill("unsupported-css"));
});

test("cached SVG warnings follow each render's fonts", async () => {
  const data = await Bun.file(
    new URL("../../assets/fonts/geist/Geist%5Bwght%5D.woff2", import.meta.url),
  ).arrayBuffer();
  const svg =
    '<svg xmlns="http://www.w3.org/2000/svg" width="60" height="30"><text y="20" font-family="Foo">Hi</text></svg>';
  const node: Node = {
    type: "image",
    width: 60,
    height: 30,
    src: "data:image/svg+xml," + encodeURIComponent(svg),
  };
  for (const first of [true, false]) {
    const r = new Renderer();
    const draw = async (loaded: boolean) => {
      const messages: string[] = [];
      await r.render(node, {
        width: 60,
        height: 30,
        fonts: loaded ? [{ name: "Foo", data }] : [],
        onWarning: ({ code, message }) => {
          if (code === "unresolved-font-family") {
            messages.push(message);
          }
        },
      });
      expect(messages).toEqual(loaded ? [] : [expect.stringContaining("Foo")]);
    };
    await draw(first);
    await draw(!first);
    await Promise.all([draw(true), draw(false)]);
  }
});

function twoFrameGif(secondCode: string): Buffer<ArrayBuffer> {
  const frame = "21f904000a0000002c00000000010001000002";
  return Buffer.from(
    "47494638396101000100800000000000ffffff" +
      frame +
      "02440100" +
      frame +
      "02" +
      secondCode +
      "01003b",
    "hex",
  );
}

test("a GIF whose second frame has an invalid code falls back silently", async () => {
  const data = twoFrameGif("2c");
  const printed = spyOn(console, "warn").mockImplementation(() => {});
  try {
    await new Renderer().render(
      { type: "image", src: "cut.gif", width: 24, height: 24 },
      { ...size, timeMs: 100, images: [{ src: "cut.gif", data }] },
    );
    expect(printed).not.toHaveBeenCalled();
  } finally {
    printed.mockRestore();
  }
});

test("SVG export selects the second GIF frame at 100 ms", async () => {
  const data = twoFrameGif("4c");
  const node: Node = { type: "image", width: 24, height: 24, src: "two.gif" };
  const options = { ...size, images: [{ src: "two.gif", data }] };
  const later = { ...options, timeMs: 100 };
  expect(await renderer.render(node, later)).not.toEqual(await renderer.render(node, options));
  expect(await renderer.renderSvg(node, later)).not.toEqual(
    await renderer.renderSvg(node, options),
  );
});

test("an explicit monospace request warns even after a code preset", async () => {
  const messages: string[] = [];
  await new Renderer().render('<code>a</code><p style="font-family: monospace">b</p>', {
    ...size,
    onWarning: ({ code, message }) => {
      if (code === "unresolved-font-family") {
        messages.push(message);
      }
    },
  });
  expect(messages).toEqual([expect.stringContaining('generic: "monospace"')]);
});
