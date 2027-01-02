import { afterEach, beforeEach, describe, expect, spyOn, test } from "bun:test";
import { measure, render, renderAnimation, renderSvg } from "../src";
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

  test("hints timeMs for time and emoji for emojiType", async () => {
    const warnings: string[] = [];
    const options = {
      ...size,
      time: 500,
      emojiType: "twemoji",
      onWarning: (w: { message: string }) => warnings.push(w.message),
    };

    await render("<p>a</p>", options);

    expect(warnings).toEqual([
      "ignored the option `time`, since `render` has no option of that name. Use `timeMs` for the animation timestamp in milliseconds.",
      "ignored the option `emojiType`, since `render` has no option of that name. Use `emoji` to choose the emoji set.",
    ]);
  });

  test("throws a clear error when format is svg or renderAnimation gets an array", async () => {
    await expect(render("<p>a</p>", { ...size, format: "svg" } as never)).rejects.toThrow(
      "renderSvg",
    );

    await expect(
      (renderAnimation as unknown as (a: unknown, b: unknown) => Promise<Uint8Array>)(
        [{ node: "<p>a</p>", durationMs: 100 }],
        { width: 20, height: 20, fps: 10, format: "webp" },
      ),
    ).rejects.toThrow("takes one options object");
  });
});
