use std::fs;

use takumi::{prelude::*, render, write_image};

use crate::test_utils::{CONTEXT, TEST_IMAGES, create_test_viewport, decode_rgba, generated_path};

const PHOTO: &str = "assets/images/luma-cover-0dfbf65d-0f58-4941-947c-d84a5b131dc0.jpeg";

/// Peak signal-to-noise ratio of `decoded` against `source`, both RGBA, over the color channels.
fn psnr(source: &[u8], decoded: &[u8]) -> f64 {
  let (squared, count) = source
    .as_chunks::<4>()
    .0
    .iter()
    .zip(decoded.as_chunks::<4>().0)
    .flat_map(|(source, decoded)| source[..3].iter().zip(&decoded[..3]))
    .fold((0.0, 0usize), |(squared, count), (&source, &decoded)| {
      let difference = f64::from(source) - f64::from(decoded);

      (squared + difference * difference, count + 1)
    });

  10.0 * (255.0 * 255.0 / (squared / count as f64)).log10()
}

#[test]
fn lossy_output() {
  let node = Node::container([
    Node::image(PHOTO).with_tw(
      "absolute inset-0 w-full h-full object-cover"
        .parse()
        .unwrap(),
    ),
    Node::text("Typography on a photograph".to_string()).with_tw(
      "relative px-8 py-4 rounded-2xl bg-black/60 text-[64px] font-bold text-white"
        .parse()
        .unwrap(),
    ),
  ])
  .with_tw(
    "relative flex w-full h-full items-center justify-center p-16 bg-black"
      .parse()
      .unwrap(),
  );
  let image = render(
    RenderOptions::builder()
      .viewport(create_test_viewport())
      .node(node)
      .fonts(&CONTEXT)
      .images(TEST_IMAGES.clone())
      .build(),
  )
  .unwrap();
  let quality = Quality::default();

  for (file, format) in [
    ("jpeg_output.jpg", OutputFormat::Jpeg { quality }),
    #[cfg(not(target_arch = "wasm32"))]
    ("webp_lossy_output.webp", OutputFormat::WebP { quality }),
  ] {
    let mut encoded = Vec::new();
    write_image(&image, &mut encoded, format).unwrap();
    fs::write(generated_path(file), &encoded).unwrap();

    let (width, height, decoded) = decode_rgba(&encoded);
    assert_eq!((width, height), (image.width(), image.height()), "{file}");
    let ratio = psnr(image.as_raw(), &decoded);
    assert!(ratio > 35.0, "{file}: {ratio} dB");
  }
}

#[test]
fn jpeg_alpha_output() {
  let make = |bg: &str| {
    let class = format!("flex w-full h-full items-center justify-center {bg}");
    let node = Node::container([Node::text("Opacity 10%".to_string())
      .with_tw("text-[72px] font-bold text-white/10".parse().unwrap())])
    .with_tw(class.parse().unwrap());
    render(
      RenderOptions::builder()
        .viewport(Viewport::new((640, 200)))
        .node(node)
        .fonts(&CONTEXT)
        .build(),
    )
    .unwrap()
  };

  let transparent = make("");
  let over_black = make("bg-black");
  let format = OutputFormat::Jpeg {
    quality: Quality::default(),
  };

  let mut transparent_jpg = Vec::new();
  write_image(&transparent, &mut transparent_jpg, format).unwrap();
  fs::write(generated_path("jpeg_alpha_output.jpg"), &transparent_jpg).unwrap();

  let mut black_jpg = Vec::new();
  write_image(&over_black, &mut black_jpg, format).unwrap();

  let (w1, h1, decoded_transparent) = decode_rgba(&transparent_jpg);
  let (w2, h2, decoded_black) = decode_rgba(&black_jpg);
  assert_eq!((w1, h1), (w2, h2));
  let ratio = psnr(&decoded_black, &decoded_transparent);
  assert!(
    ratio > 45.0,
    "transparent JPEG diverged from black background: {ratio} dB"
  );
}
