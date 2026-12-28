---
packages:
  "@takumi-rs/helpers": patch
---

# Failed image downloads close their connection

When a server answers an image request with an error status, the connection is now released at once.
