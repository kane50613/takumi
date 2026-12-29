use std::{cell::RefCell, collections::VecDeque, rc::Rc};

use super::TextFace;

/// The faces the runs of a render drew in lately, which the next runs drawing in an equal one
/// share.
#[derive(Clone, Default)]
pub(crate) struct InlineLayoutCache {
  faces: Rc<RefCell<VecDeque<Rc<TextFace>>>>,
}

impl InlineLayoutCache {
  /// `face`, or an equal face a run laid out lately drew in, which stays the latest.
  pub(crate) fn share_face(&self, face: TextFace) -> Rc<TextFace> {
    const RECENT_FACES: usize = 16;

    if face.image_glyph.is_some() {
      return Rc::new(face);
    }

    let mut faces = self.faces.borrow_mut();
    let held = faces.iter().rposition(|shared| shared.same_face(&face));
    let face = held
      .and_then(|index| faces.remove(index))
      .unwrap_or_else(|| Rc::new(face));

    if faces.len() == RECENT_FACES {
      faces.pop_front();
    }

    faces.push_back(Rc::clone(&face));
    face
  }
}
