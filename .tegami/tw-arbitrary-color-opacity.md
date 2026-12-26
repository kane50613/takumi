---
packages:
  takumi-core: patch
---

# Tailwind colors take an opacity in brackets

`bg-black/[.5]`, `text-black/[0.5]`, and `bg-pink-500/[71.37%]` now apply, as in Tailwind. These classes were ignored. An opacity over 100, such as `bg-black/150`, is now ignored on every color. `bg-current/50` and `text-current/50` now draw the current color at half opacity. They drew it at full opacity.
