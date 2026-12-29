---
packages:
  takumi-pdf: minor
  "takumi-cli": patch
---

# Write PDFs to a file or stream in Rust

Use `takumi_pdf::render_to` to send a PDF to any `std::io::Write`. The CLI writes pages to disk as it renders them. The pages look the same, but object numbers and file IDs can change.

#### Migration

`render` still returns a `Vec<u8>`. To write to an open file, pass it directly. If you match on every `PdfError` variant, handle `PdfError::Io` for write failures.

```diff
- let bytes = takumi_pdf::render(options, &warnings)?;
- file.write_all(&bytes)?;
+ takumi_pdf::render_to(options, &mut file, &warnings)?;
```
