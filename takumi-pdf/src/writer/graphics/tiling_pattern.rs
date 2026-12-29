//! Tiling patterns.

use pdf_writer::{
  Filter, Finish, Ref,
  types::{PaintType, TilingType},
};
use takumi_core::style::Affine;

use crate::writer::{
  serialize::{Cacheable, SerializeContext},
  stream::Stream,
  util::{SipHashable, typed_hash},
};

pub(crate) struct TilingPattern<'a> {
  pub stream: &'a Stream,
  pub transform: Affine,
  pub width: f32,
  pub height: f32,
}
impl SipHashable for TilingPattern<'_> {
  fn sip_hash(&self) -> u128 {
    typed_hash::<TilingPattern<'static>>(&(
      self.stream,
      self.transform,
      self.width.to_bits(),
      self.height.to_bits(),
    ))
  }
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

    let final_bbox = pdf_writer::Rect::new(0.0, 0.0, self.width, self.height);

    tiling_pattern
      .tiling_type(TilingType::ConstantSpacing)
      .paint_type(PaintType::Colored)
      .bbox(final_bbox)
      .matrix(self.transform.to_cols_array())
      .x_step(final_bbox.x2 - final_bbox.x1)
      .y_step(final_bbox.y2 - final_bbox.y1);

    tiling_pattern.finish();
    sc.output.stream(chunk, &pattern_stream);
  }
}
