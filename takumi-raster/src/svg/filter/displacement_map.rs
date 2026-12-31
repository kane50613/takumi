use super::{BYTE_TO_FLOAT, ColorChannel, DisplacementMap};
use takumi_core::geometry::Rect;

/// Blink's `FEDisplacementMap` as Skia's `sk_displacement` runs it. As in Blink, `in` is
/// converted to the operating colour space, where Filter Effects §9.11 keeps it in its own. Blink
/// scales both axes by the horizontal scale, and this scales each axis by its own.
#[cfg_attr(target_arch = "wasm32", inline(never), optimize(speed))]
pub(super) fn apply(
  displacement: &DisplacementMap,
  scale: [f32; 2],
  width: usize,
  window: Rect<usize>,
  src: &[[u8; 4]],
  map: &[[u8; 4]],
  dest: &mut [[u8; 4]],
) {
  let height = src.len() / width;
  let index = |channel| match channel {
    ColorChannel::R => 0,
    ColorChannel::G => 1,
    ColorChannel::B => 2,
    ColorChannel::A => 3,
  };
  let x_channel = index(displacement.x_channel);
  let y_channel = index(displacement.y_channel);
  let scale_x = scale[0] * displacement.scale;
  let scale_y = scale[1] * displacement.scale;

  for y in window.top..window.bottom {
    for x in window.left..window.right {
      let pixel = map[y * width + x];
      let alpha = f32::from(pixel[3]) * BYTE_TO_FLOAT;
      // `saturate(unpremul(displMap.eval(coord)))`.
      let straight = |channel: usize| {
        let value = f32::from(pixel[channel]) * BYTE_TO_FLOAT;

        if channel == 3 {
          value
        } else {
          (value / alpha.max(0.0001)).clamp(0.0, 1.0)
        }
      };
      let source_x = (x as f32 + 0.5 + scale_x * (straight(x_channel) - 0.5)).floor();
      let source_y = (y as f32 + 0.5 + scale_y * (straight(y_channel) - 0.5)).floor();

      if (0.0..width as f32).contains(&source_x) && (0.0..height as f32).contains(&source_y) {
        dest[y * width + x] = src[source_y as usize * width + source_x as usize];
      }
    }
  }
}
