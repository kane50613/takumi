import { describe, expect, test } from "bun:test";
import { createElement } from "react";
import { isNode } from "@takumi-rs/helpers";
import { defaultStylePresets } from "@takumi-rs/helpers/jsx";
import { toNativeSource } from "../src/node-source";
import { resolveDocument } from "../src/document";
import { lazy, sheetsOf } from "../src/wasm-renderer";

describe("resolveDocument", () => {
  test("keeps HTML and node trees as they are", async () => {
    const tree = { type: "text" as const, text: "a" };

    expect(await resolveDocument("<p>a</p>")).toEqual({ node: "<p>a</p>", css: [] });
    expect(await resolveDocument(tree)).toEqual({ node: tree, css: [] });
  });

  test("renders JSX whose element type a node tree also uses", async () => {
    const element = createElement("image", { href: "a.png" });

    expect(isNode(element)).toBeFalse();
    expect((await resolveDocument(element)).node).not.toBe(element);
  });

  test("rejects bytes", async () => {
    const bytes = new TextEncoder().encode("<p>a</p>");
    for (const input of [bytes, bytes.buffer]) {
      await expect(Reflect.apply(resolveDocument, undefined, [input])).rejects.toThrow(TypeError);
    }
  });
});

test("sheetsOf puts the option's sheets before the document's", () => {
  expect(sheetsOf("a {}", ["b {}"])).toEqual(["a {}", "b {}"]);
  expect(sheetsOf(["a {}"], [])).toEqual(["a {}"]);
  expect(sheetsOf(undefined, [])).toBeUndefined();
});

test("lazy creates its value once", () => {
  let made = 0;
  const value = lazy(() => ++made);

  expect([value(), value()]).toEqual([1, 1]);
});

test("only unchanged built-in presets cross as tag names", async () => {
  const { node } = await resolveDocument(createElement("div"));
  if (typeof node === "string") {
    throw new Error("expected a node");
  }
  expect(node.preset).toBe(defaultStylePresets.div);
  expect(node.preset).toEqual({ display: "block" });
  const wire = () => {
    const source = toNativeSource(node);
    if (typeof source === "string" || !("json" in source)) {
      throw new Error("expected JSON");
    }
    return source.json;
  };
  expect(wire()).toContain('"preset":"div"');
  const preset = defaultStylePresets.div;
  if (!preset) {
    throw new Error("missing div preset");
  }
  try {
    preset.display = "flex";
    expect(wire()).toContain('"preset":{"display":"flex"}');
  } finally {
    preset.display = "block";
  }
  node.preset = { display: "block" };
  expect(wire()).toContain('"preset":{"display":"block"}');
});
