use std::{cmp::Reverse, fs, path::Path};

use libwebp_sys::{WebPConfig, WebPPreset};

use super::{WebpReader, encode_picture, encode_webp_lossy, read_by_libwebp};

type Pixel = [u8; 4];

#[derive(Default)]
struct Range {
  low: [u8; 3],
  high: [u8; 3],
  distance: u8,
}

impl Range {
  fn new() -> Self {
    Self {
      low: [255; 3],
      ..Self::default()
    }
  }

  fn add(&mut self, source: Pixel, decoded: Pixel) {
    for c in 0..3 {
      self.low[c] = self.low[c].min(decoded[c]);
      self.high[c] = self.high[c].max(decoded[c]);
      self.distance = self.distance.max(source[c].abs_diff(decoded[c]));
    }
  }

  fn spread(&self) -> u8 {
    (0..3).map(|c| self.high[c] - self.low[c]).max().unwrap()
  }
}

fn regions(source: &[Pixel], decoded: &[Pixel], width: usize) -> Vec<(usize, Range, Range)> {
  const SIDE: usize = 32;
  let mut square = vec![1u8; source.len()];
  for i in width..source.len() {
    let above = i - width;
    if !i.is_multiple_of(width)
      && source[i] == source[i - 1]
      && source[i] == source[above]
      && source[i] == source[above - 1]
    {
      square[i] = square[i - 1]
        .min(square[above])
        .min(square[above - 1])
        .saturating_add(1);
    }
  }
  let mut seen = vec![false; source.len()];
  let mut pending = Vec::new();
  let mut result = Vec::new();
  for (start, &color) in source.iter().enumerate() {
    if seen[start] || usize::from(square[start]) < SIDE || color[3] == 0 {
      continue;
    }
    let mut all = Range::new();
    let mut interior = Range::new();
    pending.push(start);
    seen[start] = true;
    while let Some(i) = pending.pop() {
      all.add(color, decoded[i]);
      // One sample at the center of every solid square, independent of the VP8 grid.
      if usize::from(square[i]) >= SIDE {
        interior.add(color, decoded[i - (SIDE / 2 - 1) * (width + 1)]);
      }
      for next in [i.wrapping_sub(width), i + width, i.wrapping_sub(1), i + 1] {
        if next < source.len()
          && !seen[next]
          && (i.abs_diff(next) == width || i / width == next / width)
          && source[next] == color
        {
          seen[next] = true;
          pending.push(next);
        }
      }
    }
    result.push((start, all, interior));
  }
  result
}

#[test]
fn a_flat_background_does_not_carry_a_neighboring_color() {
  let width = 96;
  let source: Vec<Pixel> = (0..width * 80)
    .map(|i| {
      let (x, y) = (i % width, i / width);
      if y < 16 || x < 16 {
        [x as u8, (x * y) as u8, (y * 7) as u8, 255]
      } else {
        [25, 39, 52, 255]
      }
    })
    .collect();
  for quality in [0, 50, 75, 90, 100] {
    let data = encode_webp_lossy(source.as_flattened(), (width as u32, 80), quality).unwrap();
    let decoded = read_by_libwebp(&data);
    let areas = regions(&source, decoded.as_chunks().0, width);
    assert_eq!(areas.len(), 1);
    let (_, _, interior) = &areas[0];
    assert_eq!(interior.spread(), 0);
    assert_eq!(interior.distance, 0);
  }
}

#[test]
#[ignore = "encodes every raster golden twice, run with --release --ignored --nocapture"]
fn flat_regions_in_webp_goldens() {
  let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../takumi/tests/fixtures-generated");
  let mut records = Vec::new();
  for entry in fs::read_dir(root).unwrap() {
    let path = entry.unwrap().path();
    if path.extension().is_none_or(|ext| ext != "webp") {
      continue;
    }
    let bytes = fs::read(&path).unwrap();
    let reader = WebpReader::new(&bytes).unwrap();
    let size = reader.size();
    let dimensions = (size.0 as usize, size.1 as usize);
    let source = reader.read_rgba().unwrap();
    let reference = encode_picture(&source, dimensions, false, |config| {
      *config = WebPConfig::new_with_preset(WebPPreset::WEBP_PRESET_TEXT, 75.).unwrap();
      config.method = 2;
    });
    let candidate = encode_webp_lossy(&source, size, 75).unwrap();
    for (name, data) in [("Takumi", candidate), ("libwebp", reference)] {
      let decoded = read_by_libwebp(&data);
      for (i, all, inner) in regions(source.as_chunks().0, decoded.as_chunks().0, dimensions.0) {
        records.push((
          name,
          path.file_name().unwrap().to_owned(),
          i,
          [all.spread(), all.distance, inner.spread(), inner.distance],
        ));
      }
    }
  }
  assert!(!records.is_empty());
  for column in 0..4 {
    records
      .sort_by_key(|(name, path, i, values)| (*name, Reverse(values[column]), path.clone(), *i));
    for name in ["Takumi", "libwebp"] {
      for row in records.iter().filter(|row| row.0 == name).take(10) {
        println!("{column} {row:?}");
      }
    }
  }
  assert!(records.iter().all(|r| r.0 != "Takumi" || r.3[2] == 0));
}
