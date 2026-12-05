use std::hash::Hash;

use pdf_writer::{Finish, Name, Ref, types::BlendMode};
use takumi_core::{geometry::Rect, style::Affine};

use crate::writer::{
  chunk_container::ChunkContainer,
  configure::ValidationError,
  graphics::mask::Mask,
  num::NormalizedF32,
  resource,
  resource::Resourceable,
  serialize::{Cacheable, SerializeContext},
};

/// A graphics state containing information about
/// - The current stroking alpha.
/// - The current non-stroking alpha.
/// - The current blend mode.
/// - The current mask.
///
/// This struct exposes a builder pattern for setting the various properties individually.
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Default)]
pub(crate) struct ExtGState {
  /// The non-stroking alpha.
  non_stroking_alpha: Option<NormalizedF32>,
  /// The stroking alpha.
  stroking_alpha: Option<NormalizedF32>,
  /// The blend mode.
  blend_mode: Option<BlendMode>,
  /// An active mask.
  mask: Option<Ref>,
}

impl ExtGState {
  /// Create a new, empty graphics state.
  #[inline]
  pub(crate) fn new() -> Self {
    Self::default()
  }

  /// Create a new graphics state with a stroking alpha.
  #[must_use]
  #[inline]
  pub(crate) fn stroking_alpha(mut self, stroking_alpha: NormalizedF32) -> Self {
    self.stroking_alpha = Some(stroking_alpha);
    self
  }

  /// Create a new graphics state with a non-stroking alpha.
  #[must_use]
  #[inline]
  pub(crate) fn non_stroking_alpha(mut self, non_stroking_alpha: NormalizedF32) -> Self {
    self.non_stroking_alpha = Some(non_stroking_alpha);
    self
  }

  /// Create a new graphics state with a blend mode.
  #[must_use]
  #[inline]
  pub(crate) fn blend_mode(mut self, blend_mode: BlendMode) -> Self {
    self.blend_mode = Some(blend_mode);
    self
  }

  /// Create a new graphics state with a mask.
  #[must_use]
  pub(crate) fn mask(
    mut self,
    mask: Mask,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
  ) -> Self {
    let mask_ref = sc.register_cacheable(chunk_container, mask);
    self.mask = Some(mask_ref);
    self
  }

  /// Check whether the graphics state is empty.
  #[inline]
  pub(crate) fn empty(&self) -> bool {
    self.mask.is_none()
      && self.stroking_alpha.is_none()
      && self.non_stroking_alpha.is_none()
      && self.blend_mode.is_none()
  }

  /// Integrate another graphics state into the current one. This is done by replacing
  /// all active properties of the other graphics state in the current graphics state, while
  /// leaving the inactive ones unchanged.
  #[inline]
  pub(crate) fn combine(&mut self, other: &ExtGState) {
    if let Some(stroking_alpha) = other.stroking_alpha {
      self.stroking_alpha = Some(stroking_alpha);
    }

    if let Some(non_stroking_alpha) = other.non_stroking_alpha {
      self.non_stroking_alpha = Some(non_stroking_alpha);
    }

    if let Some(blend_mode) = other.blend_mode {
      self.blend_mode = Some(blend_mode);
    }

    if let Some(mask) = other.mask {
      self.mask = Some(mask);
    }
  }
}

impl Cacheable for ExtGState {
  fn serialize(
    self,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
    root_ref: Ref,
  ) {
    let chunk = &mut chunk_container.non_stream.ext_g_states;

    let mut ext_st = chunk.ext_graphics(root_ref);
    if let Some(nsa) = self.non_stroking_alpha {
      if nsa != NormalizedF32::ONE {
        sc.register_validation_error(ValidationError::Transparency(sc.location));
      }

      ext_st.non_stroking_alpha(nsa.get());
    }

    if let Some(sa) = self.stroking_alpha {
      if sa != NormalizedF32::ONE {
        sc.register_validation_error(ValidationError::Transparency(sc.location));
      }

      ext_st.stroking_alpha(sa.get());
    }

    if let Some(bm) = self.blend_mode {
      if bm != BlendMode::Normal {
        sc.register_validation_error(ValidationError::Transparency(sc.location));
      }

      ext_st.blend_mode(bm);
    }

    if let Some(mask_ref) = self.mask {
      sc.register_validation_error(ValidationError::Transparency(sc.location));

      ext_st.pair(Name(b"SMask"), mask_ref);
    }

    ext_st.finish();
  }
}

impl Resourceable for ExtGState {
  type Resource = resource::ExtGState;
}

/// A simulation of the PDF graphics state, so that we
/// can write our transforms/graphics state all at once
/// when adding an image/path instead of having to
/// use `save_state`/`restore_state` excessively.
#[derive(Debug, PartialEq, Clone)]
pub(crate) struct GraphicsState {
  ext_g_state: ExtGState,
  ctm: Affine,
}
impl Eq for GraphicsState {}

impl Hash for GraphicsState {
  fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
    self.ext_g_state.hash(state);
    self.ctm.hash(state);
  }
}

impl Default for GraphicsState {
  fn default() -> Self {
    Self {
      ext_g_state: ExtGState::new(),
      ctm: Affine::IDENTITY,
    }
  }
}

impl GraphicsState {
  pub(crate) fn combine(&mut self, other: &ExtGState) {
    self.ext_g_state.combine(other);
  }

  pub(crate) fn concat_transform(&mut self, transform: Affine) {
    self.ctm = self.ctm * transform;
  }

  pub(crate) fn transform(&self) -> Affine {
    self.ctm
  }

  pub(crate) fn ext_g_state(&self) -> &ExtGState {
    &self.ext_g_state
  }
}

/// The current graphics state and the ones `q` saved beneath it.
#[derive(Debug, Hash, Eq, PartialEq)]
pub struct GraphicsStates {
  current: GraphicsState,
  saved: Vec<GraphicsState>,
}

impl GraphicsStates {
  pub(crate) fn new() -> Self {
    GraphicsStates {
      current: GraphicsState::default(),
      saved: Vec::new(),
    }
  }

  pub(crate) fn cur(&self) -> &GraphicsState {
    &self.current
  }

  pub(crate) fn cur_mut(&mut self) -> &mut GraphicsState {
    &mut self.current
  }

  pub(crate) fn save_state(&mut self) {
    self.saved.push(self.current.clone());
  }

  pub(crate) fn restore_state(&mut self) {
    if let Some(state) = self.saved.pop() {
      self.current = state;
    }
  }

  pub(crate) fn combine(&mut self, other: &ExtGState) {
    self.cur_mut().combine(other);
  }

  pub(crate) fn transform(&mut self, transform: Affine) {
    self.cur_mut().concat_transform(transform);
  }

  pub(crate) fn transform_bbox(&self, bbox: Rect<f32>) -> Rect<f32> {
    // Important: This does not take the root transform of the
    // corresponding ContentBuilder into account, because we
    // want it to be in writer coordinates, not in PDF
    // coordinates.
    bbox.transformed(self.cur().transform()).unwrap_or(bbox)
  }
}
