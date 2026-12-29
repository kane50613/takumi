use pdf_writer::{Finish, Name, Ref};
use takumi_core::style::Affine;

use crate::writer::{
  graphics::shading_function::{GradientProperties, ShadingFunction},
  serialize::{Cacheable, SerializeContext},
};

use crate::writer::util::{SipHashable, typed_hash};
pub(crate) struct ShadingPattern<'a> {
  pub(crate) properties: &'a GradientProperties<'a>,
  pub(crate) transform: Affine,
}
impl SipHashable for ShadingPattern<'_> {
  fn sip_hash(&self) -> u128 {
    typed_hash::<ShadingPattern<'static>>(&(self.properties, self.transform))
  }
}
impl Cacheable for ShadingPattern<'_> {
  fn serialize(self, sc: &mut SerializeContext, root_ref: Ref) {
    let shading_ref = sc.register_cacheable(ShadingFunction {
      properties: self.properties,
      use_opacities: false,
    });
    let mut chunk = sc.new_chunk();
    let mut shading_pattern = chunk.shading_pattern(root_ref);
    shading_pattern.pair(Name(b"Shading"), shading_ref);
    shading_pattern.matrix(self.transform.to_cols_array());

    shading_pattern.finish();
    sc.output.object(chunk);
  }
}
