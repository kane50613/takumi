import { expect, test } from "bun:test";
import { type TakumiWarning, warnUnknownOptions } from "../src/warning";

test("warnUnknownOptions prefers a custom hint over near-name suggestions", () => {
  const warnings: TakumiWarning[] = [];
  const known = {
    margin: true as const,
    onWarning: true as const,
    pages: true as const,
    size: true as const,
  };
  const hints = {
    page: "Pass `size`, `landscape`, and `margin` at the top level, or set them in a CSS `@page` rule. `pages` is for per-page `header` and `footer` overrides.",
  };
  const mistaken = { page: { size: "A4" }, szie: "A4" };

  warnUnknownOptions(
    "render",
    {
      ...mistaken,
      onWarning: (warning) => warnings.push(warning),
    },
    known,
    hints,
  );

  expect(warnings).toEqual([
    {
      code: "unknown-option",
      message:
        "ignored the option `page`, since `render` has no option of that name. Pass `size`, `landscape`, and `margin` at the top level, or set them in a CSS `@page` rule. `pages` is for per-page `header` and `footer` overrides.",
    },
    {
      code: "unknown-option",
      message:
        "ignored the option `szie`, since `render` has no option of that name. Did you mean `size`?",
    },
  ]);
});
