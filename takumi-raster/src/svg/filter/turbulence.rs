#[cfg(feature = "rayon")]
use rayon::prelude::*;

use std::{array::from_fn, iter::repeat_with};

use super::Turbulence;
use crate::blend::unorm_to_byte;
use takumi_core::geometry::Rect;

/// Skia's `SkPerlinNoiseShader::kBlockSize`, the lattice points per axis before it repeats.
const BLOCK: usize = 256;

/// `2^31 - 1`, the modulus of the specification's random number generator.
const RAND_MAXIMUM: i32 = i32::MAX;

/// Where the pixels of the layer sit in the user space the noise is sampled in.
pub(super) struct Canvas {
  /// Where the user space origin sits, in the layer's pixels.
  pub(super) offset: (f32, f32),
  /// The layer's pixels per unit of user space.
  pub(super) scale: (f32, f32),
}

/// What Skia's `SkPerlinNoiseShader::PaintingData` derives from the seed, base frequency, and tile.
struct Noise {
  lattice: [u8; BLOCK],
  /// The unit gradients at each lattice point, permuted by `lattice`: every channel's `x`, then
  /// every channel's `y`, decoded from the 16 bits Skia stores them in.
  gradients: [[[f32; 4]; 2]; BLOCK],
  frequency: (f32, f32),
  /// The noise coordinates a stitched tile wraps at, or none without stitching.
  stitch: Option<(f32, f32)>,
}

/// Blink's `FETurbulence` as Skia's `perlin_noise` runs it, stitching at `tile`.
pub(super) fn apply(
  turbulence: &Turbulence,
  canvas: &Canvas,
  tile: (f32, f32),
  dest: &mut [[u8; 4]],
  width: usize,
  window: Rect<usize>,
) {
  let noise = Noise::new(turbulence, tile);
  let octaves = turbulence.num_octaves as usize;
  // The shader reads each pixel at its center, in user space.
  let columns: Vec<_> = (window.left..window.right)
    .flat_map(|x| noise.columns(octaves, (x as f32 + 0.5 - canvas.offset.0) / canvas.scale.0))
    .collect();
  let rows = &mut dest[window.top * width..window.bottom * width];
  let fill_row = |(row, line): (usize, &mut [[u8; 4]])| {
    let y = ((window.top + row) as f32 + 0.5 - canvas.offset.1) / canvas.scale.1;
    let row: Vec<_> = noise.rows(octaves, y).collect();

    for (index, pixel) in line[window.left..window.right].iter_mut().enumerate() {
      let column = &columns[index * octaves..][..octaves];

      *pixel = noise.sample(turbulence.fractal_noise, &row, column);
    }
  };

  #[cfg(feature = "rayon")]
  rows
    .par_chunks_mut(width)
    .with_min_len(16)
    .enumerate()
    .for_each(fill_row);
  #[cfg(not(feature = "rayon"))]
  rows.chunks_mut(width).enumerate().for_each(fill_row);
}

