import { expect, test } from "bun:test";
import * as entry from "../src";
import { container, fromV2Node, image, render, text } from "../src/helpers";

const size = { width: 64, height: 32, format: "raw" } as const;

test("2.x node builders make the element tree their node stands for", async () => {
  const built = container({
    tagName: "div",
    style: { display: "flex", backgroundColor: "red" },
    children: [text("Hello", { color: "white" }), text({ text: "there", tw: "text-xs" })],
  });
  const converted = fromV2Node({
    type: "container",
    tagName: "div",
    style: { display: "flex", backgroundColor: "red" },
    children: [
      { type: "text", text: "Hello", style: { color: "white" } },
      { type: "text", text: "there", tw: "text-xs" },
    ],
  });

  expect(built).toEqual(converted);
  expect(await render(built, size)).toEqual(await render(converted, size));
});

test("image makes an img element", () => {
  expect(image({ src: "a.png", width: 8 })).toEqual({
    tagName: "img",
    attributes: { src: "a.png", width: 8 },
    style: undefined,
  });
});

test("the main entry leaves the 2.x node helpers out", () => {
  expect(Object.keys(entry)).not.toContainAnyValues(["container", "text", "image", "fromV2Node"]);
});
