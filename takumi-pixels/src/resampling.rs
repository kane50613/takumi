//! Separable resampling of premultiplied RGBA rows.

/// Adds one source row to the vertical sum in channel order.
pub fn accumulate_vertical(row: &[u8], weight: f32, sum: &mut [f32]) {
  assert_eq!(row.len(), sum.len());

  for (dst, &value) in sum.iter_mut().zip(row) {
    *dst += f32::from(value) * weight;
  }
}

/// Samples a horizontal window and rounds the result to RGBA8.
pub fn sample_horizontal(row: &[[f32; 4]], weights: &[f32]) -> [u8; 4] {
  quantize(weighted_sum(row, weights))
}

fn weighted_sum(row: &[[f32; 4]], weights: &[f32]) -> [f32; 4] {
  let mut sum = [0.0; 4];

  for (pixel, &weight) in row[..weights.len()].iter().zip(weights) {
    sum[0] += pixel[0] * weight;
    sum[1] += pixel[1] * weight;
    sum[2] += pixel[2] * weight;
    sum[3] += pixel[3] * weight;
  }
  sum
}

fn quantize(pixel: [f32; 4]) -> [u8; 4] {
  // Adding 0.5 first would round the f32 just below 0.5 up to 1.
  pixel.map(|v| ((v * 2.0) as u16).min(510).div_ceil(2) as u8)
}

#[cfg(test)]
mod tests {
  use core::array;

  use super::{accumulate_vertical, quantize, weighted_sum};

  #[test]
  fn quantization_matches_clamp_and_round() {
    for i in 0..=255 {
      let half = f32::from(i as u8) + 0.5;

      check([half.next_down(), half, half.next_up(), -half]);
    }
    check([f32::NAN, f32::NEG_INFINITY, f32::INFINITY, -0.0]);

    let mut bits = 0x9128ef31u32;

    for _ in 0..16384 {
      check(array::from_fn(|_| {
        bits = bits.wrapping_mul(1664525).wrapping_add(1013904223);
        f32::from_bits(bits)
      }));
    }
  }

  fn check(values: [f32; 4]) {
    assert_eq!(
      quantize(values),
      values.map(|v| v.clamp(0.0, 255.0).round() as u8)
    );
  }

  #[test]
  fn both_axes_preserve_the_order_of_float_operations() {
    let row: [u8; 528] = array::from_fn(|i| (i * 193 + i / 7) as u8);
    let weights: [f32; 18] = array::from_fn(|i| (i as f32 - 7.0) / 13.0);
    let mut sum: [f32; 528] = array::from_fn(|i| i as f32 / 11.0);
    let mut reference = sum;

    for len in 0..=row.len() {
      let w = weights[len % weights.len()];

      accumulate_vertical(&row[..len], w, &mut sum[..len]);
      for i in 0..len {
        reference[i] += f32::from(row[i]) * w;
      }
      assert_eq!(sum.map(f32::to_bits), reference.map(f32::to_bits));
    }

    for start in 0..=sum.len() / 4 - weights.len() {
      for n in 0..=weights.len() {
        let actual = weighted_sum(&sum.as_chunks::<4>().0[start..], &weights[..n]);

        for lane in 0..4 {
          let mut expected = 0.0f32;

          for i in 0..n {
            expected += reference[(start + i) * 4 + lane] * weights[i];
          }
          assert_eq!(actual[lane].to_bits(), expected.to_bits());
        }
      }
    }
  }
}
