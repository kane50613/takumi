---
packages:
  takumi-pdf: patch
---

# Repeated emoji with shadows take less time to draw in PDFs

PDF rendering does less work when the same bitmap emoji appears several times on a line with a blurred `text-shadow`.
