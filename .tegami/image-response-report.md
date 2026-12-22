---
packages:
  takumi-js: minor
---

# Read warnings from `ImageResponse` with `report: true`

After `await response.ready`, inspect `response.warnings` for the render's warnings. The response body contains only image bytes. Previously, reading the body with `report: true` could throw even after `ready` resolved.

```ts
const response = new ImageResponse(element, { report: true });
await response.ready;

// Before, reading this body could throw even after ready resolved.
// After, the body carries the image and warnings include JSX conversion.
const bytes = await response.arrayBuffer();
const warnings = response.warnings;
```
