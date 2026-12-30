//! Draws a tree in every format, as each target that reads a file does.

use takumi::prelude::*;
use takumi_core::diagnostics::Warnings;
use takumi_pdf::PdfOptions;

/// Renders `node` to pixels, then to a PDF.
pub fn render(
  node: Node,
  stylesheet: StyleSheet,
  fonts: &Fonts,
  time_ms: u64,
) -> [Option<Vec<u8>>; 2] {
  let viewport = Viewport::new((96, 64));
  let pixels = takumi::render(
    RenderOptions::builder()
      .viewport(viewport)
      .node(node.clone())
      .fonts(fonts)
      .stylesheet(stylesheet.clone().into())
      .time_ms(time_ms)
      .build(),
  );
  let document = takumi_pdf::render(
    PdfOptions::from(
      RenderOptions::builder()
        .viewport(viewport)
        .node(node)
        .fonts(fonts)
        .stylesheet(stylesheet.into())
        .build(),
    ),
    &Warnings::empty(),
  );

  [
    pixels.map(|image| image.as_raw().to_vec()).ok(),
    document.ok(),
  ]
}
