use super::{BYTE_TO_FLOAT, ConvolveMatrix, EdgeMode};
use crate::blend::unorm_to_byte;
use takumi_core::geometry::Rect;

/// Kernels with fewer cells keep their entries whole, Skia's `kMaxUniformKernelSize`. Larger ones
/// go through an 8-bit texture.
const MAX_UNIFORM_CELLS: usize = 28;

/// Blink's `FEConvolveMatrix` as Skia's `SkMatrixConvolutionImageFilter` runs it.
#[cfg_attr(target_arch = "wasm32", inline(never), optimize(speed))]
pub(super) fn apply(
  matrix: &ConvolveMatrix,
  source: &[[u8; 4]],
  width: usize,
  window: Rect<usize>,
  out: &mut [[u8; 4]],
) {
  let span = window.right.saturating_sub(window.left);

  if span == 0 || window.bottom <= window.top {
    return;
  }

  let kernel = skia_kernel(matrix);
  let columns = matrix.kernel.columns() as usize;
  let rows = matrix.kernel.rows() as usize;
  let target_x = matrix.kernel.target_x() as isize;
  let target_y = matrix.kernel.target_y() as isize;
  let gain = 1.0 / matrix.divisor;
  let padded_width = span + columns - 1;
  let height = source.len() / width;
  let cache_rows = rows.min(height);
  let mut padded = vec![vec![[0.0_f32; 4]; padded_width]; cache_rows];
  let mut padded_rows = vec![None; cache_rows];
  let mut transparent = Vec::new();
  let mut sum = vec![[0.0_f32; 4]; span];

  for y in window.top..window.bottom {
    sum.fill([0.0; 4]);

    for ky in 0..rows {
      let input_row = y as isize + ky as isize - target_y;
      let samples = if let Some(input_row) = sample_position(
        matrix.edge_mode,
        input_row,
        window.top,
        window.bottom,
        height,
      ) {
        let slot = input_row % cache_rows;
        if padded_rows[slot] != Some(input_row) {
          pad_row(
            matrix,
            &source[input_row * width..][..width],
            window,
            target_x,
            &mut padded[slot],
          );
          padded_rows[slot] = Some(input_row);
        }
        &padded[slot]
      } else {
        transparent.resize(padded_width, [0.0; 4]);
        &transparent
      };

      for kx in 0..columns {
        let entry = kernel[ky * columns + kx];

        for (sum, sample) in sum.iter_mut().zip(&samples[kx..]) {
          for channel in 0..4 {
            sum[channel] += sample[channel] * entry;
          }
        }
      }
    }

    let row = y * width;

    for (x, sum) in (window.left..window.right).zip(&sum) {
      let mut color = sum.map(|channel| channel * gain + matrix.bias);

      if matrix.preserve_alpha {
        let alpha = f32::from(source[row + x][3]) * BYTE_TO_FLOAT;

        color = [color[0] * alpha, color[1] * alpha, color[2] * alpha, alpha];
      } else {
        // A huge gain can make alpha NaN, which saturates to zero as Skia's does in practice and
        // must not reach the `clamp` bounds below.
        color[3] = if color[3].is_nan() {
          0.0
        } else {
          color[3].clamp(0.0, 1.0)
        };
      }

      out[row + x] = [
        color[0].clamp(0.0, color[3]),
        color[1].clamp(0.0, color[3]),
        color[2].clamp(0.0, color[3]),
        color[3],
      ]
      .map(unorm_to_byte);
    }
  }
}

/// The entries as Skia reads them: reversed, as Blink hands them over, and through Skia's 8-bit
/// texture when there are too many for uniforms.
fn skia_kernel(matrix: &ConvolveMatrix) -> Vec<f32> {
  let mut kernel: Vec<f32> = matrix.kernel.data().iter().rev().copied().collect();

  if kernel.len() < MAX_UNIFORM_CELLS {
    return kernel;
  }

  // `create_kernel_bitmap` in `SkMatrixConvolutionImageFilter.cpp`.
  let min = kernel.iter().copied().fold(f32::INFINITY, f32::min);
  let max = kernel.iter().copied().fold(f32::NEG_INFINITY, f32::max);
  let mut inner_gain = max - min;

  if inner_gain.abs() <= 1.0 / 4096.0 {
    inner_gain = 1.0;
  }

  for entry in &mut kernel {
    let quantized = (255.0 * (*entry - min) / inner_gain + 0.5).floor();

    *entry = quantized * BYTE_TO_FLOAT * inner_gain + min;
  }

  kernel
}

