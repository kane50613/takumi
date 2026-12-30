import type { CssInput, MediaRule } from "@takumi-rs/helpers";
import { expect, test } from "bun:test";

export function testRuleDepth(draw: (css: CssInput) => Promise<Uint8Array>): void {
  const red: CssInput = { selector: "div", style: { background: "red", width: 1, height: 1 } };
  const pixels = new Uint8Array([255, 0, 0, 255]);
  const limit = "CSS rule objects nest deeper than 75 levels";

  test("a rule at the nesting limit applies and one level more is an error", async () => {
    let rule: CssInput = red;
    for (let level = 1; level < 75; level++) {
      rule = { media: "all", rules: [rule] };
    }
    expect(new Uint8Array(await draw(rule))).toEqual(pixels);
    await expect(draw({ media: "all", rules: [rule] })).rejects.toThrow(limit);
    expect(new Uint8Array(await draw(red))).toEqual(pixels);
  });

  test("a rule that contains itself reaches the same limit", async () => {
    const rule: MediaRule = { media: "all", rules: [] };
    rule.rules.push(rule);
    await expect(draw(rule)).rejects.toThrow(limit);
    expect(new Uint8Array(await draw(red))).toEqual(pixels);
  });
}
