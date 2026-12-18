import { expect, test } from "bun:test";
import { render } from "../src";

const node = <div style={{ width: 10, height: 10 }} className="box" />;
const sheet = ".box { background: rgb(255, 0, 0); }";
const raw = { width: 10, height: 10, format: "raw" } as const;

test("css string renders like a list holding it", async () => {
  const fromString = await render(node, { ...raw, css: sheet });
  const fromList = await render(node, { ...raw, css: [sheet] });

  expect(fromString).toEqual(fromList);
  expect(Array.from(fromString.slice(0, 4))).toEqual([255, 0, 0, 255]);
});
