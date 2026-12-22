import { expect, test } from "bun:test";
import { createElement, type CSSProperties } from "react";
import { container, image, text } from "../src/nodes";
import { fromJsx } from "../src/jsx";
import type { Declarations, NodeMetadata } from "../src/types";

test("custom properties pass through every declaration entry point", async () => {
  const declarations: Declarations = {
    "--accent": "red",
    "--step": 2,
    color: "var(--accent)",
  };
  const metadata: NodeMetadata = { style: declarations, preset: declarations };
  const css = "--accent:red;--step:2;color:var(--accent)";
  const elements = [
    container({ children: [], ...metadata }),
    text({ text: "hello", ...metadata }),
    image({ src: "image.png", ...metadata }),
  ];

  for (const { style } of elements) {
    expect(style).toBe(`${css};${css}`);
  }
  expect(text("hello", { "--accent": "red" }).style).toBe("--accent:red");
  const reactStyle: CSSProperties = declarations;
  const jsx = await fromJsx(createElement("div", { style: reactStyle }));
  expect(jsx).toEqual([
    {
      tagName: "div",
      attributes: {},
      style: css,
      children: [],
    },
  ]);
});
