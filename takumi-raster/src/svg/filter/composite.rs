use takumi_core::style::math::div_255;

use super::{BYTE_TO_FLOAT, CompositeOperator};
use crate::blend::unorm_to_byte;

/// Blink's `FEComposite` arithmetic of `top` and `bottom` as Skia's `sk_arithmetic_blend` runs it.
/// It writes to pixels of their own, since the loop is a fifth slower in place.
#[optimize(speed)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(super) fn arithmetic(
  [k1, k2, k3, k4]: [f32; 4],
  top: &[[u8; 4]],
  bottom: &[[u8; 4]],
  dest: &mut [[u8; 4]],
) {
  for ((top, bottom), dest) in top.iter().zip(bottom).zip(dest) {
    let mut color: [f32; 4] = std::array::from_fn(|channel| {
      let (top, bottom) = (
        f32::from(top[channel]) * BYTE_TO_FLOAT,
        f32::from(bottom[channel]) * BYTE_TO_FLOAT,
      );

      (k1 * top * bottom + k2 * top + k3 * bottom + k4).clamp(0.0, 1.0)
    });

    for channel in 0..3 {
      color[channel] = color[channel].min(color[3]);
    }

    *dest = color.map(unorm_to_byte);
  }
}

/// The operators no blend mode covers, after Skia's 8-bit `srcin`, `srcout`, `srcatop` and `xor`
/// stages: each keeps a share of `top` by the alpha of `bottom`, and the other way round.
#[optimize(speed)]
pub(super) fn porter_duff(operator: CompositeOperator, top: &[[u8; 4]], bottom: &mut [[u8; 4]]) {
  let outside = matches!(operator, CompositeOperator::Out | CompositeOperator::Xor);
  let keeps_bottom = matches!(operator, CompositeOperator::Atop | CompositeOperator::Xor);

  for (top, bottom) in top.iter().zip(bottom) {
    let top_share = u16::from(if outside { 255 - bottom[3] } else { bottom[3] });
    let bottom_share = u16::from(if keeps_bottom { 255 - top[3] } else { 0 });

    *bottom = std::array::from_fn(|channel| {
      div_255(u16::from(top[channel]) * top_share + u16::from(bottom[channel]) * bottom_share)
    });
  }
}
