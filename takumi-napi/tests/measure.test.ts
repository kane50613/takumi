import { describe, expect, it } from "bun:test";
import { Renderer } from "../src/export";

describe("Renderer.measure", () => {
  const renderer = new Renderer();

  it("should measure a simple container", async () => {
    const node = {
      tagName: "div",
      style: "width: 100px; height: 100px; background-color: red",
    };

    const result = await renderer.measure(node);

    expect(result).toEqual({
      width: 100,
      height: 100,
      transform: [1, 0, 0, 1, 0, 0],
      children: [],
      runs: [],
    });
  });

  it("should measure nested children with layout", async () => {
    const node = {
      tagName: "div",
      style: "display: flex; width: 200px; height: 200px; padding: 10px",
      children: [
        { tagName: "div", style: "display: flex; width: 50px; height: 50px", children: "Hello" },
        { tagName: "div", style: "flex: 1; height: 50px" },
      ],
    };

    const result = await renderer.measure(node);

    expect(result).toMatchObject({
      width: 200,
      height: 200,
      transform: [1, 0, 0, 1, 0, 0],
      runs: [],
    });

    expect(result.children).toHaveLength(2);
    expect(result.children[0]).toMatchObject({
      width: 50,
      height: 50,
      transform: [1, 0, 0, 1, 10, 10],
      runs: [],
    });
    expect(result.children[1]).toMatchObject({
      width: 130,
      height: 50,
      transform: [1, 0, 0, 1, 60, 10],
      children: [],
      runs: [],
    });
    expect(result.children[0]?.children).toHaveLength(1);
    expect(result.children[0]?.children[0]).toMatchObject({
      height: 50,
      transform: [1, 0, 0, 1, 10, 10],
      children: [],
    });
  });

  it("should include transforms", async () => {
    const node = {
      tagName: "div",
      style:
        "width: 100px; height: 100px; transform: translateX(50px) scale(2); transform-origin: 0 0",
    };

    const result = await renderer.measure(node);

    expect(result).toEqual({
      width: 100,
      height: 100,
      transform: [2, 0, 0, 2, 50, 0],
      children: [],
      runs: [],
    });
  });
});
