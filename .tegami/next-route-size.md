---
packages:
  takumi-pdf: patch
  takumi-paint: patch
---

# Keep Next.js routes small

A Node.js route that imports `takumi-pdf/next` no longer packs the whole project when Next.js builds it with Turbopack. Such a route could pass the size limit of the host and fail to deploy.
