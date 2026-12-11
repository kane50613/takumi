use std::{error::Error, fs::File, result::Result};

use takumi::{prelude::*, render, write_image};

fn main() -> Result<(), Box<dyn Error>> {
  let mut fonts = Fonts::default();

  fonts.register(FontResource::new(include_bytes!(
    "../../../assets/fonts/geist/Geist[wght].woff2"
  )))?;

  let node =
    Node::container(
      [Node::text("Hello, world!").with_style(Style::default().font_size(48.0.px()))],
    );

  let options = RenderOptions::builder()
    .viewport(Viewport::new((1200, 630)))
    .node(node)
    .fonts(&fonts)
    .build();

  let image = render(options)?;

  write_image(
    &image,
    &mut File::create("output.webp")?,
    OutputFormat::WebPLossless,
  )?;

  Ok(())
}
