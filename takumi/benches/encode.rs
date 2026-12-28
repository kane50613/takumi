use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use takumi::{
  prelude::{
    BackgroundImages, Bitmap, Fonts, FromCssStr, Node, OutputFormat, Quality, RenderOptions, Style,
    Viewport,
  },
  render, write_image,
};

mod common;

const BENCH_WIDTH: u32 = 1200;
const BENCH_HEIGHT: u32 = 630;
const IMAGE_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../assets/images/yeecord.png");

fn card(fonts: &Fonts, background: &str) -> Bitmap {
  let node = Node::container([
    Node::text("Building with colour".to_string())
      .with_tw("text-[84px] font-bold text-white".parse().unwrap()),
    Node::text("A field guide for designers".to_string())
      .with_tw("text-[36px] text-white".parse().unwrap()),
  ])
  .with_tw(
    "flex flex-col w-full h-full justify-center gap-6 p-20"
      .parse()
      .unwrap(),
  )
  .with_style(
    Style::default().background_image(Some(BackgroundImages::from_css_str(background).unwrap())),
  );
  render(
    RenderOptions::builder()
      .viewport(Viewport::new((BENCH_WIDTH, BENCH_HEIGHT)))
      .node(node)
      .fonts(fonts)
      .build(),
  )
  .unwrap()
}

fn encode(image: &Bitmap, format: OutputFormat) -> usize {
  let mut buf = Vec::with_capacity(1 << 20);
  write_image(image, &mut buf, format).unwrap();
  black_box(buf.len())
}

fn bench_encode(c: &mut Criterion) {
  let fonts = Fonts::default();
  let node =
    Node::container([Node::image(IMAGE_PATH).with_tw("flex w-full h-full".parse().unwrap())])
      .with_tw("flex w-full h-full bg-white".parse().unwrap());
  let image = render(
    RenderOptions::builder()
      .viewport(Viewport::new((BENCH_WIDTH, BENCH_HEIGHT)))
      .node(node)
      .fonts(&fonts)
      .build(),
  )
  .unwrap();

  let mut group = c.benchmark_group("encode");
  for (name, format) in [
    ("png", OutputFormat::Png),
    (
      "webp",
      OutputFormat::WebP {
        quality: Quality::default(),
      },
    ),
    (
      "jpeg",
      OutputFormat::Jpeg {
        quality: Quality::default(),
      },
    ),
  ] {
    group.bench_function(name, |b| b.iter(|| encode(&image, format)));
  }
  let fonts = common::fonts();
  for (name, background) in [
    (
      "linear",
      "linear-gradient(to bottom right, #285f64, #9a37e1)",
    ),
    (
      "radial",
      "radial-gradient(circle at 75% 52%, #285f64, #9a37e1)",
    ),
    (
      "mesh",
      "radial-gradient(at 20% 10%, #254fa3, transparent 70%), radial-gradient(at 85% 75%, #b13e96, transparent 65%), linear-gradient(120deg, #225854, #312560)",
    ),
  ] {
    let image = card(&fonts, background);
    group.bench_function(format!("png/{name}"), |b| {
      b.iter(|| encode(&image, OutputFormat::Png))
    });
  }
  group.finish();
}

criterion_group! {
  name = benches;
  config = common::criterion();
  targets = bench_encode
}
criterion_main!(benches);
