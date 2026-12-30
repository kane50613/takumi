//! Where a laid-out tree puts each box and text run, for callers that measure instead of paint.

use serde::Serialize;

use crate::{
  font_style::SizedFontStyle,
  layout::tree::{BoxId, Boxes, LayoutResults},
  painter::OwnContent,
  style::{Affine, Display},
};

/// Information about a text run in an inline layout.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MeasuredTextRun {
  /// The text content of this run.
  pub text: String,
  /// The x position of the run.
  pub x: f32,
  /// The y position of the run.
  pub y: f32,
  /// The width of the run.
  pub width: f32,
  /// The height of the run.
  pub height: f32,
}

/// The result of a layout measurement.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MeasuredNode {
  /// The width of the node.
  pub width: f32,
  /// The height of the node.
  pub height: f32,
  /// The transform matrix of the node.
  pub transform: [f32; 6],
  /// The children of the node (including inline boxes).
  pub children: Vec<MeasuredNode>,
  /// Text runs for inline layouts.
  pub runs: Vec<MeasuredTextRun>,
}

impl MeasuredNode {
  /// Measures the boxes `boxes` lays out, as `results` placed them.
  pub fn of(boxes: &Boxes, results: &LayoutResults) -> Self {
    let root = boxes.root();
    // By box: what it measures, how many inline boxes lead its children, and where its children
    // start. A box comes after the one that lays it out and after its containing block.
    let mut measured: Vec<Option<(Self, usize, Affine)>> = Vec::new();

    for node in root.descendants() {
      let placement = |id: BoxId| Some(measured[usize::from(id)].as_ref()?.2);
      let base = match node.layout_parent() {
        Some(parent) if results.is_child(node) => placement(parent.id).map(|base| {
          results
            .hoisted_cb(node.id)
            .and_then(placement)
            .unwrap_or(base)
        }),
        None if node == root => Some(Affine::IDENTITY),
        _ => None,
      };
      let Some(base) = base else {
        measured.push(None);
        continue;
      };
      let layout = results.layout(node.id);
      let transform = base
        * Affine::translation(layout.location.x, layout.location.y)
        * node.context.style.local_transform(
          layout.size.width,
          layout.size.height,
          &node.context.sizing,
        );
      let own_content = OwnContent::of_fragment(node, results.fragment_items(node.id, 0));
      let font_style = SizedFontStyle::from_style(&node.context.style, &node.context);
      let items = own_content.fragment_items(&font_style).filter(|_| {
        node.should_create_inline_layout() || node.context.style.base_data.display != Display::None
      });
      let (runs, children) = match items {
        Some(items) => {
          let (runs, inline_boxes) = items.measure_runs(node);
          let runs = runs
            .into_iter()
            .map(|run| MeasuredTextRun {
              text: run.text.to_string(),
              x: run.x,
              y: run.y,
              width: run.width,
              height: run.height,
            })
            .collect();
          // Inline layout places boxes against the content box, while every measured node's
          // transform is absolute.
          let content_offset = layout.content_box_offset();
          let children = inline_boxes
            .into_iter()
            .map(|inline_box| MeasuredNode {
              width: inline_box.width,
              height: inline_box.height,
              transform: (transform
                * Affine::translation(
                  inline_box.x + content_offset.x,
                  inline_box.y + content_offset.y,
                ))
              .to_cols_array(),
              children: Vec::new(),
              runs: Vec::new(),
            })
            .collect();

          (runs, children)
        }
        None => (Vec::new(), Vec::new()),
      };

      let leading = children.len();

      measured.push(Some((
        Self {
          width: layout.size.width,
          height: layout.size.height,
          transform: transform.to_cols_array(),
          children,
          runs,
        },
        leading,
        transform,
      )));
    }

    loop {
      let index = measured.len() - 1;
      let Some(Some((mut node, leading, _))) = measured.pop() else {
        continue;
      };

      // They were taken in from the last one up.
      node.children[leading..].reverse();

      let Some(parent) = boxes.get(BoxId::new(index)).layout_parent() else {
        return node;
      };

      if let Some((parent, ..)) = &mut measured[usize::from(parent.id)] {
        parent.children.push(node);
      }
    }
  }
}
