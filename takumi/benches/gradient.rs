use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use takumi::{
  prelude::{
    BackgroundImages, ColorInput, DitheringAlgorithm, Fonts, FromCssStr, Length, Node,
    RenderOptions, Style, Viewport,
  },
  render,
};

const BENCH_WIDTH: u32 = 1200;
const BENCH_HEIGHT: u32 = 630;

fn gradient_node(background_image: &str) -> Node {
  Node::container([]).with_style(
    Style::default()
      .width(Length::Px(BENCH_WIDTH as f32))
      .height(Length::Px(BENCH_HEIGHT as f32))
      .background_image(BackgroundImages::from_css_str(background_image).ok()),
  )
}

/// A box of one color, the floor a gradient's draw sits on.
fn solid_node(color: &str) -> Node {
  Node::container([]).with_style(
    Style::default()
      .width(Length::Px(BENCH_WIDTH as f32))
      .height(Length::Px(BENCH_HEIGHT as f32))
      .background_color(ColorInput::from_css_str(color).unwrap()),
  )
}

fn render_node(fonts: &Fonts, node: Node) {
  render_dithered(fonts, node, DitheringAlgorithm::None);
}

fn render_dithered(fonts: &Fonts, node: Node, dithering: DitheringAlgorithm) {
  let options = RenderOptions::builder()
    .viewport(Viewport::new((BENCH_WIDTH, BENCH_HEIGHT)))
    .node(node)
    .fonts(fonts)
    .dithering(dithering)
    .build();
  let image = render(options).unwrap();
  black_box(image);
}

fn bench_gradients(c: &mut Criterion) {
  let fonts = Fonts::default();
  let mut group = c.benchmark_group("gradient");

  for (name, color) in [
    ("solid", "red"),
    ("solid_translucent", "rgba(255, 0, 0, 0.5)"),
  ] {
    group.bench_function(format!("{name}_1200x630"), |b| {
      b.iter(|| render_node(&fonts, solid_node(black_box(color))))
    });
  }
  group.bench_function("linear_2_stops_1200x630", |b| {
    b.iter(|| {
      render_node(
        &fonts,
        gradient_node(black_box("linear-gradient(to right, red, blue)")),
      )
    })
  });
  group.bench_function("radial_2_stops_1200x630", |b| {
    b.iter(|| {
      render_node(
        &fonts,
        gradient_node(black_box("radial-gradient(circle, red, blue)")),
      )
    })
  });
  group.bench_function("conic_2_stops_1200x630", |b| {
    b.iter(|| {
      render_node(
        &fonts,
        gradient_node(black_box("conic-gradient(red, blue)")),
      )
    })
  });

  for (name, css) in [
    (
      "linear_translucent",
      "linear-gradient(to right, rgba(255, 0, 0, 0.5), rgba(0, 0, 255, 0.3))",
    ),
    (
      "radial_translucent",
      "radial-gradient(circle, rgba(255, 0, 0, 0.5), rgba(0, 0, 255, 0.3))",
    ),
  ] {
    for (suffix, dithering) in [
      ("", DitheringAlgorithm::None),
      ("_dithered", DitheringAlgorithm::OrderedBayer),
    ] {
      group.bench_function(format!("{name}{suffix}_1200x630"), |b| {
        b.iter(|| render_dithered(&fonts, gradient_node(black_box(css)), dithering))
      });
    }
  }

  group.finish();
}

mod common;

criterion_group! {
  name = benches;
  config = common::criterion();
  targets = bench_gradients
}
criterion_main!(benches);
