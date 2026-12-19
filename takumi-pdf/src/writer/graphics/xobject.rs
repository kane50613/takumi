use std::{ops::DerefMut, sync::Arc};

use pdf_writer::{Finish, Name, Ref};
use takumi_core::geometry::Rect;

use crate::writer::{
  chunk_container::{ChunkContainer, StreamChunk},
  geom::pdf_rect,
  graphics::color::{DEVICE_CMYK, DEVICE_GRAY, DEVICE_RGB, rgb},
  resource,
  resource::{Resource, Resourceable},
  serialize::{Cacheable, MaybeDeviceColorSpace, SerializeContext},
  stream::{FilterStream, Stream},
  util::{NameExt, Prehashed},
};

#[derive(Debug, Hash, Eq, PartialEq)]
struct Repr {
  stream: Stream,
  isolated: bool,
  transparency_group_color_space: bool,
  custom_bbox: Option<Rect<f32>>,
}

#[derive(Debug, Hash, Clone, Eq, PartialEq)]
pub(crate) struct XObject(Arc<Prehashed<Repr>>);

impl XObject {
  pub(crate) fn new(
    stream: Stream,
    isolated: bool,
    mut transparency_group_color_space: bool,
    custom_bbox: Option<Rect<f32>>,
  ) -> Self {
    // In case a mask was invoked in the content stream, we _always_ create
    // a new transparency group. Please see <https://github.com/typst/typst/issues/5509>.
    // Just to provide a brief explanation: I have not found any mention
    // of a transparency group being required when using a soft mask in the
    // PDF spec. However, Apple Preview (and only them!) have a weird bug
    // where if you transform an XObject with a soft mask but not transparency
    // group, the transform gets applied twice to the mask, resulting in
    // rendering issues. Using a transparency group in this case seems to
    // fix the issue.
    // TODO: Apply group transparency to page as well.
    transparency_group_color_space |= stream.uses_mask;

    Self(Arc::new(Prehashed::new(Repr {
      stream,
      isolated,
      transparency_group_color_space,
      custom_bbox,
    })))
  }

  pub(crate) fn is_empty(&self) -> bool {
    self.0.stream.is_empty()
  }

  pub(crate) fn bbox(&self) -> Rect<f32> {
    self.0.custom_bbox.unwrap_or(self.0.stream.bbox)
  }
}

impl Cacheable for XObject {
  fn serialize(
    self,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
    root_ref: Ref,
  ) {
    for validation_error in &self.0.stream.validation_errors {
      sc.register_validation_error(validation_error.clone());
    }

    let use_transparency_group = self.0.isolated || self.0.transparency_group_color_space;

    let serialize_settings = sc.serialize_settings();

    // "Ordinarily, the CS entry may be present only for isolated transparency groups (those
    // for which I is true), and even then it is optional. However, this entry shall be present in
    // the group attributes dictionary for any transparency group XObject that has no parent
    // group or page from which to inherit."
    //
    // So while we don't technically always need to write it, let's just play it save
    // and always add a group color space in case we have a transparency group.
    let transparency_group_cs = if use_transparency_group {
      Some(sc.register_colorspace(
        chunk_container,
        rgb::color_space(serialize_settings.no_device_cs).into(),
      ))
    } else {
      None
    };

    let resources = self
      .0
      .stream
      .resource_dictionary
      .write_pdf_resources(sc, &mut chunk_container.non_stream.resource_dictionaries);
    let bbox = pdf_rect(self.bbox());
    let isolated = self.0.isolated;
    let content = FilterStream::deflate(&self.0.stream.content[..]);

    let x_object = StreamChunk::write(
      sc,
      vec![root_ref],
      content,
      move |chunk, x_object_stream| {
        let mut x_object = chunk.form_xobject(root_ref, x_object_stream.encoded_data());
        x_object_stream.write_filters(x_object.deref_mut().deref_mut());

        resources.link(&mut x_object);
        x_object.bbox(bbox);

        if use_transparency_group {
          let mut group = x_object.group();
          let transparency = group.transparency();

          if isolated {
            transparency.isolated(isolated);
          }

          if let Some(transparency_group_cs) = transparency_group_cs {
            let pdf_cs = transparency.insert(Name(b"CS"));

            match transparency_group_cs {
              MaybeDeviceColorSpace::DeviceRgb => pdf_cs.primitive(DEVICE_RGB.to_pdf_name()),
              MaybeDeviceColorSpace::ColorSpace(cs) => pdf_cs.primitive(cs.get_ref()),
              MaybeDeviceColorSpace::DeviceGray => pdf_cs.primitive(DEVICE_GRAY.to_pdf_name()),
              MaybeDeviceColorSpace::DeviceCMYK => pdf_cs.primitive(DEVICE_CMYK.to_pdf_name()),
            }
          }

          transparency.finish();
          group.finish();
        }

        x_object.finish();
      },
    );

    chunk_container.streams.x_objects.push(x_object);
  }
}

impl Resourceable for XObject {
  type Resource = resource::XObject;
}
