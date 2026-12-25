import { expect, test } from "bun:test";
import { fitFontSize, measure } from "../src";

const title = (text: string) => (fontSize: number) => (
  <h1 style={{ margin: 0, fontSize, lineHeight: 0.94 }}>{text}</h1>
);

test("the size found wraps to maxLines and one px more does not", async () => {
  const content = title("Senior Site Reliability Engineer");
  const fontSize = await fitFontSize(content, { width: 720, min: 48, max: 108, maxLines: 2 });

  if (fontSize === null) {
    throw new Error("the title should fit");
  }

  const lines = async (size: number) =>
    Math.round((await measure(content(size), { width: 720 })).height / (size * 0.94));

  expect(await lines(fontSize)).toBe(2);
  expect(await lines(fontSize + 1)).toBe(3);
});

test("a short title takes max, and one too long for min takes none", async () => {
  const options = { width: 720, min: 48, max: 108, maxLines: 1 };

  expect(await fitFontSize(title("Hi"), options)).toBe(108);
  expect(await fitFontSize(title("word ".repeat(40)), options)).toBeNull();
});

test("the content stays within height", async () => {
  const content = title("Senior Site Reliability Engineer");
  const options = { width: 720, min: 20, max: 200 };
  const fontSize = await fitFontSize(content, { ...options, height: 120 });

  expect((await measure(content(fontSize ?? 0), { width: 720 })).height).toBeLessThanOrEqual(120);
  expect(fontSize).toBeLessThan((await fitFontSize(content, { ...options, height: 400 })) ?? 0);
});

test("a word wider than its box does not fit", async () => {
  const content = title("Donaudampfschifffahrtsgesellschaft");
  const fontSize = await fitFontSize(content, { width: 720, min: 10, max: 108 });
  const widest = async (size: number) =>
    Math.max(...(await measure(content(size), { width: 720 })).runs.map((run) => run.width));

  expect(await widest(fontSize ?? 0)).toBeLessThanOrEqual(720.5);
  expect(await widest((fontSize ?? 0) + 1)).toBeGreaterThan(720.5);
});

test("mixed sizes on one line count as one line", async () => {
  const content = (fontSize: number) => (
    <p style={{ margin: 0, fontSize }}>
      Big <small style={{ fontSize: "0.3em" }}>small</small> <sup>up</sup>
    </p>
  );

  expect(await fitFontSize(content, { width: 720, min: 40, max: 60, maxLines: 1 })).toBe(60);
});

test("min above max throws", async () => {
  await expect(fitFontSize(title("Hi"), { min: 20, max: 10 })).rejects.toThrow(
    "`min` must not be larger",
  );
});
