import { describe, expect, test } from "bun:test";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { toNativeSource } from "@takumi-rs/bindings-js";
import { Renderer } from "../index";
import { renderNative } from "./native";

const renderer = new Renderer();

await renderer.registerFont(
  await readFile(join(import.meta.dir, "../../assets/fonts/geist/Geist[wght].woff2")),
);

const options = { width: 240, height: 120, format: "raw" as const };

/** `levels` elements deep, with `deepest` as the innermost child. */
const nested = (levels: number, deepest: unknown = "deep"): unknown =>
  Array.from({ length: levels }).reduce<unknown>(
    (child) => ({ tag: "div", children: child }),
    deepest,
  );

const card = {
  tag: "div",
  style:
    "display: flex; flex-direction: column; width: 100%; height: 100%; padding: 10px 14px; border-radius: 10.25px; background-color: #141b33; opacity: 0.7; gap: 2px",
  children: [
    { tag: "div", style: "font-size: 13.5px; color: #8b93a7", children: "CPU · node-07 😀" },
    {
      tag: "div",
      style: "font-size: 22px; font-weight: 600; letter-spacing: -0.4px",
      children: ["42.7", " %", null, false],
    },
    { tag: "img", attrs: { src: "https://example.com/a.png", width: undefined, height: 10 } },
  ],
};

/** The pixels and the warnings of a render of `source`. */
async function renderOf(source: unknown) {
  const { output, warnings } = await renderNative(renderer, source, options);

  return { output, warnings: warnings.map(({ message }) => message) };
}

/** What a render of `source` rejects with, or `undefined` once it renders. */
async function failureOf(source: unknown) {
  return Promise.resolve()
    .then(() => renderNative(renderer, source, options))
    .then(
      () => undefined,
      (error: unknown) => error,
    );
}

describe("toNativeSource", () => {
  test("passes a plain tree as JSON, with undefined kept as null", () => {
    const source = toNativeSource(card);

    expect(source).toHaveProperty("json", expect.stringContaining('"width":null'));
  });

  test("passes HTML as it is", () => {
    expect(toNativeSource("<div>x</div>")).toBe("<div>x</div>");
  });

  test.each([
    ["bytes", { tag: "img", attrs: { src: new Uint8Array([1, 2, 3]) } }],
    ["a lone surrogate", { tag: "div", children: "cut \uD83D" }],
    ["a non-finite number", { tag: "div", children: Number.NaN }],
    ["a class instance", { tag: "div", attrs: { title: new Date(0) } }],
    ["a bigint", { tag: "div", attrs: { title: 1n } }],
    ["a function", { tag: "div", attrs: { title: () => "p" } }],
    [
      "a string past 64 KiB",
      { tag: "img", attrs: { src: `data:image/png;base64,${"A".repeat(64 * 1024)}` } },
    ],
  ])("keeps a tree holding %s as the tree", (_, tree) => {
    expect(toNativeSource(tree)).toEqual(tree);
  });

  test("passes JSON only as deep as the native parser reads", async () => {
    const deepest = nested(127);
    const deeper = nested(128);
    const source = toNativeSource(deepest);

    expect(source).toHaveProperty("json");
    expect((await renderOf(source)).output).toEqual((await renderOf(deepest)).output);
    expect(toNativeSource(deeper)).toEqual(deeper);
    await expect(renderNative(renderer, { json: JSON.stringify(deeper) }, options)).rejects.toThrow(
      "recursion limit exceeded",
    );
  });

  test("keeps a cyclic tree as the tree", () => {
    const tree: { tag: string; children: unknown[] } = { tag: "div", children: [] };

    tree.children.push(tree);
    expect(toNativeSource(tree)).toEqual(tree);
  });
});

describe("a JSON source", () => {
  test("renders the same pixels as the tree", async () => {
    const source = toNativeSource(card);

    expect(source).toHaveProperty("json");
    expect(await renderOf(source)).toEqual(await renderOf(card));
  });

  test("renders a list of trees as the list", async () => {
    const list = [
      { tag: "style", children: "p { color: red }" },
      { tag: "p", children: "x" },
    ];

    expect(await renderOf({ json: JSON.stringify(list) })).toEqual(await renderOf(list));
  });

  test("renders a tree nested as deep as the JSON parser reads", async () => {
    const tree = nested(127);

    expect(await renderOf({ json: JSON.stringify(tree) })).toEqual(await renderOf(tree));
  });

  test("warns about an unsupported property as the tree does", async () => {
    const tree = { tag: "div", style: "widht: 12px", children: "x" };
    const fromTree = await renderOf(tree);

    expect(fromTree.warnings).toHaveLength(1);
    expect(await renderOf({ json: JSON.stringify(tree) })).toEqual(fromTree);
  });

  test.each([
    ["no tag", { children: "x" }],
    ["a v2 node", { type: "text", text: "x" }],
    ["a key outside the element", { tag: "div", text: "x" }],
    ["an html key beside an element key", { tag: "div", html: "<b>x</b>" }],
  ])("rejects %s as invalid input, as the tree is", async (_, tree) => {
    const fromTree = await failureOf(tree);
    const fromJson = await failureOf({ json: JSON.stringify(tree) });

    expect(fromTree).toMatchObject({ code: "invalid-input" });
    expect(fromJson).toMatchObject({
      code: "invalid-input",
      message: fromTree instanceof Error ? fromTree.message : "",
    });
  });

  test("rejects malformed JSON as invalid input", async () => {
    expect(await failureOf({ json: '{ "tag": "div"' })).toMatchObject({ code: "invalid-input" });
  });

  test("rejects a tree nested past the limit", async () => {
    const tree = nested(513);
    const source = toNativeSource(tree);

    expect(source).not.toHaveProperty("json");
    expect(await failureOf(source)).toMatchObject({
      code: "invalid-input",
      message: expect.stringContaining("deeper than"),
    });
  });
});
