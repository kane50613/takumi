import { afterAll, describe, expect, spyOn, test } from "bun:test";
import { container, text } from "@takumi-rs/helpers";
import { toNativeSource } from "@takumi-rs/bindings-js";
import { type Node, Renderer } from "../bundlers/node";

const renderer = new Renderer();
const inner = renderer["inner"];
const options = { width: 64, height: 32, format: "raw" } as const;

afterAll(() => renderer.free());

const card = container({
  style: { width: 64, height: 32, backgroundColor: "rgb(30, 64, 175)", padding: 4 },
  children: [text("Hi", { color: "white", fontSize: 12 })],
});

describe("a JSON source", () => {
  test("renders the same pixels as the tree", () => {
    const source = toNativeSource(card);

    expect(source).toHaveProperty("json");
    expect(Buffer.compare(inner.render(source, options), inner.render(card, options))).toBe(0);
  });

  test.each([
    ["an unreadable value", text("x", { width: "wider" })],
    ["a value of the wrong type", text("x", { justifyContent: 123 as unknown as "center" })],
  ])("warns about %s as the tree does", (_, node) => {
    const warnings = (source: Parameters<typeof inner.render>[0]) => {
      const warn = spyOn(console, "warn").mockImplementation(() => {});

      try {
        inner.render(source, options);

        return warn.mock.calls.map(([message]) => String(message));
      } finally {
        warn.mockRestore();
      }
    };
    const fromTree = warnings(node);

    expect(fromTree).toHaveLength(1);
    expect(warnings(toNativeSource(node))).toEqual(fromTree);
  });

  test.each([["no type", { text: "x" } as unknown as Node]])(
    "fails on %s with the tree's message",
    (_, node) => {
      const message = (source: Parameters<typeof inner.render>[0]) => {
        try {
          inner.render(source, options);
          return "rendered";
        } catch (error) {
          return error instanceof Error ? error.message : String(error);
        }
      };

      const fromTree = message(node);

      expect(fromTree).not.toBe("rendered");
      expect(message(toNativeSource(node))).toBe(fromTree);
    },
  );
});

test("each render and prepare reads its own root when a string is too long for JSON", async () => {
  const tree = container({ className: "x".repeat(65537), children: [text("A")] });
  const first = renderer.render(tree, options);
  tree.children = [text("B")];
  const second = renderer.render(tree, options);
  const a = await renderer.render(container({ children: [text("A")] }), options);
  const b = await renderer.render(container({ children: [text("B")] }), options);
  expect(a).not.toEqual(b);
  expect(await first).toEqual(a);
  expect(await second).toEqual(b);

  const preparedB = await renderer.prepare(tree, { width: 64, height: 32 });
  tree.children = [text("A")];
  const preparedA = await renderer.prepare(tree, { width: 64, height: 32 });
  expect(await renderer.render(preparedB, { format: "raw" })).toEqual(b);
  expect(await renderer.render(preparedA, { format: "raw" })).toEqual(a);
});

test("a prepared tree keeps the child it read during preparation", async () => {
  const child = text("A");
  const tree = container({
    children: [text("x".repeat(65537), { display: "none" }), child],
  });
  const prepared = await renderer.prepare(tree, { width: 64, height: 32 });
  child.text = "B";
  const actual = await renderer.render(prepared, { format: "raw" });

  expect(actual).toEqual(await renderer.render(container({ children: [text("A")] }), options));
  expect(actual).not.toEqual(await renderer.render(tree, options));
});
