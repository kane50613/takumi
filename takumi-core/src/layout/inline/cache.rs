use std::{collections::VecDeque, rc::Rc};

use super::{RunMetrics, TextFace};
use crate::fonts::simple_font_data::SimpleFontData;

/// The faces used most recently in this render.
#[derive(Default)]
pub(crate) struct InlineLayoutCache {
  faces: VecDeque<Rc<TextFace>>,
}

impl InlineLayoutCache {
  /// The face runs of `font` with `metrics` draw in.
  pub(crate) fn share_face(&mut self, font: &SimpleFontData, metrics: RunMetrics) -> Rc<TextFace> {
    share(
      &mut self.faces,
      metrics,
      |face, metrics| face.draws(font, metrics),
      |metrics| TextFace::new(font, metrics),
    )
  }
}

fn share<T, K>(
  recent: &mut VecDeque<Rc<T>>,
  key: K,
  matches: impl Fn(&T, &K) -> bool,
  create: impl FnOnce(K) -> T,
) -> Rc<T> {
  const RECENT_FONTS: usize = 16;

  let value = recent
    .iter()
    .rposition(|shared| matches(shared, &key))
    .and_then(|index| recent.remove(index))
    .unwrap_or_else(|| Rc::new(create(key)));
  if recent.len() == RECENT_FONTS {
    recent.pop_front();
  }
  recent.push_back(Rc::clone(&value));
  value
}

#[cfg(test)]
mod tests {
  use std::rc::Rc;

  use crate::layout::{
    inline::testing::{render_tree, span},
    node::Node,
  };

  #[test]
  fn equal_fonts_are_shared_across_boxes_but_spacing_stays_distinct() {
    let block = render_tree(
      [
        span("a"),
        Node::text("b").with_class_name("spaced"),
        span("c"),
      ],
      ".spaced { display: inline; letter-spacing: 2px; }",
    );
    let children: Vec<_> = block.root().children().collect();
    let first = children[0].context.inline_font();
    let spaced = children[1].context.inline_font();
    let last = children[2].context.inline_font();

    assert!(Rc::ptr_eq(&first, &last));
    assert_ne!(
      first.description.letter_spacing,
      spaced.description.letter_spacing
    );
  }
}
