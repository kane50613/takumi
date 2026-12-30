---
packages:
  takumi-js: minor
---

# Raw `ImageResponse` sends `nosniff`

`ImageResponse` with `format: "raw"` now sends `X-Content-Type-Options: nosniff`, unless you set that header yourself.
