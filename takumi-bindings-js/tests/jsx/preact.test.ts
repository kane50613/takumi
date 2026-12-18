import { describe, expect, test } from "bun:test";
import { h } from "preact";
import { fromJsx } from "../../src/jsx";

describe("preact trees traverse natively", () => {
  test("renders components", async () => {
    const Label = ({ text }: { text: string }) => h("p", { tw: "font-bold" }, text);

    const tree = await fromJsx(h("div", null, h(Label, { text: "count 7" })));

    expect(tree).toEqual([
      {
        tagName: "div",
        attributes: {},
        children: [{ tagName: "p", attributes: { tw: "font-bold" }, children: ["count 7"] }],
      },
    ]);
  });

  test("keeps inline styles from preact host elements", async () => {
    const tree = await fromJsx(h("div", { style: { backgroundColor: "red" } }, "styled"));

    expect(tree).toEqual([
      { tagName: "div", attributes: {}, style: "background-color:red", children: ["styled"] },
    ]);
  });
});
