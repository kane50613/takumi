---
packages:
  "@takumi-rs/helpers": patch
  takumi-pdf: patch
  takumi-cli: patch
---

# Clearer hints for relative font paths, uncovered PDF characters, and root paths

A relative path in `fonts` now explains that a string is fetched as a URL.

```js
await render(card, { fonts: ["./fonts/Brand.woff2"] });
// Before: the error of `fetch`
// After: Cannot fetch relative font path "./fonts/Brand.woff2". Pass a full http(s) URL, or read the file and pass its bytes in { data }.
```

`PdfError::UncoveredCharacters` now mentions setting `uncoveredText` to `"placeholder"` or `"blank"`. In `takumi-cli`, a denied path directly under `/` or a drive root now explains that a leading `/` resolves from the filesystem root instead of suggesting `--allow-read /`.