impl Noise {
  /// `PaintingData::init` and `stitch` in `SkPerlinNoiseShaderImpl.h`.
  fn new(turbulence: &Turbulence, tile: (f32, f32)) -> Self {
    let mut seed = turbulence.seed;

    if seed <= 0 {
      seed = -(seed % (RAND_MAXIMUM - 1)) + 1;
    }
    seed = seed.min(RAND_MAXIMUM - 1);

    // https://www.w3.org/TR/SVG11/filters.html#feTurbulenceElement
    let mut random = || {
      let result = 16807 * (seed % 127_773) - 2836 * (seed / 127_773);

      seed = if result <= 0 {
        result + RAND_MAXIMUM
      } else {
        result
      };
      seed
    };
    let mut lattice: [u8; BLOCK] = from_fn(|index| index as u8);
    let mut drawn = [[[0_u16; 2]; BLOCK]; 4];

    for channel in &mut drawn {
      for point in channel.iter_mut() {
        point[0] = (random() % (2 * BLOCK as i32)) as u16;
        point[1] = (random() % (2 * BLOCK as i32)) as u16;
      }
    }

    for index in (1..BLOCK).rev() {
      let other = (random() % BLOCK as i32) as usize;

      lattice.swap(index, other);
    }

    let gradients = from_fn(|index| {
      let channels = drawn.map(|channel| {
        let [x, y] = channel[usize::from(lattice[index])];
        let scale = 1.0 / BLOCK as f32;
        let (x, y) = unit(
          (f32::from(x) - BLOCK as f32) * scale,
          (f32::from(y) - BLOCK as f32) * scale,
        );
        // `compute_perlin_vector` reads back the 16 bits `init` stores.
        let round_trip = |component: f32| {
          let stored = ((component + 1.0) * 32767.5 + 0.5).floor() as u16;

          f32::from(stored) * (2.0 / 65535.0) - 1.0
        };

        (round_trip(x), round_trip(y))
      });

      [channels.map(|(x, _)| x), channels.map(|(_, y)| y)]
    });
    let mut frequency = (turbulence.base_frequency_x, turbulence.base_frequency_y);
    let stitch = turbulence.stitch_tiles.then(|| {
      // Blink truncates the subregion's size to whole units.
      let (tile_width, tile_height) = (tile.0 as i32 as f32, tile.1 as i32 as f32);

      frequency = (
        stitched_frequency(frequency.0, tile_width),
        stitched_frequency(frequency.1, tile_height),
      );
      (
        (tile_width * frequency.0).round(),
        (tile_height * frequency.1).round(),
      )
    });

    Self {
      lattice,
      gradients,
      frequency,
      stitch,
    }
  }

  /// The lattice cells user space `x` falls between in each octave, which every row shares.
  fn columns(&self, octaves: usize, x: f32) -> impl Iterator<Item = Column> {
    let width = self.stitch.map(|(width, _)| width);
    let byte = |value: f32| (value as i32 as u32 & 0xFF) as usize;

    Span::octaves((x + 0.5) * self.frequency.0, width)
      .take(octaves)
      .map(move |span| Column {
        lattice: [span.floor, span.ceil].map(|value| self.lattice[byte(value)]),
        fract: span.fract,
        smooth: span.smooth,
      })
  }

  /// The lattice rows user space `y` falls between in each octave, which every column shares.
  fn rows(&self, octaves: usize, y: f32) -> impl Iterator<Item = Row> {
    let height = self.stitch.map(|(_, height)| height);
    let mut ratio = 2.0;

    Span::octaves((y + 0.5) * self.frequency.1, height)
      .take(octaves)
      .map(move |span| {
        ratio *= 0.5;

        Row {
          bytes: (span.floor.abs() <= EXACT_ROW)
            .then(|| [span.floor, span.ceil].map(|row| row as i32 as u8)),
          span,
          ratio,
        }
      })
  }

