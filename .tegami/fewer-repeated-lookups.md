---
packages:
  takumi-core: patch
  takumi-js: patch
  "@takumi-rs/helpers": patch
---

# Long lists take less time to prepare

Documents with many different emoji, missing characters or font families, and a `<select multiple>` with many options, are prepared faster. Downloads that arrive in many small pieces use less memory. The resource cache now counts the bookkeeping of each small image towards its limit.
