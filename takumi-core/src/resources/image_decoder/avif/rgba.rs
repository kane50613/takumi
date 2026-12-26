//! From the planes of the pictures in a file to one picture of red, green, blue and alpha.

use super::{Container, Error, Image, Item, Plane, Turn, container::Grid, decode};

/// Eight bits for each of red, green, blue and alpha.
pub struct Rgba {
  pub data: Vec<u8>,
  pub width: usize,
  pub height: usize,
  /// Whether the colors are already multiplied by the alpha.
  pub is_premultiplied: bool,
}

impl Container<'_> {
  /// The size of the picture to show, after it is cropped and turned, without decoding it.
  pub fn size(&self) -> Result<(usize, usize), Error> {
    let item = self.primary()?;
    let size = item
      .turns
      .iter()
      .fold(item.size, |(width, height), turn| match turn {
        Turn::Crop([_, _, width, height]) => (*width, *height),
        Turn::Rotate(quarters) if quarters % 2 == 1 => (height, width),
        _ => (width, height),
      });
    if size.0 == 0 || size.1 == 0 {
      Err(Error::Malformed)
    } else {
      Ok(size)
    }
  }

  /// Decodes the picture to show.
  pub fn rgba(&self, most_pixels: usize) -> Result<Rgba, Error> {
    let item = self.primary()?;
    let image = self.image(item, most_pixels)?;
    let luma = &image.planes[0];
    let (width, height) = (luma.width, luma.height);
    let mut data = vec![u8::MAX; 4 * width * height];
    draw(&image, &mut data)?;
    drop(image);
    let mut is_premultiplied = false;
    if let Some(alpha) = self.alpha(item) {
      is_premultiplied = self.is_premultiplied(item);
      let alpha = self.image(alpha, most_pixels)?;
      if (alpha.planes[0].width, alpha.planes[0].height) != (width, height) {
        return Err(Error::Unsupported);
      }
      let (black, scale) = luma_range(alpha.bit_depth, alpha.full_range);
      for (row, line) in data.chunks_exact_mut(4 * width).enumerate() {
        for (pixel, &sample) in line
          .as_chunks_mut::<4>()
          .0
          .iter_mut()
          .zip(alpha.planes[0].row(row))
        {
          pixel[3] = byte((f32::from(sample) - black) * scale);
          if is_premultiplied {
            *pixel = pixel.map(|value| value.min(pixel[3]));
          }
        }
      }
    }
    let picture = Rgba {
      data,
      width,
      height,
      is_premultiplied,
    };
    item
      .turns
      .iter()
      .try_fold(picture, |picture, turn| picture.turn(*turn))
  }

  /// One picture, put together when the file stores it in parts.
  pub fn image(&self, item: &Item, most_pixels: usize) -> Result<Image, Error> {
    let mut image = match &item.kind {
      b"av01" => decode(&item.data(self.file_size)?, item.config, most_pixels)?,
      b"grid" => self.assemble(item, most_pixels)?,
      _ => return Err(Error::Unsupported),
    };
    if let Some((color, full_range)) = item.color {
      (image.color, image.full_range) = (color, full_range);
    }
    Ok(image)
  }

  fn assemble(&self, item: &Item, most_pixels: usize) -> Result<Image, Error> {
    let Grid {
      tiles,
      cols,
      size: (width, height),
    } = self.grid(item)?;
    if width
      .checked_mul(height)
      .is_none_or(|pixels| pixels == 0 || pixels > most_pixels)
    {
      return Err(Error::TooLarge);
    }
    let mut whole: Option<Image> = None;
    let count = tiles.len();
    for (index, tile) in tiles.into_iter().enumerate() {
      if &tile.kind != b"av01" {
        return Err(Error::Unsupported);
      }
      let tile = self.image(tile, most_pixels)?;
      let whole = match &mut whole {
        Some(whole) if whole.is_like(&tile) => whole,
        Some(_) => return Err(Error::Malformed),
        None => whole.insert(tile.resized(width, height)),
      };
      let (tile_w, tile_h) = (tile.planes[0].width, tile.planes[0].height);
      // The last tiles may reach past the edge, but each has to hold a part of the picture.
      if width.div_ceil(tile_w) != cols || height.div_ceil(tile_h) * cols != count {
        return Err(Error::Malformed);
      }
      for (plane, (into, from)) in whole
        .planes
        .iter_mut()
        .zip(&tile.planes)
        .take(tile.count)
        .enumerate()
      {
        let (sub_x, sub_y) = if plane == 0 {
          (0, 0)
        } else {
          (tile.sub_x, tile.sub_y)
        };
        let (left, top) = (
          (index % cols * tile_w) >> sub_x,
          (index / cols * tile_h) >> sub_y,
        );
        let (width, stride) = (into.width, into.stride);
        for (row, line) in into
          .data
          .chunks_exact_mut(stride)
          .skip(top)
          .take(from.height)
          .enumerate()
        {
          let line = &mut line[left..width];
          let length = line.len().min(from.width);
          line[..length].copy_from_slice(&from.row(row)[..length]);
        }
      }
    }
    whole.ok_or(Error::Malformed)
  }
}

