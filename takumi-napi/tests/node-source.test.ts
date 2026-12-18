import { describe, expect, spyOn, test } from "bun:test";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { container, image, text } from "@takumi-rs/bindings-js/nodes";
import { type Declarations } from "../src/export";
import { type Node, Renderer } from "../index";
import { toNativeSource } from "@takumi-rs/bindings-js";

const renderer = new Renderer();

await renderer.registerFont(
  await readFile(join(import.meta.dir, "../../assets/fonts/geist/Geist[wght].woff2")),
);

const options = { width: 240, height: 120, format: "raw" as const };

/** `levels` nodes deep: 2 * `levels` - 1 JSON levels, one more with `style`. */
const nested = (levels: number, style?: Declarations): Node =>
  Array.from({ length: levels - 1 }).reduce<Node>(
    (child) => container({ children: [child] }),
    text({ text: "deep", style }),
  );

const card = container({
  style: {
    display: "flex",
    flexDirection: "column",
    width: "100%",
    height: "100%",
    padding: "10px 14px",
    borderRadius: 10.25,
    backgroundColor: "#141b33",
    opacity: 0.7,
    gap: 2,
    fontFamily: undefined,
  },
  children: [
    text({ text: "CPU · node-07 😀", style: { fontSize: 13.5, color: "#8b93a7" } }),
    text({ text: "42.7 %", style: { fontSize: 22, fontWeight: 600, letterSpacing: -0.4 } }),
    image({ src: "https://example.com/a.png", width: undefined, height: 10 }),
  ],
});

describe("toNativeSource", () => {
  test("passes a plain tree as JSON, with undefined kept as null", () => {
    const source = toNativeSource(card);

    expect(source).toHaveProperty("json", expect.stringContaining('"fontFamily":null'));
  });

  test.each([
    ["bytes", image({ src: new Uint8Array([1, 2, 3]) as unknown as string })],
    ["a lone surrogate", text({ text: "cut \uD83D" })],
    ["a non-finite number", text({ text: "x", style: { fontSize: Number.NaN } })],
    ["a class instance", { ...text({ text: "x" }), tagName: new Date(0) } as unknown as Node],
    ["a bigint", { ...text({ text: "x" }), tagName: 1n } as unknown as Node],
    ["a function", { ...text({ text: "x" }), tagName: () => "p" } as unknown as Node],
    ["a string past 64 KiB", image({ src: `data:image/png;base64,${"A".repeat(64 * 1024)}` })],
  ])("keeps a tree holding %s as the tree", (_, node) => {
    expect(toNativeSource(node)).toEqual(node);
  });

  test("passes JSON only as deep as the native parser reads", async () => {
    const deepest = nested(64);
    const deeper = nested(64, { fontSize: 12 });
    const source = toNativeSource(deepest);

    expect(source).toHaveProperty("json");
    expect(
      Buffer.compare(
        await renderer.render(source, options),
        await renderer.render(deepest, options),
      ),
    ).toBe(0);
    expect(toNativeSource(deeper)).toEqual(deeper);
    await expect(renderer.render({ json: JSON.stringify(deeper) }, options)).rejects.toThrow(
      "recursion limit exceeded",
    );
  });

  test("keeps a cyclic tree as the tree", () => {
    const node = container({ children: [] });

    node.children?.push(node);
    expect(toNativeSource(node)).toEqual(node);
  });
});

describe("a JSON source", () => {
  test("renders the same pixels as the tree", async () => {
    const fromTree = await renderer.render(card, options);
    const fromJson = await renderer.render(toNativeSource(card), options);

    expect(Buffer.compare(fromJson, fromTree)).toBe(0);
  });

  test("renders a tree nested as deep as the tree allows", async () => {
    const node = nested(512);
    const fromTree = await renderer.render(node, options);
    const fromJson = await renderer.render(toNativeSource(node), options);

    expect(Buffer.compare(fromJson, fromTree)).toBe(0);
  });

  test.each([
    ["an unreadable value", text({ text: "x", style: { width: "wider" } })],
    [
      "a value of the wrong type",
      text({ text: "x", style: { justifyContent: 123 as unknown as "center" } }),
    ],
  ])("warns about %s as the tree does", async (_, node) => {
    const warnings = async (source: Node | string | { json: string }) => {
      const warn = spyOn(console, "warn").mockImplementation(() => {});

      try {
        await renderer.render(source, options);
        // A warning logged on a worker thread prints on the JS thread's next turn.
        await new Promise((resolve) => setImmediate(resolve));

        return warn.mock.calls.map(([message]) => String(message));
      } finally {
        warn.mockRestore();
      }
    };
    const fromTree = await warnings(node);

    expect(fromTree).toHaveLength(1);
    expect(await warnings(toNativeSource(node))).toEqual(fromTree);
  });

  test.each([
    ["no type", { text: "x" } as unknown as Node],
    ["nesting past the limit", nested(513)],
  ])("fails on %s with the tree's message", async (_, node) => {
    const message = (source: Node | string | { json: string }) =>
      Promise.resolve()
        .then(() => renderer.render(source, options))
        .then(
          () => "rendered",
          (error: Error) => error.message,
        );

    const fromTree = await message(node);

    expect(fromTree).not.toBe("rendered");
    expect(await message(toNativeSource(node))).toBe(fromTree);
  });
});
