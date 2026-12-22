---
packages:
  takumi-js: minor
---

# Read warnings from `ImageResponse` with `report: true`

After `await response.ready`, inspect `response.warnings` for the render's warnings. The response body contains only image bytes. Previously, reading the body with `report: true` could throw even after `ready` resolved.
