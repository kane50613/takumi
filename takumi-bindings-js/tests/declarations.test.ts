import { expect, test } from "bun:test";
import { createElement, type CSSProperties } from "react";
import { container, image, text } from "../src/nodes";
import { fromJsx } from "../src/jsx";
import type { Declarations, NodeMetadata, StyleRule } from "../src/types";

test("custom properties pass through every declaration entry point", async () => {
  const declarations: Declarations = {
    "--accent": "red",
    "--step": 2,
    color: "var(--accent)",
  };
  const metadata: NodeMetadata = { style: declarations, preset: declarations };
  const rule: StyleRule = { selector: ".card", style: declarations };
  const nodes = [
    container({ children: [], ...metadata }),
    text({ text: "hello", ...metadata }),
    image({ src: "image.png", ...metadata }),
  ];

  for (const node of nodes) {
    expect(node.style).toEqual(rule.style);
    expect(node.preset).toEqual(declarations);
  }
  expect(text({ text: "hello", style: { "--accent": "red" } }).style).toEqual({
    "--accent": "red",
  });
  const reactStyle: CSSProperties = declarations;
  const jsx = await fromJsx(createElement("div", { style: reactStyle }));
  expect(jsx).toEqual([
    {
      tagName: "div",
      attributes: {},
      style: "--accent:red;--step:2;color:var(--accent)",
      children: [],
    },
  ]);
});
