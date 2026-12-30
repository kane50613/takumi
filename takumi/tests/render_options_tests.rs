//! The calls 2.24.2 read `RenderOptions` with, which have to compile until v3.
#![allow(deprecated)]

use std::{collections::HashMap, sync::Arc};

use takumi::prelude::{
  Fonts, GraphemeImages, ImageSource, Node, RenderOptions, StyleSheet, Viewport,
};

/// The fonts, which outlive the options they are read from.
fn fonts<'g>(options: RenderOptions<'g>) -> &'g Fonts {
  options.fonts()
}

#[test]
fn options_read_back_as_in_2_24_2() {
  let given = Fonts::default();
  let source: Arc<str> = "a.png".into();
  let options = RenderOptions::builder()
    .viewport(Viewport::new((200, 100)))
    .fonts(&given)
    .node(Node::text("Hello"))
    .stylesheet(Arc::new(StyleSheet::default()))
    .images(HashMap::new())
    .grapheme_images(GraphemeImages::default())
    .build();
  let viewport: &Viewport = options.viewport();
  let _: &Node = options.node();
  let stylesheet: &Arc<StyleSheet> = options.stylesheet();
  let images: &HashMap<Arc<str>, ImageSource> = options.images();
  let _: &GraphemeImages = options.grapheme_images();

  assert_eq!(*viewport, Viewport::new((200, 100)));
  assert_eq!(Arc::strong_count(stylesheet), 1);
  assert!(!images.contains_key(&source));
  assert!(std::ptr::eq(fonts(options), &given));
}
