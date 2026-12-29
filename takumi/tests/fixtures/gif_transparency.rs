use takumi::{prelude::*, write_animated_gif};

use crate::test_utils::generated_path;

/// A frame of more than 256 colors keeps every opaque pixel opaque beside its transparent ones.
#[test]
fn gif_transparency_past_256_colors() {
  const SIZE: u32 = 128;
  let pixels: Vec<u8> = (0..SIZE * SIZE)
    .flat_map(|index| {
      let (x, y) = (index % SIZE, index / SIZE);
      let (dx, dy) = (x.abs_diff(SIZE / 2), y.abs_diff(SIZE / 2));
      let hole = dx * dx + dy * dy < 4 * 4;

      [
        (x * 2) as u8,
        (y * 2) as u8,
        160,
        if hole { 0 } else { 255 },
      ]
    })
    .collect();
  let alpha: Vec<u8> = pixels
    .as_chunks::<4>()
    .0
    .iter()
    .map(|pixel| pixel[3])
    .collect();
  let frame = AnimationFrame::new(
    Bitmap::from_raw(SIZE, SIZE, pixels).expect("frame pixels"),
    100,
  );
  let mut bytes = Vec::new();

  write_animated_gif(
    vec![frame].into(),
    &mut bytes,
    AnimatedGifOptions::builder().build(),
  )
  .expect("animated gif");
  std::fs::write(
    generated_path("gif_transparency_past_256_colors.gif"),
    &bytes,
  )
  .expect("write golden");

  let ImageSource::Animated(gif) = ImageSource::from_bytes(&bytes).unwrap() else {
    panic!("expected an animation");
  };
  let decoded = gif
    .sample(
      0,
      SIZE,
      SIZE,
      ImageScalingAlgorithm::Auto,
      None,
      &takumi_core::diagnostics::Warnings::empty(),
    )
    .0;
  let decoded_alpha: Vec<u8> = decoded
    .data()
    .as_chunks::<4>()
    .0
    .iter()
    .map(|pixel| pixel[3])
    .collect();

  assert!(decoded_alpha == alpha, "the transparent pixels moved");
}
