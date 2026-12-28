import { afterEach, beforeEach, describe, expect, spyOn, test } from "bun:test";
import { measure, render, renderSvg } from "../src";
import { ImageResponse } from "../src/response";

const size = { width: 20, height: 20 };

describe("unknown options", () => {
  let warn: ReturnType<typeof spyOn<Console, "warn">>;

  beforeEach(() => {
    warn = spyOn(console, "warn").mockImplementation(() => {});
  });

  afterEach(() => {
    warn.mockRestore();
  });

  test("warns once, with the name that is close", async () => {
    const options = { ...size, heigth: 315 };

    await render("<p>a</p>", options);
    await render("<p>a</p>", options);

    expect(warn.mock.calls).toEqual([
      [
        "takumi: ignored the option `heigth`, since `render` has no option of that name. Did you mean `height`?",
      ],
    ]);
  });

  test("names no option when none is close, and names the entry point", async () => {
    const options = { ...size, fps: 30 };

    await measure("<p>a</p>", options);
    await renderSvg("<p>a</p>", options);

    expect(warn.mock.calls).toEqual([
      ["takumi: ignored the option `fps`, since `measure` has no option of that name."],
      ["takumi: ignored the option `fps`, since `renderSvg` has no option of that name."],
    ]);
  });

  test("stays silent about an undefined value", async () => {
    const options = { ...size, widht: undefined };

    await render("<p>a</p>", options);

    expect(warn).not.toHaveBeenCalled();
  });

  test("takes what a ResponseInit has in ImageResponse, under its own name", async () => {
    const options = { ...size, status: 201, statusText: "Made", headers: {}, stauts: 1 };
    const response = new ImageResponse("<p>a</p>", options);

    await response.ready;

    expect(warn.mock.calls).toEqual([
      [
        "takumi: ignored the option `stauts`, since `ImageResponse` has no option of that name. Did you mean `status`?",
      ],
    ]);
  });
});
