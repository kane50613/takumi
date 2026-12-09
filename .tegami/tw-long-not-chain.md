---
packages:
  takumi-core: patch
---

# A long chain of `not-` variants no longer overflows the stack

A `tw` class that repeats `not-` thousands of times, such as one built from untrusted input, used to abort the process with a stack overflow. It now compiles to the same nested `:not()` selector without recursing.