impl Image {
  fn is_like(&self, other: &Self) -> bool {
    let kind = |image: &Self| {
      (
        image.count,
        image.sub_x,
        image.sub_y,
        image.bit_depth,
        image.full_range,
        image.color,
      )
    };
    kind(self) == kind(other)
  }

  /// An empty picture of the same kind.
  fn resized(&self, width: usize, height: usize) -> Self {
    Self {
      planes: [0, 1, 2].map(|plane| {
        let (sub_x, sub_y) = if plane == 0 {
          (0, 0)
        } else {
          (self.sub_x, self.sub_y)
        };
        let (width, height) = (width.div_ceil(1 << sub_x), height.div_ceil(1 << sub_y));
        if plane < self.count {
          Plane::new(width, height, height)
        } else {
          Plane::default()
        }
      }),
      ..*self
    }
  }
}

/// What is black, and the factor that takes white to 255.
fn luma_range(bit_depth: u32, full_range: bool) -> (f32, f32) {
  let step = f32::from(1u16 << (bit_depth - 8));
  if full_range {
    (0.0, 255.0 / (256.0 * step - 1.0))
  } else {
    (16.0 * step, 255.0 / (219.0 * step))
  }
}

fn byte(value: f32) -> u8 {
  (value + 0.5) as u8
}

/// How much of the luma is red and blue, by the number of the matrix.
fn weights([primaries, _, matrix]: [u32; 3]) -> Result<(f32, f32), Error> {
  let matrix = match (matrix, primaries) {
    // The matrix that belongs to the primaries.
    (12, 1) => 1,
    (12, 9) => 9,
    _ => matrix,
  };
  match matrix {
    1 => Ok((0.2126, 0.0722)),
    4 => Ok((0.30, 0.11)),
    // Files that say nothing mean the matrix of JPEG.
    2 | 5 | 6 => Ok((0.299, 0.114)),
    7 => Ok((0.212, 0.087)),
    9 => Ok((0.2627, 0.0593)),
    _ => Err(Error::Unsupported),
  }
}

/// A plane of chroma at the size of the luma, line by line.
struct Upsampled<'a> {
  plane: &'a Plane,
  sub_x: usize,
  sub_y: usize,
  /// The sum of two lines, with one more sample before and after.
  sums: Vec<u16>,
  line: Vec<u16>,
}

impl<'a> Upsampled<'a> {
  fn new(image: &'a Image, plane: usize) -> Self {
    let plane = &image.planes[plane];
    let sums = vec![0; plane.width + 2];
    Self {
      plane,
      sub_x: image.sub_x,
      sub_y: image.sub_y,
      sums,
      line: vec![0; 2 * plane.width],
    }
  }

  /// The samples of line `row` times 16. Each is made of the nearest four, by their distance.
  fn row(&mut self, row: usize) -> &[u16] {
    let near = row >> self.sub_y;
    let far = match (self.sub_y, row & 1) {
      (0, _) => near,
      (_, 0) => near.saturating_sub(1),
      _ => (near + 1).min(self.plane.height - 1),
    };
    let width = self.plane.width;
    for ((sum, &near), &far) in self.sums[1..]
      .iter_mut()
      .zip(self.plane.row(near))
      .zip(self.plane.row(far))
    {
      *sum = 3 * near + far;
    }
    (self.sums[0], self.sums[width + 1]) = (self.sums[1], self.sums[width]);
    if self.sub_x == 0 {
      self
        .line
        .iter_mut()
        .zip(&self.sums[1..=width])
        .for_each(|(out, sum)| *out = 4 * sum);
    } else {
      let around = self.sums.windows(3);
      for (out, around) in self.line.as_chunks_mut::<2>().0.iter_mut().zip(around) {
        *out = [3 * around[1] + around[0], 3 * around[1] + around[2]];
      }
    }
    &self.line
  }
}

