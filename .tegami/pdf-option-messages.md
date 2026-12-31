---
packages:
  "@takumi-rs/core": patch
  takumi-pdf: patch
---

# Clearer errors for `margin` strings and the unknown `page` option

Passing a string other than `"auto"` to `margin` now lists the accepted forms and points to CSS `@page` rules for lengths with units. Passing an unknown `page` option now explains that `size`, `landscape`, and `margin` belong at the top level or in a CSS `@page` rule.

```ts
await render("<p>Hi</p>", { margin: "16mm" });
// Before: Error: InvalidArg, unknown variant `16mm`, expected `auto`
// After:  Error: `margin` takes a number in CSS px, `"auto"`, or `{ top?, right?, bottom?, left? }`, not "16mm". Set `margin` in a CSS `@page` rule for lengths with units.

await render("<p>Hi</p>", { page: { size: "A4" } });
// Before: Warning: ignored the option `page`, since `render` has no option of that name. Did you mean `pages`?
// After:  Warning: ignored the option `page`, since `render` has no option of that name. Pass `size`, `landscape`, and `margin` at the top level, or set them in a CSS `@page` rule. `pages` is for per-page `header` and `footer` overrides.
```
