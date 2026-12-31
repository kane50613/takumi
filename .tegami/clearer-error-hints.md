---
packages:
  "@takumi-rs/helpers": patch
  takumi-pdf: patch
  takumi-cli: patch
---

# Clearer hints for relative font paths, uncovered PDF characters, and root paths

Passing a relative path such as `"./fonts/Brand.woff2"` to `fonts` now explains that string entries are fetched as URLs and to read local files into `{ data }`. `PdfError::UncoveredCharacters` now mentions setting `uncoveredText` to `"placeholder"` or `"blank"`. In `takumi-cli`, a denied path directly under `/` or a drive root now explains that a leading `/` resolves from the filesystem root instead of suggesting `--allow-read /`.
