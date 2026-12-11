---
packages:
  takumi-core: patch
---

# A long chain of `not-` variants no longer crashes

A `tw` class that repeats `not-` thousands of times, such as one built from untrusted input, used to abort the process with a stack overflow. Such a class is now ignored like any other class whose selector does not parse.
