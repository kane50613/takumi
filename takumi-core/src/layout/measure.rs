//! Where a laid-out tree puts each box and text run, for callers that measure instead of paint.

use rustc_hash::FxHashMap;
use serde::Serialize;

use crate::{
  Error, Result,
  font_style::SizedFontStyle,
  geometry::{ComputedLayout as Layout, NodeId},
  layout::tree::{ContainingBlocks, LayoutResults, RenderNode},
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
  /// Measures every node of `root`, laid out in `layout_results`.
  pub fn of(root: &RenderNode, layout_results: &LayoutResults) -> Result<Self> {
    let mut visits = vec![TraversalVisit::Enter(TraversalEnter {
      current: root,
      node_id: NodeId::ROOT,
      transform: Affine::IDENTITY,
    })];
    let mut measured_by_node_id: FxHashMap<usize, MeasuredNode> = FxHashMap::default();
    let mut containing_blocks = ContainingBlocks::default();

    while let Some(visit) = visits.pop() {
      match visit {
        TraversalVisit::Enter(TraversalEnter {
          current,
          node_id,
          mut transform,
        }) => {
          let layout = layout_results.layout(node_id)?;

          transform *= Affine::translation(layout.location.x, layout.location.y);
          let mut local_transform = transform;
          local_transform *= current.context.style.local_transform(
            layout.size.width,
            layout.size.height,
            &current.context.sizing,
          );
          containing_blocks.record_placement(node_id, local_transform);

          let own_content =
            OwnContent::of_fragment(current, layout_results.view().fragment_items(node_id, 0));
          let font_style = SizedFontStyle::from_style(&current.context.style, &current.context);
          let items = own_content.fragment_items(&font_style).filter(|_| {
            current.should_create_inline_layout()
              || current.context.style.base_data.display != Display::None
          });
          let (runs, leading) = match items {
            Some(items) => {
              let (runs, inline_boxes) = items.measure_runs(current);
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
                  transform: (local_transform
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

          let layout_children = if current.children.is_some() {
            layout_results.box_children(node_id)?
          } else {
            &[]
          };

          if layout_children.is_empty() {
            measured_by_node_id.insert(
              usize::from(node_id),
              MeasuredNode::from_layout(layout, local_transform, leading, runs),
            );
            continue;
          }

          visits.push(TraversalVisit::Exit(MeasureExit {
            node_id,
            layout,
            local_transform,
            runs,
            leading,
            child_ids: layout_children.iter().map(|child| child.node_id).collect(),
          }));

          for child in layout_children.iter().rev() {
            let child_order = root.order + usize::from(child.node_id);
            let current = current
              .box_at(child_order)
              .ok_or(Error::InvalidLayoutNode(child.node_id.into()))?;
            let base_transform = containing_blocks
              .recorded_placement_for(child.hoisted_cb, local_transform)
              .unwrap_or(local_transform);

            visits.push(TraversalVisit::Enter(TraversalEnter {
              current,
              node_id: child.node_id,
              transform: base_transform,
            }));
          }
        }
        TraversalVisit::Exit(MeasureExit {
          node_id,
          layout,
          local_transform,
          runs,
          leading,
          child_ids,
        }) => {
          let mut children = leading;

          children.reserve(child_ids.len());
          for child_id in child_ids {
            let Some(child) = measured_by_node_id.remove(&usize::from(child_id)) else {
              return Err(Error::InvalidLayoutNode(child_id.into()));
            };
            children.push(child);
          }

          measured_by_node_id.insert(
            usize::from(node_id),
            MeasuredNode::from_layout(layout, local_transform, children, runs),
          );
        }
      };
    }

    measured_by_node_id
      .remove(&usize::from(NodeId::ROOT))
      .ok_or(Error::InvalidLayoutNode(NodeId::ROOT.into()))
  }

  fn from_layout(
    layout: Layout,
    local_transform: Affine,
    children: Vec<MeasuredNode>,
    runs: Vec<MeasuredTextRun>,
  ) -> Self {
    Self {
      width: layout.size.width,
      height: layout.size.height,
      transform: local_transform.to_cols_array(),
      children,
      runs,
    }
  }
}

struct TraversalEnter<'a> {
  current: &'a RenderNode,
  node_id: NodeId,
  transform: Affine,
}

enum TraversalVisit<'a> {
  Enter(TraversalEnter<'a>),
  Exit(MeasureExit),
}

struct MeasureExit {
  node_id: NodeId,
  layout: Layout,
  local_transform: Affine,
  runs: Vec<MeasuredTextRun>,
  /// The inline boxes an inline formatting context measured, ahead of its layout children.
  leading: Vec<MeasuredNode>,
  child_ids: Vec<NodeId>,
}