fn draw(image: &Image, data: &mut [u8]) -> Result<(), Error> {
  let luma = &image.planes[0];
  let (black, scale) = luma_range(image.bit_depth, image.full_range);
  let lines = data.chunks_exact_mut(4 * luma.width).zip(0..luma.height);
  if image.count == 1 {
    for (line, row) in lines {
      for (pixel, &sample) in line.as_chunks_mut::<4>().0.iter_mut().zip(luma.row(row)) {
        let gray = byte((f32::from(sample) - black) * scale);
        *pixel = [gray, gray, gray, u8::MAX];
      }
    }
    return Ok(());
  }
  // Every sample of chroma arrives times 16.
  let (matrix, step) = (image.color[2], f32::from(1u16 << (image.bit_depth - 8)));
  let middle = 128.0 * step * 16.0;
  let chroma_scale = if image.full_range {
    255.0 / (256.0 * step - 1.0)
  } else {
    255.0 / (224.0 * step)
  } / 16.0;
  let (mut blue, mut red) = (Upsampled::new(image, 1), Upsampled::new(image, 2));
  if matrix == 0 {
    // The planes are green, blue and red.
    for (line, row) in lines {
      let planes = luma
        .row(row)
        .iter()
        .zip(blue.row(row).iter().zip(red.row(row)));
      for (pixel, (&green, (&blue, &red))) in line.as_chunks_mut::<4>().0.iter_mut().zip(planes) {
        let [red, blue] =
          [red, blue].map(|sample| byte((f32::from(sample) / 16.0 - black) * scale));
        *pixel = [red, byte((f32::from(green) - black) * scale), blue, u8::MAX];
      }
    }
    return Ok(());
  }
  let factors = if matrix == 8 {
    // YCgCo: green and orange against the rest.
    None
  } else {
    let (red, blue) = weights(image.color)?;
    let green = 1.0 - red - blue;
    let (to_red, to_blue) = (2.0 * (1.0 - red), 2.0 * (1.0 - blue));
    Some(
      [
        to_red,
        -to_blue * blue / green,
        -to_red * red / green,
        to_blue,
      ]
      .map(|factor| factor * chroma_scale),
    )
  };
  for (line, row) in lines {
    let planes = luma
      .row(row)
      .iter()
      .zip(blue.row(row).iter().zip(red.row(row)));
    let pixels = line.as_chunks_mut::<4>().0.iter_mut().zip(planes);
    if let Some([to_red, green_blue, green_red, to_blue]) = factors {
      for (pixel, (&luma, (&blue, &red))) in pixels {
        let luma = (f32::from(luma) - black) * scale;
        let (blue, red) = (f32::from(blue) - middle, f32::from(red) - middle);
        let green = luma + blue * green_blue + red * green_red;
        *pixel = [
          byte(luma + red * to_red),
          byte(green),
          byte(luma + blue * to_blue),
          u8::MAX,
        ];
      }
    } else {
      for (pixel, (&luma, (&green, &orange))) in pixels {
        let luma = (f32::from(luma) - black) * scale;
        let [green, orange] =
          [green, orange].map(|sample| (f32::from(sample) - middle) * chroma_scale);
        *pixel = [
          byte(luma - green + orange),
          byte(luma + green),
          byte(luma - green - orange),
          u8::MAX,
        ];
      }
    }
  }
  Ok(())
}

impl Plane {
  pub fn row(&self, row: usize) -> &[u16] {
    &self.data[row * self.stride..][..self.width]
  }
}

impl Rgba {
  pub(super) fn turn(self, turn: Turn) -> Result<Self, Error> {
    let (width, height) = (self.width, self.height);
    let pixels = self.data.as_chunks::<4>().0;
    let at = |x: usize, y: usize| pixels[y * width + x];
    let (new, data): ((usize, usize), Vec<[u8; 4]>) = match turn {
      Turn::Crop([left, top, w, h]) => {
        // The file gave its own size, which the picture may not have.
        let (left, top) = (left.min(width), top.min(height));
        let (w, h) = (w.min(width - left), h.min(height - top));
        if w == 0 || h == 0 {
          return Err(Error::Malformed);
        }
        (
          (w, h),
          (0..h)
            .flat_map(|y| (0..w).map(move |x| at(left + x, top + y)))
            .collect(),
        )
      }
      Turn::Mirror { left_right: true } => (
        (width, height),
        pixels
          .chunks_exact(width)
          .flat_map(|line| line.iter().rev().copied())
          .collect(),
      ),
      Turn::Mirror { left_right: false } => (
        (width, height),
        pixels
          .chunks_exact(width)
          .rev()
          .flatten()
          .copied()
          .collect(),
      ),
      Turn::Rotate(0) => return Ok(self),
      Turn::Rotate(2) => ((width, height), pixels.iter().rev().copied().collect()),
      Turn::Rotate(quarters) => {
        let is_left = quarters == 1;
        let turned = (0..width).flat_map(|y| {
          (0..height).map(move |x| {
            if is_left {
              at(width - 1 - y, x)
            } else {
              at(y, height - 1 - x)
            }
          })
        });
        ((height, width), turned.collect())
      }
    };
    Ok(Self {
      data: data.into_flattened(),
      width: new.0,
      height: new.1,
      ..self
    })
  }
}
