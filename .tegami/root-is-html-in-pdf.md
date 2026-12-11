---
packages:
  takumi-core: patch
  takumi-pdf: patch
---

# `:root` matches `<html>` in a PDF

In a PDF, `:root` now matches the document's root element, such as `<html>`. It used to match the box takumi-pdf lays the page content out in, which sits above `<html>`. So:

- A `:root` rule beats an `html` rule by specificity, as it does in Chrome.
- `:root > body` and `html:root` match.
- Custom properties declared on `:root` resolve after a rule on `<html>` overrides what they refer to, so a theme such as `[data-theme="dark"]` takes effect.

No selector reaches that layout box anymore, so a `*` rule no longer adds its margin or padding around the page content.
