//! Alpha and luminosity masks.

use pdf_writer::{Finish, Name, Ref};
use takumi_core::{
  geometry::Rect,
  style::{Affine, MaskType},
};

use crate::writer::{
  graphics::{shading::Shading, xobject::XObject},
  serialize::{Cacheable, SerializeContext},
  stream::Stream,
};

/// A silhouette that can be filled repeatedly, in any color and at any offset.
#[derive(Clone, Copy)]
pub(crate) struct AlphaMask {
  pub(crate) reference: Ref,
  pub(crate) bounds: Rect<f32>,
}

/// A mask. Can be a luminance mask or an alpha mask.
///
/// IMPORTANT: Note that you must only use a mask in the document that you created it with!
/// If you use it in a different document, you will end up with an invalid PDF file.
// TODO: Maybe we can enfore the above somehow?
#[derive(PartialEq, Eq, Debug, Hash)]
pub struct Mask {
  /// The stream of the mask.
  stream: Stream,
  /// The type of the mask.
  mask_type: MaskType,
  /// A custom bbox of the mask. The only reason we need this is that for gradients with
  /// transparencies, we create a custom mask where we call the shading operator. In this case,
  /// we want to manually set the bbox of the underlying XObject to match the shape that the
  /// gradient is being applied to.
  custom_bbox: Option<Rect<f32>>,
}

impl Mask {
  /// Create a new mask. `stream` contains the content description
  /// of the mask, and `mask_type` indicates the type of mask.
  pub fn new(stream: Stream, mask_type: MaskType) -> Self {
    Self {
      stream,
      mask_type,
      custom_bbox: None,
    }
  }

  /// The mask that gives what is drawn in `bounds` the opacities of `shading`.
  pub(crate) fn of_opacities(
    shading: Shading<'_>,
    transform: &Affine,
    bounds: Rect<f32>,
    sc: &mut SerializeContext,
  ) -> Self {
    let stream = Stream::draw(sc, |surface| {
      surface.push_transform(transform);
      surface.draw_shading(shading.of_opacities());
      surface.pop();
    });

    Self {
      stream,
      mask_type: MaskType::Luminance,
      custom_bbox: Some(bounds),
    }
  }
}

/// The PDF name of `mask_type`.
fn mask_type_name(mask_type: MaskType) -> Name<'static> {
  match mask_type {
    MaskType::Alpha => Name(b"Alpha"),
    MaskType::Luminance => Name(b"Luminosity"),
  }
}

impl Cacheable for Mask {
  fn serialize(self, sc: &mut SerializeContext, root_ref: Ref) {
    let x_object = sc.register_cacheable(XObject::new(&self.stream, false, true, self.custom_bbox));

    let mut chunk = sc.new_chunk();
    let mut dict = chunk.indirect(root_ref).dict();
    dict.pair(Name(b"Type"), Name(b"Mask"));
    dict.pair(Name(b"S"), mask_type_name(self.mask_type));
    dict.pair(Name(b"G"), x_object);

    dict.finish();
    sc.output.object(chunk);
  }
}
