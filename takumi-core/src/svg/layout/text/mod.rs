//! SVG text after Blink's `LayoutSVGText`: inline layout collects and shapes the characters of a
//! `text` as it does HTML text, on one line that never wraps, and a port of
//! `SvgTextLayoutAlgorithm` positions them. Approximate: SVG-in-font glyphs do not draw, and the
//! consecutive fragments of one element paint as one group, its decorations around its glyphs.

mod attributes;
mod layout_algorithm;
mod line;
mod paint;
mod text_path;

use std::rc::Rc;

pub(super) use self::{attributes::PositionLists, text_path::TextPathShape};
use super::{Container, Fill, Scope, Stroke, Styled, SvgLayout};
use crate::{
  context::RenderContext,
  layout::{
    inline::inline_node::InlineNode,
    node::{Node, NodeKind},
    tree::{NodeOrigin, RenderNode},
  },
  style::{Display, Float, Length, Position, TextDecorationLines, Visibility},
  svg::{HostReads, element::SvgElementKind, length::LengthAxis},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ElementKind {
  Text,
  Tspan,
  /// An `a`, which positions nothing.
  Anchor,
  TextPath,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LengthAdjust {
  Spacing,
  SpacingAndGlyphs,
}

/// The path a `textPath` sets text along and where on it the text starts.
struct TextPath {
  start_offset: f32,
  path: Rc<TextPathShape>,
}

/// The fill and stroke a decoration line is painted with.
struct DecorationStyle {
  fill: Option<Fill>,
  stroke: Option<Stroke>,
}

/// The decoration lines an element is drawn with, shared with the elements they come from.
#[derive(Clone, Default)]
struct Decorations {
  underline: Option<Rc<DecorationStyle>>,
  overline: Option<Rc<DecorationStyle>>,
  line_through: Option<Rc<DecorationStyle>>,
}

/// An element of a `text`, Blink's `LayoutSVGText`, `LayoutSVGTSpan`, `LayoutSVGInline`, or
/// `LayoutSVGTextPath`, with what it positions and paints its characters with.
struct TextElement {
  styled: Styled,
  kind: ElementKind,
  /// The `x`, `y`, `dx`, `dy` and `rotate` lists of a `text` or a `tspan`.
  positions: Option<Rc<PositionLists>>,
  /// A positive `textLength`, in user units.
  text_length: Option<f32>,
  length_adjust: LengthAdjust,
  /// The path of a `textPath`, none when it names no shape.
  text_path: Option<TextPath>,
  fill: Option<Fill>,
  stroke: Option<Stroke>,
  stroke_first: bool,
  visible: bool,
  decorations: Decorations,
  /// The `opacity` of it and the elements between it and the `text`, which groups its glyphs.
  opacity: f32,
}

/// A `text` as the boxes inline layout collects. A box's origin is the index of its element, and a
/// text's that of the element it sits in.
struct TextContent {
  root: RenderNode,
  elements: Vec<TextElement>,
}

impl TextContent {
  /// The index of the element the box `node` of this content belongs to.
  fn element_index(node: &RenderNode) -> usize {
    match node.origin {
      NodeOrigin::Authored { source_order } => source_order,
      _ => 0,
    }
  }

  /// The element the box `node` of this content belongs to.
  fn element(&self, node: &RenderNode) -> &TextElement {
    &self.elements[Self::element_index(node)]
  }
}

impl SvgLayout<'_> {
  /// Lays out the `text` element into `parent`.
  pub(super) fn convert_text(&mut self, text: &Styled, scope: &Scope, parent: &mut Container) {
    self.read(HostReads {
      color: false,
      fonts: true,
    });

    let Some(content) = self.text_content(text, scope) else {
      return;
    };
    let data = InlineNode::svg_text(&content.root).prepare_layout();
    let svg_data = attributes::SvgInlineNodeData::new(&content, &data, scope.view_box);
    let fragments = line::TextFragment::lay_out(&content, &data, &svg_data);

    if let Some(laid_out) =
      layout_algorithm::lay_out(&content, &svg_data, &fragments, &mut self.budget)
    {
      self.paint_text(&laid_out, parent);
    }
  }

  /// The boxes of `text`, none once the budget is spent.
  fn text_content(&mut self, text: &Styled, scope: &Scope) -> Option<TextContent> {
    let decorations = self.outer_decorations(text.index);
    let root = self.text_element(text.clone(), ElementKind::Text, None, decorations, scope);
    let mut elements = vec![root];
    let children = self.text_children(scope, 0, &mut elements)?;
    let mut root = RenderNode::new(
      text.context.clone(),
      NodeOrigin::Authored { source_order: 0 },
      None,
      Some(children.into()),
    );

    root.force_inline_layout = true;

    Some(TextContent { root, elements })
  }

  /// The boxes of the children of the element `parent`, each element costing an instance of the
  /// budget. An element that is not rendered leaves its characters out, as Blink makes no layout
  /// object for it.
  fn text_children(
    &mut self,
    scope: &Scope,
    parent: usize,
    elements: &mut Vec<TextElement>,
  ) -> Option<Vec<RenderNode>> {
    let (parent_index, parent_kind) = (elements[parent].styled.index, elements[parent].kind);
    let parent_context = elements[parent].styled.context.clone();
    let document = self.document;
    let mut children = Vec::new();

    for &child in &document.elements[parent_index].children {
      let kind = match document.elements[child].kind {
        SvgElementKind::CharacterData => {
          let NodeKind::Text(data) = &self.styles.node(child).kind else {
            continue;
          };

          if self.budget.spend_text_bytes(data.text.len()) {
            children.push(text_box(&parent_context, parent, &data.text));
          }

          continue;
        }
        SvgElementKind::Tspan => ElementKind::Tspan,
        SvgElementKind::G if self.styles.node(child).tag_name() == Some("a") => ElementKind::Anchor,
        // A `textPath` is only a direct child of a `text`.
        SvgElementKind::TextPath if parent_kind == ElementKind::Text => ElementKind::TextPath,
        _ => continue,
      };

      if !self.budget.spend_instance() {
        return None;
      }

      let styled = self.styled(child, &parent_context);

      if !self.is_visible_element(&styled, scope) {
        continue;
      }

      let decorations = elements[parent].decorations.clone();
      let mut element = self.text_element(
        styled,
        kind,
        Some(decorations),
        TextDecorationLines::empty(),
        scope,
      );

      element.opacity *= elements[parent].opacity;

      let id = elements.len();
      let context = inline_context(element.styled.context.clone());

      elements.push(element);

      if !self.budget.enter() {
        return None;
      }

      let grandchildren = self.text_children(scope, id, elements);

      self.budget.leave();

      children.push(RenderNode::new(
        context,
        NodeOrigin::Authored { source_order: id },
        None,
        Some(grandchildren?.into()),
      ));
    }

    Some(children)
  }

  /// The element `styled` of a `text`, decorated by its `parent`'s lines and those it declares, and
  /// the `text` itself also by the `outer` lines the elements above it declare.
  fn text_element(
    &mut self,
    styled: Styled,
    kind: ElementKind,
    parent: Option<Decorations>,
    outer: TextDecorationLines,
    scope: &Scope,
  ) -> TextElement {
    let index = styled.index;
    let text_length = (kind != ElementKind::Anchor)
      .then(|| self.length_attribute(index, "textLength"))
      .flatten()
      .map(|length| self.px(&styled, scope, &length, LengthAxis::X))
      .filter(|length| *length > 0.0);
    let length_adjust = if self.attribute(index, "lengthAdjust") == Some("spacingAndGlyphs") {
      LengthAdjust::SpacingAndGlyphs
    } else {
      LengthAdjust::Spacing
    };
    let positions =
      matches!(kind, ElementKind::Text | ElementKind::Tspan).then(|| self.position_lists(index));
    let text_path = (kind == ElementKind::TextPath)
      .then(|| self.text_path(&styled, scope))
      .flatten();
    let style = styled.style();
    let stroke_first = style.svg_inherited_data.paint_order.strokes_first();
    let visible = style.inherited_data.visibility == Visibility::Visible;
    let opacity = if kind == ElementKind::Text {
      1.0
    } else {
      style.svg_data.opacity.0.clamp(0.0, 1.0)
    };

    TextElement {
      fill: self.resolve_fill(&styled, true, scope),
      stroke: self.resolve_stroke(&styled, true, scope),
      decorations: self.decorations(&styled, scope, parent, outer),
      stroke_first,
      visible,
      opacity,
      positions,
      text_length,
      length_adjust,
      text_path,
      kind,
      styled,
    }
  }

  /// The decorations of an element: each line is drawn in the fill and stroke of the nearest
  /// element that declares it, up to the `text`, which stands for the elements above it.
  fn decorations(
    &mut self,
    styled: &Styled,
    scope: &Scope,
    parent: Option<Decorations>,
    outer: TextDecorationLines,
  ) -> Decorations {
    let declared = styled
      .style()
      .visual_data
      .text_decoration_line
      .unwrap_or_default()
      | outer;
    let parent = parent.unwrap_or_default();

    if declared.is_empty() {
      return parent;
    }

    let own = Rc::new(DecorationStyle {
      fill: self.resolve_fill(styled, true, scope),
      stroke: self.resolve_stroke(styled, true, scope),
    });
    let line = |line, inherited: Option<Rc<DecorationStyle>>| {
      if declared.contains(line) {
        Some(Rc::clone(&own))
      } else {
        inherited
      }
    };

    Decorations {
      underline: line(TextDecorationLines::UNDERLINE, parent.underline),
      overline: line(TextDecorationLines::OVERLINE, parent.overline),
      line_through: line(TextDecorationLines::LINE_THROUGH, parent.line_through),
    }
  }

  /// The decoration lines the elements above the one at `index` declare.
  fn outer_decorations(&self, index: usize) -> TextDecorationLines {
    let mut lines = TextDecorationLines::empty();
    let mut outer = self.document.elements[index].parent;

    while let Some(ancestor) = outer {
      if let Some(declared) = self
        .styled_in_place(ancestor)
        .style()
        .visual_data
        .text_decoration_line
      {
        lines |= declared;
      }

      outer = self.document.elements[ancestor].parent;
    }

    lines
  }

  /// The path a `textPath` runs along, none when invalid or past the budget.
  fn text_path(&mut self, text_path: &Styled, scope: &Scope) -> Option<TextPath> {
    let linked = self.href_target(text_path.index)?;
    let path = match self.text_paths.get(&linked) {
      Some(path) => Rc::clone(path),
      None => {
        let linked_styled = self.styled_in_place(linked);

        if !linked_styled.kind.is_shape() {
          return None;
        }

        let commands = self.shape_commands(&linked_styled, scope)?;
        let transform = self.resolve_transform(&linked_styled, scope);
        let path = Rc::new(TextPathShape::new(
          commands
            .into_iter()
            .map(|command| command.transformed(transform))
            .collect(),
        ));

        self.text_paths.insert(linked, Rc::clone(&path));
        path
      }
    };

    if !self.budget.spend_painted(path.commands.len()) {
      return None;
    }

    let start_offset = match self.length_attribute(text_path.index, "startOffset") {
      // A percentage is a distance along the whole path.
      Some(Length::Percentage(percent)) => (path.length() * f64::from(percent) / 100.0) as f32,
      Some(length) => self.px(text_path, scope, &length, LengthAxis::X),
      None => 0.0,
    };

    Some(TextPath { start_offset, path })
  }
}

/// The box of a text node in the element `element`, with its line breaks and tabs as spaces, as
/// Blink's `LayoutSVGInlineText` normalizes them.
fn text_box(parent: &RenderContext, element: usize, text: &str) -> RenderNode {
  let mut node = RenderNode::new(
    RenderContext::for_anonymous(parent),
    NodeOrigin::Authored {
      source_order: element,
    },
    Some(Node::text(text.replace(['\t', '\n', '\r'], " "))),
    None,
  );

  node.is_text_run = true;
  node
}

/// `context` as an inline box, which an element of a `text` is whatever its `display`, `position`,
/// or `float`.
fn inline_context(mut context: RenderContext) -> RenderContext {
  let base = &context.style.base_data;

  if base.display != Display::Inline
    || base.position != Position::Static
    || base.float != Float::None
  {
    let base = context.style_mut().base_data_mut();

    base.display = Display::Inline;
    base.position = Position::Static;
    base.float = Float::None;
  }

  context
}
