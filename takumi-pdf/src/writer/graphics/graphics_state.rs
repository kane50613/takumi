use pdf_writer::{Finish, Name, Ref, types::BlendMode};

use crate::writer::{
  num::NormalizedF32,
  serialize::{Cacheable, SerializeContext},
};

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Default)]
pub(crate) struct ExtGState {
  /// The non-stroking alpha.
  pub(crate) non_stroking_alpha: Option<NormalizedF32>,
  /// The stroking alpha.
  pub(crate) stroking_alpha: Option<NormalizedF32>,
  /// The blend mode.
  pub(crate) blend_mode: Option<BlendMode>,
  /// An active mask.
  pub(crate) mask: Option<Ref>,
}

impl Cacheable for ExtGState {
  fn serialize(self, sc: &mut SerializeContext, root_ref: Ref) {
    let mut chunk = sc.new_chunk();

    let mut ext_st = chunk.ext_graphics(root_ref);
    if let Some(nsa) = self.non_stroking_alpha {
      ext_st.non_stroking_alpha(nsa.get());
    }

    if let Some(sa) = self.stroking_alpha {
      ext_st.stroking_alpha(sa.get());
    }

    if let Some(bm) = self.blend_mode {
      ext_st.blend_mode(bm);
    }

    if let Some(mask_ref) = self.mask {
      ext_st.pair(Name(b"SMask"), mask_ref);
    }

    ext_st.finish();
    sc.output.object(chunk);
  }
}
