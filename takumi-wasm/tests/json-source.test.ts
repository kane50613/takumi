import { afterAll, describe, expect, test } from "bun:test";
import { type TakumiWarning, toNativeSource } from "@takumi-rs/bindings-js";
import { Renderer } from "../bundlers/node";

const renderer = new Renderer();
const inner = renderer["inner"];
const options = { width: 64, height: 32, format: "raw" } as const;

afterAll(() => renderer.free());

/** The output and warnings of a job the wasm binding runs on `source`, throwing what it fails with. */
function renderInner(source: unknown, layout: typeof options) {
  const job = inner.begin(source, layout, { fetch: false, fallbacks: false }, "image");

  try {
    for (;;) {
      const outcome = inner.step(job, {}, []);

      if ("error" in outcome) {
        throw outcome.error;
      }

      if ("output" in outcome) {
        return outcome;
      }
    }
  } finally {
    inner.closeJob(job);
  }
}

/** `levels` elements deep, with `deepest` as the innermost child. */
const nested = (levels: number, deepest: unknown = "deep"): unknown =>
  Array.from({ length: levels }).reduce<unknown>(
    (child) => ({ tagName: "div", children: child }),
    deepest,
  );

const card = {
  tagName: "div",
  style: "width: 64px; height: 32px; background-color: rgb(30, 64, 175); padding: 4px",
  children: {
    tagName: "div",
    style: "color: white; font-size: 12px",
    children: ["Hi", null, false],
  },
};

/** What rendering `source` throws, or `undefined` once it renders. */
function failureOf(source: unknown) {
  try {
    renderInner(source, options);
  } catch (error) {
    return error;
  }

  return undefined;
}

describe("a JSON source", () => {
  test("renders the same pixels as the tree", () => {
    const source = toNativeSource(card);

    expect(source).toHaveProperty("json");
    expect(renderInner(source, options).output).toEqual(renderInner(card, options).output);
  });

  test("renders a tree nested as deep as the JSON parser reads", () => {
    const tree = nested(127);

    expect(renderInner({ json: JSON.stringify(tree) }, options).output).toEqual(
      renderInner(tree, options).output,
    );
  });

  test("warns about an unsupported property as the tree does", () => {
    const tree = { tagName: "div", style: "widht: 12px", children: "x" };
    const warnings = (source: unknown) =>
      renderInner(source, options).warnings.map(({ message }: TakumiWarning) => message);
    const fromTree = warnings(tree);

    expect(fromTree).toHaveLength(1);
    expect(warnings(toNativeSource(tree))).toEqual(fromTree);
  });

  test.each([
    ["no tag", { style: "color: red", children: "x" }],
    ["a v2 node", { type: "text", text: "x" }],
    ["a key outside the element", { tagName: "div", text: "x" }],
    ["an html key beside an element key", { tagName: "div", html: "<b>x</b>" }],
  ])("rejects %s as invalid input, as the tree is", (_, tree) => {
    const fromTree = failureOf(tree);

    expect(fromTree).toMatchObject({ code: "invalid-input" });
    expect(failureOf({ json: JSON.stringify(tree) })).toMatchObject({
      code: "invalid-input",
      message: fromTree instanceof Error ? fromTree.message : "",
    });
  });

  test("rejects malformed JSON as invalid input", () => {
    expect(failureOf({ json: '{ "tagName": "div"' })).toMatchObject({ code: "invalid-input" });
  });

  test("rejects a tree nested past the limit", () => {
    const tree = nested(513);

    expect(failureOf(tree)).toMatchObject({
      code: "invalid-input",
      message: expect.stringContaining("deeper than"),
    });
    expect(failureOf(toNativeSource(tree))).toMatchObject({
      code: "invalid-input",
      message: expect.stringContaining("deeper than"),
    });
  });
});
