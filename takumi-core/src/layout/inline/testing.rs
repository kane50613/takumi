//! The tree and atomic inline layout the inline layout tests share.

use std::{rc::Rc, sync::Arc};

use crate::{
  context::{BoxStyle, RenderResources},
  fonts::shaping::testing::{GEIST_MONO, register},
  geometry::{AvailableSpace, Size},
  layout::{
    block::BlockLayoutAlgorithm,
    constraint_space::{AutoSizeBehavior, ConstraintSpace},
    fragmentation_layout_input::FragmentationLayoutInput,
    frame::LayoutFrame,
    inline::{
      atomic_inline::BoxAtomicInline, inline_item_result::LayoutResult,
      inline_layout_algorithm::LineBoxFragment, inline_node_data::InlineNodeData,
      line_breaker::AtomicInlineLayout,
    },
    layout_result::LayoutResult as BoxLayoutResult,
    line_clamp_data::LineClampData,
    node::Node,
    tree::{BoxRef, Boxes, LayoutTree},
  },
  layout_unit::LayoutUnit,
  resources::font::Fonts,
  style::{SizingContext, StyleSheet},
  viewport::Viewport,
};

/// Blink's tests lay out with Ahem, whose glyphs are 1em wide; Geist Mono's are 0.6em, so their
/// widths here are Blink's times 0.6.
const CSS: &str = ".container { display: block; font-size: 10px; font-family: 'Geist Mono'; line-height: 1 } \
  .span { display: inline } .atomic { display: inline-block; width: 18px; height: 10px }";

pub(crate) struct TestAtomicInline;

impl<'c> AtomicInlineLayout<'c> for TestAtomicInline {
  fn layout(&mut self, node: BoxRef<'c>) -> LayoutResult {
    let mut tree = LayoutTree::new(node.boxes());
    let result =
      BoxAtomicInline::new(&mut tree, Size::all(AvailableSpace::MaxContent)).layout(node);

    LayoutResult {
      baseline: None,
      ..result
    }
  }

  fn layout_float(
    &mut self,
    node: BoxRef<'c>,
    space: &ConstraintSpace,
    input: &FragmentationLayoutInput,
  ) -> Rc<BoxLayoutResult> {
    let mut tree = LayoutTree::new(node.boxes());

    BoxAtomicInline::new(&mut tree, Size::all(AvailableSpace::MaxContent))
      .layout_float(node, space, input)
  }

  fn layout_block_in_inline(
    &mut self,
    node: BoxRef<'c>,
    space: &ConstraintSpace,
    input: &FragmentationLayoutInput,
  ) -> Rc<BoxLayoutResult> {
    let mut tree = LayoutTree::new(node.boxes());

    BoxAtomicInline::new(&mut tree, Size::all(AvailableSpace::MaxContent))
      .layout_block_in_inline(node, space, input)
  }

  fn min_max_sizes(&mut self, node: BoxRef<'c>) -> (LayoutUnit, LayoutUnit) {
    let width = self.layout(node).inline_size;

    (width, width)
  }
}

/// `root` laid out with `css`, its only font the family `family` at `path`.
pub(crate) fn render_root(path: &str, family: &str, root: Node, css: &str) -> Boxes {
  let mut fonts = Fonts::default();

  register(&mut fonts, path, family);
  render_with_fonts(&fonts, root, css)
}

/// `root` styled with `css` and `fonts`.
pub(crate) fn render_with_fonts(fonts: &Fonts, root: Node, css: &str) -> Boxes {
  let context = BoxStyle::root(
    RenderResources::builder()
      .fonts(fonts.snapshot())
      .stylesheet(Arc::new(StyleSheet::parse(css).expect("stylesheet parses")))
      .build(),
    SizingContext::builder()
      .viewport(Viewport::default())
      .build(),
  );

  Boxes::from_node(&context, root)
}

/// `children` in a block of Geist Mono.
pub(crate) fn render_tree(children: impl Into<Vec<Node>>, css: &str) -> Boxes {
  render_root(
    GEIST_MONO,
    "Geist Mono",
    Node::container(children).with_class_name("container"),
    &format!("{CSS} {css}"),
  )
}

pub(crate) fn span(text: &str) -> Node {
  Node::text(text).with_class_name("span")
}

/// `block`'s lines laid out `available_width` wide on its own, for
/// `read` to read with the items they lay out.
pub(crate) fn read_lines<'r, R>(
  block: BoxRef<'r>,
  available_width: f32,
  read: impl FnOnce(&InlineNodeData<'r>, &[LineBoxFragment<'_, 'r>]) -> R,
) -> R {
  let mut tree = LayoutTree::new(block.boxes());
  let items_data = tree.inline_node_data(block.id);
  let mut space = ConstraintSpace::new(
    Some(LayoutUnit::from_float(available_width)),
    block.context.style.inherited_data.direction,
  );

  space.is_new_formatting_context = true;
  space.inline_auto_behavior = AutoSizeBehavior::StretchImplicit;

  let input = FragmentationLayoutInput::default();
  let mut clamp = LineClampData::default();

  loop {
    let frame = LayoutFrame::new(&mut tree, block.id, &space, &input);
    let mut algorithm = BlockLayoutAlgorithm::new(frame, clamp);
    let lines = algorithm
      .start()
      .and_then(|()| algorithm.layout_lines(&items_data))
      .expect("the lines lay out");

    if !algorithm.clamp_hid_nothing() {
      return read(&items_data, &lines);
    }
    clamp = LineClampData::dont_clamp();
  }
}
