use pdf_writer::{Filter, Finish, Name, Ref};
use takumi_core::geometry::Rect;

use crate::writer::{
  geom::pdf_rect,
  graphics::color::ColorSpace,
  serialize::{Cacheable, SerializeContext},
  stream::Stream,
  util::{SipHashable, typed_hash},
};

pub(crate) struct XObject<'a> {
  stream: &'a Stream,
  isolated: bool,
  transparency_group_color_space: bool,
  custom_bbox: Option<Rect<f32>>,
}

#[cfg(all(feature = "images", feature = "svg"))]
#[derive(Clone, Copy)]
pub(crate) struct Form {
  pub reference: Ref,
  pub bbox: Rect<f32>,
}
impl<'a> XObject<'a> {
  pub(crate) fn new(
    stream: &'a Stream,
    isolated: bool,
    mut transparency_group_color_space: bool,
    custom_bbox: Option<Rect<f32>>,
  ) -> Self {
    // A transparency group keeps Preview from applying a soft mask's transform twice.
    transparency_group_color_space |= stream.uses_mask;

    Self {
      stream,
      isolated,
      transparency_group_color_space,
      custom_bbox,
    }
  }
  pub(crate) fn bbox(&self) -> Rect<f32> {
    self.custom_bbox.unwrap_or(self.stream.bbox)
  }
}

impl SipHashable for XObject<'_> {
  fn sip_hash(&self) -> u128 {
    typed_hash::<XObject<'static>>(&(
      self.stream,
      self.isolated,
      self.transparency_group_color_space,
      self.custom_bbox,
    ))
  }
}
impl Cacheable for XObject<'_> {
  fn serialize(self, sc: &mut SerializeContext, root_ref: Ref) {
    let mut chunk = sc.new_chunk();

    let bbox = self.bbox();
    self.stream.register_errors(sc);

    let use_transparency_group = self.isolated || self.transparency_group_color_space;

    let icc = use_transparency_group
      .then(|| sc.icc_space(ColorSpace::Rgb))
      .flatten();
    let x_object_stream = sc.compress(&self.stream.content);
    let mut x_object = chunk.form_xobject(root_ref, &[]);
    x_object.filter(Filter::FlateDecode);

    self
      .stream
      .resource_dictionary
      .to_pdf_resources(&mut x_object, sc, false);
    x_object.bbox(pdf_rect(bbox));

    if use_transparency_group {
      let mut group = x_object.group();
      let transparency = group.transparency();

      if self.isolated {
        transparency.isolated(self.isolated);
      }

      ColorSpace::Rgb.write(icc, transparency.insert(Name(b"CS")));
      transparency.finish();
      group.finish();
    }

    x_object.finish();
    sc.output.stream(chunk, &x_object_stream);
  }
}
