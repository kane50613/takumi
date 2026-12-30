//! CSS inline layout supplies the boxes, bidi levels and shaped runs. SVG positions the
//! resulting clusters on a single line, then paints adjacent runs with their owner's paint.
mod draw;
mod position;
mod text_path;

use std::rc::Rc;

use cssparser::Parser;

use super::{Container, Fill, Scope, Stroke, Styled, SvgLayout};
use crate::{
  context::BoxStyle,
  layout::{
    inline::inline_node::InlineNode,
    node::{Node, NodeKind},
    tree::{BoxBuilder, BoxFlags, DraftId, LayoutBox, NodeOrigin},
  },
  style::{Display, Float, FromCss, Length, ParseMode, Position, TextDecorationLines, Visibility},
  svg::{HostReads, element::SvgElementKind as Tag, length::LengthAxis},
};
pub(super) use text_path::TextPathShape;

pub(in crate::svg::layout) struct PositionLists {
  axes: [Box<[Length]>; 4],
  angles: Vec<f32>,
}

fn lengths(value: &str) -> Option<Box<[Length]>> {
  let mut input = Parser::new(value);
  let mut list = Vec::new();
  while !input.is_exhausted() {
    list.push(Length::from_css_in(&mut ParseMode::SvgAttribute.parser(&mut input)).ok()?);
    let _ = input.try_parse(Parser::expect_comma);
  }
  Some(list.into())
}

const LINES: [TextDecorationLines; 3] = [
  TextDecorationLines::OVERLINE,
  TextDecorationLines::UNDERLINE,
  TextDecorationLines::LINE_THROUGH,
];

/// Only SVG data lives outside the CSS box tree. The owner of each decoration supplies its paint.
struct Span {
  lists: Option<Rc<PositionLists>>,
  path: Option<(Rc<TextPathShape>, f32)>,
  on_path: bool,
  length: Option<f32>,
  stretch: bool,
  opacity: f32,
  visible: bool,
  stroke_first: bool,
  fill: Option<Fill>,
  stroke: Option<Stroke>,
  lines: [Option<usize>; 3],
}

fn owner(node: &LayoutBox) -> usize {
  match node.origin {
    NodeOrigin::Authored { source_order } => source_order,
    _ => 0,
  }
}

