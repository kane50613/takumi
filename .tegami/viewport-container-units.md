---
packages:
  takumi-core: minor
---

# Parse every viewport and container unit as its own unit

`svi`, `svb`, `svmin`, `svmax` and their `lv` and `dv` counterparts now parse. `dvw`, `svw`, `lvw`, `vi`, `vb`, `cqi`, `cqb` and the rest keep their own name when serialized, as in Chrome, instead of turning into `vw`, `vh`, `cqw` or `cqh`.
