---
packages:
  takumi-cli: minor
  takumi-pdf: minor
  takumi-core: minor
---

# Make PDF/A, PDF/UA and invoice files from the command line

`takumi pdf` takes `--standard`, `--attach`, `--creation-date` and `--no-tagged`, and reads the title, language and metadata from the document's `<title>`, `<html lang>` and `<meta>` elements.

```sh
takumi pdf invoice.html -o invoice.pdf --standard 3b --creation-date 2026-08-06 \
  --attach "invoice.xml;mimeType=text/xml;description=Invoice 1042;relationship=alternative"
```
