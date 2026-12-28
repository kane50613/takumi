//! Large, deterministic inputs for checking the PNG writer against another revision.
#![cfg(feature = "png")]

use std::io::Cursor;

use png::{Decoder, Encoder};
use takumi_core::resources::png_encoder::{Pixels, PngEncoding};

const CASES: &[&str] = &[
  "card",
  "grain3",
  "linear",
  "narrow",
  "radial",
  "diagonal",
  "three-stop",
  "dither",
  "stripes",
  "tiles",
  "screenshot",
  "noise",
  "grain1",
  "grain2",
  "grain4",
  "rgb1",
  "rgb2",
  "rgb3",
  "rgb4",
  "narrow-radial",
  "narrow-diagonal",
  "narrow-three-stop",
];

fn image(kind: &str, n: usize, alpha: bool) -> Vec<u8> {
  let mut data = Vec::with_capacity(n * n * 4);
  let mut seed = 7_u32;
  let mut random = || {
    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
    seed
  };
  for y in 0..n {
    for x in 0..n {
      let r = random();
      let u = x * 255 / n;
      let v = y * 255 / n;
      let ramp = |t: usize| [t as u8, (t / 2) as u8, 255 - t as u8];
      let wide = [(x / 20) as u8, (y / 24) as u8, 90];
      let rgb = match kind {
        "card" if (x / 40 + y / 90).is_multiple_of(7) => [250; 3],
        "card" => wide,
        "linear" => ramp(u),
        "narrow" => ramp(x % 256),
        "narrow-radial" => {
          ramp((x.abs_diff(n / 2).pow(2) + y.abs_diff(n / 2).pow(2)).isqrt() % 256)
        }
        "narrow-diagonal" => ramp((x + y) % 256),
        "narrow-three-stop" => {
          let t = (x % 256) as u8;
          [t, t.min(255 - t) * 2, 255 - t]
        }
        "radial" => ramp(
          ((u.abs_diff(128).pow(2) + v.abs_diff(128).pow(2)) * 2)
            .isqrt()
            .min(255),
        ),
        "diagonal" => ramp((x + y) * 255 / (2 * n)),
        "three-stop" => [u as u8, (u.min(255 - u) * 2) as u8, 255 - u as u8],
        "dither" => ramp((x * 255 + r as usize % n) / n),
        "stripes" => ramp(x / 13 % 2 * 255),
        "tiles" => ramp(((x % 47) * (y % 23)) % 256),
        "screenshot" if v < 24 || u < 45 => [29, 40, 54],
        "screenshot" if y % 31 < 5 && x % 137 < 80 => [60; 3],
        "screenshot" => [246; 3],
        "noise" => [r as u8, (r >> 8) as u8, (r >> 16) as u8],
        _ => {
          let shift = 32 - (kind.as_bytes().last().unwrap() - b'0');
          let mut rgb = wide;
          for (i, channel) in rgb.iter_mut().enumerate() {
            let value = if i == 0 || kind.starts_with("grain") {
              r
            } else {
              random()
            };
            *channel += (value >> shift) as u8;
          }
          rgb
        }
      };
      data.extend(rgb);
      data.push(if alpha { 64 + (v / 2) as u8 } else { 255 });
    }
  }
  data
}

#[test]
#[ignore = "encodes and decodes the full PNG size corpus"]
fn png_corpus() {
  for n in [600, 1200, 2400, 4000] {
    for alpha in [false, true] {
      for &kind in CASES {
        let rgba = image(kind, n, alpha);
        let pixels = if alpha {
          Pixels::rgba(&rgba, n)
        } else {
          Pixels::rgb(&rgba, n)
        }
        .unwrap();
        let mut bytes = Vec::new();
        let mut encoder = Encoder::new(&mut bytes, n as u32, n as u32);
        encoder.set_color(pixels.color_type());
        let mut writer = encoder.write_header().unwrap();
        PngEncoding::for_pixels(pixels)
          .write(&mut writer, pixels, None)
          .unwrap();
        writer.finish().unwrap();
        println!("{kind} {n} {alpha} {}", bytes.len());
        let mut reader = Decoder::new(Cursor::new(bytes)).read_info().unwrap();
        let mut output = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut output).unwrap();
        let channels = if alpha { 4 } else { 3 };
        assert_eq!(info.buffer_size(), n * n * channels);
        assert!(
          output
            .chunks_exact(channels)
            .zip(rgba.as_chunks::<4>().0)
            .all(|(actual, expected)| actual == &expected[..channels]),
          "{kind} {n} {alpha}"
        );
      }
    }
  }
}

// Compressed 600×600 RGB scanlines from the same corpus on master (b8c26bb06).
#[test]
fn png_wide_steps_and_shared_grain() {
  for (kind, baseline) in [("card", 2924), ("grain3", 259232)] {
    let rgba = image(kind, 600, false);
    let pixels = Pixels::rgb(&rgba, 600).unwrap();
    let size = PngEncoding::for_pixels(pixels)
      .encode(pixels)
      .unwrap()
      .len();
    assert!(size * 10 <= baseline * 11, "{kind} grew to {size} bytes");
  }
}