  /// The `perlin_noise` stage at the pixel where `row` and `column` cross, as premultiplied bytes.
  fn sample(&self, fractal_noise: bool, row: &[Row], column: &[Column]) -> [u8; 4] {
    let mut sum = [0.0_f32; 4];

    for (row, column) in row.iter().zip(column) {
      let [lattice_x, lattice_y] = column.lattice;
      let corners = match row.bytes {
        Some([floor, ceil]) => [
          lattice_x.wrapping_add(floor),
          lattice_y.wrapping_add(floor),
          lattice_x.wrapping_add(ceil),
          lattice_y.wrapping_add(ceil),
        ]
        .map(usize::from),
        None => {
          let byte = |value: f32| (value as i32 as u32 & 0xFF) as usize;
          let (lattice_x, lattice_y) = (f32::from(lattice_x), f32::from(lattice_y));

          [
            byte(lattice_x + row.span.floor),
            byte(lattice_y + row.span.floor),
            byte(lattice_x + row.span.ceil),
            byte(lattice_y + row.span.ceil),
          ]
        }
      };
      let (fract_x, fract_y) = (column.fract, row.span.fract);

      let dot = |corner: usize, x: f32, y: f32| -> [f32; 4] {
        let [gradient_x, gradient_y] = &self.gradients[corners[corner]];

        from_fn(|channel| gradient_x[channel] * x + gradient_y[channel] * y)
      };
      let lerp = |from: [f32; 4], to: [f32; 4], t: f32| -> [f32; 4] {
        from_fn(|channel| (to[channel] - from[channel]) * t + from[channel])
      };
      let top = lerp(
        dot(0, fract_x, fract_y),
        dot(1, fract_x - 1.0, fract_y),
        column.smooth,
      );
      let bottom = lerp(
        dot(2, fract_x, fract_y - 1.0),
        dot(3, fract_x - 1.0, fract_y - 1.0),
        column.smooth,
      );
      let value = lerp(top, bottom, row.span.smooth);

      for (sum, value) in sum.iter_mut().zip(value) {
        let value = if fractal_noise { value } else { value.abs() };

        *sum += value * row.ratio;
      }
    }

    if fractal_noise {
      sum = sum.map(|channel| channel * 0.5 + 0.5);
    }

    let alpha = sum[3].clamp(0.0, 1.0);

    [
      sum[0].clamp(0.0, 1.0) * alpha,
      sum[1].clamp(0.0, 1.0) * alpha,
      sum[2].clamp(0.0, 1.0) * alpha,
      alpha,
    ]
    .map(unorm_to_byte)
  }
}

/// Where one noise coordinate falls between two lattice points in one octave.
struct Span {
  floor: f32,
  ceil: f32,
  fract: f32,
  /// `fract` through the noise's smoothstep.
  smooth: f32,
}

impl Span {
  /// The span of `vector` in each octave from the first, which doubles it, wrapping each lattice
  /// point into a stitched tile that ends at `end` and doubles with it.
  fn octaves(mut vector: f32, mut end: Option<f32>) -> impl Iterator<Item = Self> {
    let wrap = |value: f32, end: Option<f32>| match end {
      Some(end) if value >= end => value - end,
      _ => value,
    };

    repeat_with(move || {
      let floor = vector.floor();
      let fract = vector - floor;
      let span = Self {
        floor: wrap(floor, end),
        ceil: wrap(floor + 1.0, end),
        fract,
        smooth: fract * fract * (3.0 - 2.0 * fract),
      };

      vector *= 2.0;
      end = end.map(|end| end * 2.0);
      span
    })
  }
}

/// The largest `|floor|` at which a lattice entry plus a row's `floor` or `ceil` stays an exact
/// `f32` integer, so its low byte is the low bytes' wrapping sum.
const EXACT_ROW: f32 = 16_776_960.0;

/// One octave's lattice entries at a column's two cells.
struct Column {
  lattice: [u8; 2],
  fract: f32,
  smooth: f32,
}

/// One octave's lattice rows and weight at a row.
struct Row {
  span: Span,
  /// The row's `floor` and `ceil` as the low byte a lattice entry adds to, when their float sum is
  /// exact.
  bytes: Option<[u8; 2]>,
  ratio: f32,
}

/// The frequency nearest `frequency` that repeats a whole number of times across `tile`, as
/// `PaintingData::stitch` picks it.
fn stitched_frequency(frequency: f32, tile: f32) -> f32 {
  if frequency == 0.0 {
    return frequency;
  }

  let low = (tile * frequency).floor() / tile;
  let high = (tile * frequency).ceil() / tile;

  if frequency / low < high / frequency {
    low
  } else {
    high
  }
}

/// `SkPoint::normalize`, which scales in double precision and leaves a zero vector at zero.
fn unit(x: f32, y: f32) -> (f32, f32) {
  let (x64, y64) = (f64::from(x), f64::from(y));
  let scale = 1.0 / (x64 * x64 + y64 * y64).sqrt();
  let (x, y) = ((f64::from(x) * scale) as f32, (f64::from(y) * scale) as f32);

  if x.is_finite() && y.is_finite() && (x, y) != (0.0, 0.0) {
    (x, y)
  } else {
    (0.0, 0.0)
  }
}
