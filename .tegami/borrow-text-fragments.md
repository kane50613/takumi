---
packages:
  takumi-core: minor
  takumi: patch
---

# Custom painters can read glyphs directly from a line

In `takumi-core`, `GlyphDevice` now receives a `TextFragment` that borrows the line’s glyphs and font. You can iterate over glyphs and their source ranges without allocating a copy for each paint pass.

#### Migration

```diff
- fn draw_glyph_run(&mut self, run: &PositionedInlineRun, ...) {
-   for glyph in &run.glyph_run.glyphs {
-     let outline = run.resolved_glyphs.get(&glyph.id);
+ fn draw_glyph_run(&mut self, run: &TextFragment<'_>, ...) {
+   for glyph in run.glyphs() {
+     let outline = run.resolved_glyph(glyph.id);

- let runs = &painted.runs.runs;
- let boxes = &painted.runs.inline_boxes;
+ let lines = painted.lines(|_| true);
+ let runs = lines.runs();
+ let boxes = painted.inline_boxes();

- let ranges = &run.glyph_run.cluster_ranges;
+ let ranges = run.clusters();

- let offset = run.glyph_offset(layout);
+ let offset = layout.content_box_offset();
```
