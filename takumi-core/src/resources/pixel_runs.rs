//! Equality with the two neighboring pixels, in scan order.

/// Returns one bit per pixel, starting with the least significant bit.
#[inline(never)]
#[optimize(speed)]
pub(super) fn equal(pixels: &[[u8; 4]], at: usize, width: usize) -> (u32, u32) {
  let mut left = 0;
  let mut above = 0;
  let end = at + 32;
  if end <= pixels.len() {
    let here = &pixels[at..end];
    let previous = &pixels[at - 1..end - 1];
    let upper = &pixels[at - width..end - width];
    for lane in 0..32 {
      let color = u32::from_le_bytes(here[lane]);
      left |= u32::from(color == u32::from_le_bytes(previous[lane])) << lane;
      above |= u32::from(color == u32::from_le_bytes(upper[lane])) << lane;
    }
  } else {
    for index in at..pixels.len() {
      left |= u32::from(pixels[index] == pixels[index - 1]) << (index - at);
      above |= u32::from(pixels[index] == pixels[index - width]) << (index - at);
    }
  }
  (left, above)
}

#[cfg(test)]
mod tests {
  use super::equal;

  #[test]
  fn masks_stop_at_the_last_pixel() {
    let mut pixels = [[0; 4]; 66];
    pixels[33][3] = 1;
    pixels[64][1] = 1;

    assert_eq!(equal(&pixels, 33, 33), (0x7fff_fffc, 0x7fff_fffe));
    assert_eq!(equal(&pixels, 64, 33), (0, 2));
  }
}