impl SvgLayout<'_> {
  pub(super) fn convert_text(&mut self, text: &Styled, scope: &Scope, parent: &mut Container) {
    self.read(HostReads {
      fonts: true,
      color: false,
    });
    let mut spans = Vec::new();
    let mut builder = BoxBuilder::default();
    let Some(root) = self.inline(text, scope, None, &mut spans, &mut builder) else {
      return;
    };
    let boxes = builder.finish(root);
    let root = boxes.root();
    let data = InlineNode::svg_text(root).prepare_layout();
    let mut line = position::Line::default();
    if let Some(bounds) = line.layout(root, &data, &spans, scope.view_box, &mut self.budget) {
      self.draw_text(&line.runs, &spans, bounds, parent);
    }
  }

  fn inline(
    &mut self,
    node: &Styled,
    scope: &Scope,
    parent: Option<usize>,
    spans: &mut Vec<Span>,
    builder: &mut BoxBuilder,
  ) -> Option<DraftId> {
    let index = node.index;
    let style = node.style();
    let id = spans.len();
    let mut declared = style.visual_data.text_decoration_line.unwrap_or_default();
    let (mut lines, opacity) = if let Some(p) = parent {
      (
        spans[p].lines,
        spans[p].opacity * style.svg_data.opacity.0.clamp(0., 1.),
      )
    } else {
      let mut ancestor = self.document.elements[index].parent;
      while let Some(i) = ancestor {
        declared |= self
          .styled_in_place(i)
          .style()
          .visual_data
          .text_decoration_line
          .unwrap_or_default();
        ancestor = self.document.elements[i].parent;
      }
      ([None; 3], 1.)
    };
    for (line, owner) in LINES.into_iter().zip(&mut lines) {
      if declared.contains(line) {
        *owner = Some(id);
      }
    }
    let lists = matches!(node.kind, Tag::Text | Tag::Tspan).then(|| {
      if let Some(lists) = self.position_lists.get(&index) {
        return Rc::clone(lists);
      }
      let lists = Rc::new(PositionLists {
        axes: ["x", "y", "dx", "dy"].map(|key| {
          self
            .attribute(index, key)
            .and_then(lengths)
            .unwrap_or_default()
        }),
        angles: self.number_list(index, "rotate").unwrap_or_default(),
      });
      self.position_lists.insert(index, Rc::clone(&lists));
      lists
    });
    let on_path = node.kind == Tag::TextPath;
    let length = self
      .length_attribute(index, "textLength")
      .filter(|_| on_path || lists.is_some())
      .map(|v| self.px(node, scope, &v, LengthAxis::X))
      .filter(|v| *v > 0.);
    spans.push(Span {
      lines,
      opacity,
      lists,
      length,
      on_path,
      path: if on_path {
        self.baseline_path(node, scope)
      } else {
        None
      },
      stretch: self.attribute(index, "lengthAdjust") == Some("spacingAndGlyphs"),
      visible: style.inherited_data.visibility == Visibility::Visible,
      stroke_first: style.svg_inherited_data.paint_order.strokes_first(),
      fill: self.resolve_fill(node, true, scope),
      stroke: self.resolve_stroke(node, true, scope),
    });
    let origin = NodeOrigin::Authored { source_order: id };
    let mut children = Vec::new();
    for i in self.document.children(index) {
      match self.document.elements[i].kind {
        Tag::CharacterData => {
          if let NodeKind::Text(data) = &self.styles.node(i).kind
            && self.budget.spend_text_bytes(data.text.len())
          {
            let text = Node::text(data.text.replace(['\t', '\r', '\n'], " "));
            let mut run =
              LayoutBox::new(BoxStyle::for_anonymous(&node.context), origin, Some(text));
            run.flags |= BoxFlags::TEXT_RUN;
            children.push(builder.push(run, Vec::new()));
          }
          continue;
        }
        Tag::Tspan => {}
        Tag::G if self.styles.node(i).tag_name() == Some("a") => {}
        Tag::TextPath if id == 0 => {}
        _ => continue,
      }
      if !self.budget.spend_instance() {
        return None;
      }
      let child = self.styled(i, &node.context);
      if self.is_visible_element(&child, scope) {
        children
          .push(self.deeper(|layout| layout.inline(&child, scope, Some(id), spans, builder))??);
      }
    }
    let mut context = node.context.clone();
    if parent.is_some() {
      let base = &context.style.base_data;
      if (base.display, base.position, base.float)
        != (Display::Inline, Position::Static, Float::None)
      {
        let base = context.style_mut().base_data_mut();
        base.display = Display::Inline;
        base.position = Position::Static;
        base.float = Float::None;
      }
    }
    let mut result = LayoutBox::new(context, origin, None);
    if parent.is_none() {
      result.flags |= BoxFlags::FORCES_INLINE_LAYOUT;
    }
    Some(builder.push(result, children))
  }

  fn baseline_path(&mut self, node: &Styled, scope: &Scope) -> Option<(Rc<TextPathShape>, f32)> {
    let id = self.href_target(node.index)?;
    if !self.text_paths.contains_key(&id) {
      let target = self.styled_in_place(id);
      if !target.kind.is_shape() {
        return None;
      }
      let transform = self.resolve_transform(&target, scope);
      let path = self
        .shape_commands(&target, scope)?
        .into_iter()
        .map(|c| c.transformed(transform))
        .collect();
      self
        .text_paths
        .insert(id, Rc::new(TextPathShape::new(path)));
    }
    let path = self.text_paths.get(&id)?;
    self
      .budget
      .spend_painted(path.commands.len())
      .then_some(())?;
    let start = match self.length_attribute(node.index, "startOffset") {
      Some(Length::Percentage(p)) => path.length() * p / 100.,
      Some(v) => self.px(node, scope, &v, LengthAxis::X),
      None => 0.,
    };
    Some((Rc::clone(path), start))
  }
}
