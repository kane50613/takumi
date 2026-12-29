---
packages:
  takumi-core: patch
---

# Index children only for boxes that span pages

A document with many short table rows now builds a child index only for the boxes that actually break or repeat. Both streamed and finished pages paint from that index.
