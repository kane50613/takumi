---
packages:
  takumi-core: minor
  takumi-raster: minor
  takumi-svg: minor
  takumi-pdf: minor
  takumi: minor
  takumi-cli: minor
  "@takumi-rs/core": minor
  "@takumi-rs/cli": minor
---

# Real 3D perspective transforms on a plane

Native builds (`takumi`, `takumi-cli`, and `@takumi-rs/core`, via the `native-motion` Cargo feature) now support CSS 3D transform functions (`perspective()`, `rotateX()`, `rotateY()`, `rotate3d()`, `translateZ()`, `translate3d()`, `scaleZ()`, `scale3d()`, and `matrix3d()` with perspective terms), parent `perspective` and `perspective-origin`, 3D `transform-origin`, `backface-visibility`, and `transform-style`. Each 3D-transformed element flattens onto its own plane and warps through its 3x3 projective map with near-plane clipping and mipmapped anisotropic filtering on raster outputs.

- `transform-style: preserve-3d` warns once and flattens.
- Native SVG and PDF output warn once and fall back to a 2D affine approximation.
- `@takumi-rs/wasm`, `takumi-pdf`, and `takumi-paint` build without `native-motion` and keep the existing 2D and 2D-equivalent 3D behaviour with no Wasm size growth.
- In native builds, `translate3d()` and `translateZ()` accept calculated zero Z lengths such as `calc(0px)`, and `scale3d()` and `scale` preserve Z across animation interpolation.
