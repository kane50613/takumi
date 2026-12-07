---
packages:
  takumi-core: patch
---

# Style parse errors read as sentences

An invalid selector or a malformed CSS token used to report the name of its parser error, such as `Basic(UnexpectedToken)`. The message now says what went wrong, such as `unexpected token`.