fn sample_position(
  edge: EdgeMode,
  position: isize,
  start: usize,
  end: usize,
  extent: usize,
) -> Option<usize> {
  let start = start as isize;
  let end = end as isize;

  if (start..end).contains(&position) {
    return Some(position as usize);
  }

  match edge {
    EdgeMode::None => (0..extent as isize)
      .contains(&position)
      .then_some(position as usize),
    EdgeMode::Duplicate => Some(position.clamp(start, end - 1) as usize),
    EdgeMode::Wrap => Some((start + (position - start).rem_euclid(end - start)) as usize),
  }
}

/// Reads the padded colors from one source row, starting `target_x` left of the window.
fn pad_row(
  matrix: &ConvolveMatrix,
  source: &[[u8; 4]],
  window: Rect<usize>,
  target_x: isize,
  padded: &mut [[f32; 4]],
) {
  for (offset, sample) in padded.iter_mut().enumerate() {
    let position = window.left as isize + offset as isize - target_x;
    let pixel = sample_position(
      matrix.edge_mode,
      position,
      window.left,
      window.right,
      source.len(),
    )
    .map_or([0; 4], |x| source[x]);
    let color = pixel.map(|channel| f32::from(channel) * BYTE_TO_FLOAT);

    *sample = if matrix.preserve_alpha {
      let alpha = color[3].max(0.0001);

      [
        color[0] / alpha,
        color[1] / alpha,
        color[2] / alpha,
        color[3],
      ]
    } else {
      color
    };
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use takumi_core::svg_filter::{Input, Kernel};

  #[test]
  fn a_tall_kernel_matches_direct_sampling_of_a_thin_image() {
    let source = [[64, 16, 40, 255], [200, 120, 36, 255]];
    for edge_mode in [EdgeMode::None, EdgeMode::Duplicate, EdgeMode::Wrap] {
      let matrix = ConvolveMatrix {
        input: Input::SourceGraphic,
        kernel: Kernel::new(0, 2, 1, 5, vec![1.0, 2.0, 3.0, 4.0, 5.0]).unwrap(),
        divisor: 15.0,
        bias: 0.0,
        edge_mode,
        preserve_alpha: false,
      };
      let mut out = [[0; 4]; 2];
      apply(
        &matrix,
        &source,
        1,
        Rect {
          left: 0,
          top: 0,
          right: 1,
          bottom: 2,
        },
        &mut out,
      );

      for (y, actual) in out.into_iter().enumerate() {
        let mut expected = [0.0; 4];
        for (ky, weight) in matrix.kernel.data().iter().rev().enumerate() {
          let y = (y + ky) as isize - 2;
          let row = match edge_mode {
            EdgeMode::None if !(0..2).contains(&y) => continue,
            EdgeMode::None => y,
            EdgeMode::Duplicate => y.clamp(0, 1),
            EdgeMode::Wrap => y.rem_euclid(2),
          };
          for (channel, value) in expected.iter_mut().zip(source[row as usize]) {
            *channel += f32::from(value) * BYTE_TO_FLOAT * weight;
          }
        }
        assert_eq!(
          actual,
          expected.map(|value| unorm_to_byte(value * (1.0 / 15.0)))
        );
      }
    }
  }

  #[test]
  fn a_gain_past_floats_clears_transparent_pixels() {
    let convolve = ConvolveMatrix {
      input: Input::SourceGraphic,
      kernel: Kernel::new(1, 1, 3, 3, vec![1.0; 9]).expect("a 3x3 kernel"),
      divisor: 1e-40,
      bias: 0.0,
      edge_mode: EdgeMode::None,
      preserve_alpha: false,
    };
    let source = vec![[0; 4]; 16];
    let mut out = vec![[9; 4]; 16];

    apply(
      &convolve,
      &source,
      4,
      Rect {
        left: 0,
        right: 4,
        top: 0,
        bottom: 4,
      },
      &mut out,
    );

    assert_eq!(out, vec![[0; 4]; 16]);
  }
}
