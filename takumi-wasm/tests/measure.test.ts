import { afterAll, describe, expect, it } from "bun:test";
import { container, text } from "@takumi-rs/bindings-js/nodes";
import { Renderer } from "../bundlers/node";

describe("Renderer.measure", () => {
  const renderer = new Renderer();

  afterAll(() => renderer.free());

  it("should measure a simple container", async () => {
    const node = container({
      style: {
        width: 100,
        height: 100,
        backgroundColor: "red",
      },
      children: [],
    });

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
    const node = container({
      style: {
        display: "flex",
        width: 200,
        height: 200,
        padding: 10,
      },
      children: [
        text({
          text: "Hello",
          style: {
            display: "flex",
            width: 50,
            height: 50,
          },
        }),
        container({
          style: {
            flex: 1,
            height: 50,
          },
        }),
      ],
    });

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
});
