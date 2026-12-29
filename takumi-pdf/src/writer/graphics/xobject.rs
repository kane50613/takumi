use pdf_writer::{Filter, Finish, Name, Ref};
use takumi_core::geometry::Rect;

use crate::writer::{
  geom::pdf_rect,
  graphics::color::rgb,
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

    let serialize_settings = sc.serialize_settings();

    // "Ordinarily, the CS entry may be present only for isolated transparency groups (those
    // for which I is true), and even then it is optional. However, this entry shall be present in
    // the group attributes dictionary for any transparency group XObject that has no parent
    // group or page from which to inherit."
    //
    // So while we don't technically always need to write it, let's just play it save
    // and always add a group color space in case we have a transparency group.
    let transparency_group_cs = if use_transparency_group {
      Some(sc.register_colorspace(rgb::color_space(serialize_settings.no_device_cs()).into()))
    } else {
      None
    };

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

      if let Some(transparency_group_cs) = transparency_group_cs {
        transparency_group_cs.write(transparency.insert(Name(b"CS")));
      }

      transparency.finish();
      group.finish();
    }

    x_object.finish();
    sc.output.stream(chunk, &x_object_stream);
  }
}
