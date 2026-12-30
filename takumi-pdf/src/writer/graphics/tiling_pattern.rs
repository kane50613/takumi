//! Tiling patterns.

use pdf_writer::{
  Filter, Finish, Ref,
  types::{PaintType, TilingType},
};
use takumi_core::{geometry::Rect, style::Affine};

use crate::writer::{
  geom::pdf_rect,
  serialize::{Cacheable, SerializeContext},
  stream::Stream,
};

#[derive(Hash)]
pub(crate) struct TilingPattern<'a> {
  pub stream: &'a Stream,
  pub transform: Affine,
  /// The tile, at the origin.
  pub tile: Rect<f32>,
}

impl Cacheable for TilingPattern<'_> {
  fn serialize(self, sc: &mut SerializeContext, root_ref: Ref) {
    let mut chunk = sc.new_chunk();
    self.stream.register_errors(sc);
    let pattern_stream = sc.compress(&self.stream.content);
    let mut tiling_pattern = chunk.tiling_pattern(root_ref, &[]);
    tiling_pattern.filter(Filter::FlateDecode);

    self
      .stream
      .resource_dictionary
      .to_pdf_resources(&mut tiling_pattern, sc, false);

    tiling_pattern
      .tiling_type(TilingType::ConstantSpacing)
      .paint_type(PaintType::Colored)
      .bbox(pdf_rect(self.tile))
      .matrix(self.transform.to_cols_array())
      .x_step(self.tile.width())
      .y_step(self.tile.height());

    tiling_pattern.finish();
    sc.output.stream(chunk, &pattern_stream);
  }
}
