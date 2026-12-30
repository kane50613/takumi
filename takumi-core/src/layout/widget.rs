//! HTML's rendering of the widgets a static frame shows: a `<details>` as its summary, with the
//! rest of its content when it is open, a drop-down `<select>` as the option it has selected, and
//! the box of a checkbox, radio button, `<progress>`, or `<meter>`, which the painter fills.
//! <https://html.spec.whatwg.org/multipage/rendering.html#widgets>
//!
//! Blink draws these from a shadow tree and its theme. takumi sets up the same boxes on the node
//! tree before the cascade, as presets the author's styles still override, and the render tree
//! leaves out what a closed `<details>`, a drop-down box, a `<progress>`, or a `<meter>` hides,
//! whatever the author's styles say.
//! Building them as ordinary boxes keeps them in reach of both the HTML and the JSX entry points,
//! and of every renderer, without a painter of its own.

use std::{mem::replace, sync::Arc};

use crate::{
  context::{BoxStyle, ResolvedStyle},
  form_control::{
    Control, ControlPart, has_attribute, is_drop_down_select, select_display_size, selected_option,
    text_content,
  },
  layout::node::{HtmlTag, Node, NodeKind},
  layout::preset::Preset,
  layout_unit::LayoutUnit,
  style::{Appearance, BorderStyle, Display, Length, LineHeight, LineWidth, SpacePair},
};

impl Preset {
  /// Adds the preset's declarations after those `node` already has, so they win over them.
  fn push_to(&self, node: &mut Node) {
    let style = self.style();

    match &mut node.metadata.preset {
      Some(preset) => {
        let preset = Arc::make_mut(preset);

        for declaration in style.declarations.iter() {
          preset.push(declaration.clone(), false);
        }
      }
      None => node.metadata.preset = Some(Arc::clone(style)),
    }
  }
}

/// `html.css`'s `details > summary:first-of-type`, and `details[open] > summary:first-of-type`.
static CLOSED_SUMMARY: Preset = Preset::new(
  "display:list-item;counter-increment:list-item 0;list-style:disclosure-closed inside",
);
static OPEN_SUMMARY: Preset =
  Preset::new("display:list-item;counter-increment:list-item 0;list-style:disclosure-open inside");

/// The label of the summary Blink's `HTMLDetailsElement` shadow tree gives a `<details>` without
/// one.
const DEFAULT_SUMMARY: &str = "Details";

/// `html.css`'s `select` with the form controls' shared font and colors, as the `input` preset
/// takes them. Blink lays a drop-down box out as a flex box, whose `align-items: center` centers
/// the inner box. takumi keeps a block, which `align-content` centers.
/// <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/html/forms/html_select_element.cc>
static SELECT: Preset = Preset::new(
  "margin:0;font-style:normal;font-variant:normal;font-weight:normal;font-stretch:normal;font-size:13.333333px;font-family:system-ui;color:#000;letter-spacing:0;word-spacing:0;line-height:normal;text-transform:none;text-indent:0;text-shadow:none;text-align:start;display:inline-block;align-items:center;align-content:center;box-sizing:border-box;white-space:pre;background-color:#fff;border:1px solid #767676;border-radius:0",
);
/// `html.css`'s disabled form control colors, as `button:disabled` has them.
static DISABLED_SELECT: Preset = Preset::new(
  "color:rgba(16,16,16,0.3);background-color:rgba(239,239,239,0.3);border-color:rgba(118,118,118,0.3)",
);
/// Blink's `MenuListInnerElement`, the one box a drop-down `<select>` draws: inset by
/// `LayoutThemeDefault`'s internal padding, 4px at the start and 1px at the top and bottom, then a
/// column for the label and one 15px wide for the arrow, 1px past the label as the theme's end
/// padding has it. Blink's default theme takes 15px from the scrollbar arrow on Linux and Windows;
/// Chrome on macOS takes 12px.
/// <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/layout_theme_default.cc>
static INNER: Preset = Preset::new(
  "display:grid;grid-template-columns:minmax(0,1fr) 15px;column-gap:1px;align-items:center;padding-block:1px;padding-inline:4px 0",
);
/// The label the inner box shows, clipped at the arrow.
static LABEL: Preset = Preset::new("grid-row:1;grid-column:1;overflow:clip;white-space:pre");
/// The text of an option the box does not show, which still widens it, as
/// `MenuListIntrinsicInlineSize` takes the widest option in the select's style.
/// <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/layout_box.cc>
static WIDTH_PROBE: Preset =
  Preset::new("grid-row:1;grid-column:1;overflow:clip;white-space:pre;visibility:hidden");
/// The arrow `NativeThemeBase::PaintMenuList` strokes: a `v` 8px wide and 4px tall, 2px thick, at
/// the center of the 15px arrow column. A square of right and bottom borders turned 45° draws it,
/// its stroke's centerline 8px across, raised so the `v` centers on the row.
/// <https://source.chromium.org/chromium/chromium/src/+/main:ui/native_theme/native_theme_base.cc>
static ARROW: Preset = Preset::new(
  "grid-row:1;grid-column:2;justify-self:center;align-self:center;box-sizing:border-box;width:6.657px;height:6.657px;border-right:2px solid currentcolor;border-bottom:2px solid currentcolor;transform:translateY(-0.828px) rotate(45deg)",
);

/// `html.css` for `input[type=checkbox]`, `input[type=radio]`, `progress`, and `meter`.
static CHECKBOX: Preset =
  Preset::new("display:inline-block;box-sizing:border-box;margin:3px 3px 3px 4px;appearance:auto");
static RADIO: Preset =
  Preset::new("display:inline-block;box-sizing:border-box;margin:3px 3px 0 5px;appearance:auto");
static PROGRESS: Preset = Preset::new(
  "display:inline-block;box-sizing:border-box;width:10em;height:1em;vertical-align:-0.2em;appearance:auto",
);
static METER: Preset = Preset::new(
  "display:inline-block;box-sizing:border-box;width:5em;height:1em;vertical-align:-0.2em;appearance:auto",
);

/// Blink's theme size of a checkbox or radio button, in CSS px.
const CHECKABLE_SIZE: f32 = 13.0;

/// Sets up the widgets under `root` as HTML renders them, before the cascade reads its tree.
pub(crate) fn render_widgets(root: &mut Node) {
  let mut stack = vec![(root, false)];

  while let Some((node, in_disabled_fieldset)) = stack.pop() {
    if node.is_element(HtmlTag::Details) {
      render_details(node);
    } else if is_drop_down_select(node) {
      render_drop_down(node, in_disabled_fieldset);
      // Only the inner box added here is shown, and it has no widget. Nothing under the options is
      // set up, so a select nested there does not read their text again.
      continue;
    } else {
      render_control(node, in_disabled_fieldset);
    }

    let disables = node.is_element(HtmlTag::Fieldset) && has_attribute(node, "disabled");
    let first_legend = children(node)
      .iter()
      .position(|child| child.is_element(HtmlTag::Legend));

    if let NodeKind::Container { children } = &mut node.kind {
      for (index, child) in children.iter_mut().enumerate() {
        // HTML exempts the first `<legend>` of a disabled fieldset.
        let disabled = in_disabled_fieldset || (disables && Some(index) != first_legend);

        stack.push((child, disabled));
      }
    }
  }
}

/// The one child of `node` that gets a box, when it shows one alone: a closed `<details>`'s
/// summary, or the inner box [`render_widgets`] gives a drop-down `<select>`, its last child.
/// A `<progress>` or `<meter>` shows none, which an index past its last child says.
pub(crate) fn shown_child(node: &Node, children: &[Node]) -> Option<usize> {
  if matches!(node.html_tag(), Some(HtmlTag::Progress | HtmlTag::Meter)) {
    return Some(children.len());
  }

  if is_drop_down_select(node) {
    return children.len().checked_sub(1);
  }

  if !node.is_element(HtmlTag::Details) || has_attribute(node, "open") {
    return None;
  }

  children
    .iter()
    .position(|child| child.is_element(HtmlTag::Summary))
}

/// Marks the first `<summary>` of `details` with its disclosure triangle, giving it the default
/// one when it has none.
fn render_details(details: &mut Node) {
  let open = has_attribute(details, "open");
  let Some(children) = wrap_content(details) else {
    return;
  };
  let index = match children
    .iter()
    .position(|child| child.is_element(HtmlTag::Summary))
  {
    Some(index) => index,
    None => {
      children.insert(0, default_summary());
      0
    }
  };

  if open {
    OPEN_SUMMARY.push_to(&mut children[index]);
  } else {
    CLOSED_SUMMARY.push_to(&mut children[index]);
  }
}

/// Turns `node` into a container, its own text or image becoming a child, so the render tree can
/// put boxes beside its content or leave the content out. A node holding only text is a text node.
fn wrap_content(node: &mut Node) -> Option<&mut Vec<Node>> {
  let empty = NodeKind::Container {
    children: Vec::new(),
  };
  let content = match replace(&mut node.kind, empty) {
    NodeKind::Container { children } => children,
    NodeKind::Text(text) => vec![Node::text(text.text)],
    NodeKind::Image(image) => vec![Node::image(image)],
  };

  node.kind = NodeKind::Container { children: content };

  match &mut node.kind {
    NodeKind::Container { children } => Some(children),
    NodeKind::Text(_) | NodeKind::Image(_) => None,
  }
}

/// Gives a checkbox, radio button, `<progress>`, or `<meter>` its box and the state it shows.
fn render_control(node: &mut Node, in_disabled_fieldset: bool) {
  let disabled = in_disabled_fieldset || has_attribute(node, "disabled");
  let Some(control) = Control::of(node, disabled) else {
    return;
  };
  let preset = match control.part {
    ControlPart::Checkbox { .. } => &CHECKBOX,
    ControlPart::Radio { .. } => &RADIO,
    ControlPart::Progress { .. } => &PROGRESS,
    ControlPart::Meter { .. } => &METER,
  };

  preset.push_to(node);
  if !control.is_checkable() {
    wrap_content(node);
  }
  node.metadata.control = Some(control);
}

/// Blink's `ThemePartIntrinsicSize`: the content size of a checkbox or radio button its theme
/// paints, in both axes.
pub(crate) fn default_checkable_size(context: &BoxStyle) -> Option<LayoutUnit> {
  context
    .control
    .filter(|control| {
      control.is_checkable() && context.style.misc3_data.appearance != Appearance::None
    })
    .map(|_| LayoutUnit::from_float(context.to_device(CHECKABLE_SIZE)))
}

/// Blink's `LayoutTheme::AdjustStyle` for a themed control: an atomic box, and for a checkbox or
/// radio button no padding, border, or radius but the circle a radio button's shadow follows.
pub(crate) fn adjust_control(context: &mut BoxStyle, control: Control) {
  if context.style.misc3_data.appearance == Appearance::None {
    return;
  }

  // A widget is atomic, whatever inline or table-internal box its style asks for.
  let display = context.style.base_data.display;
  context.style_mut().base_data_mut().display = match display {
    Display::Inline
    | Display::InlineTable
    | Display::TableRowGroup
    | Display::TableHeaderGroup
    | Display::TableFooterGroup
    | Display::TableRow
    | Display::TableColumnGroup
    | Display::TableColumn
    | Display::TableCell
    | Display::TableCaption => Display::InlineBlock,
    Display::ListItem | Display::Table => Display::Block,
    display => display,
  };

  if !control.is_checkable() {
    return;
  }

  let box_data = context.style_mut().box_data_mut();

  for padding in [
    &mut box_data.padding_top,
    &mut box_data.padding_right,
    &mut box_data.padding_bottom,
    &mut box_data.padding_left,
  ] {
    *padding = Length::zero();
  }
  for style in [
    &mut box_data.border_top_style,
    &mut box_data.border_right_style,
    &mut box_data.border_bottom_style,
    &mut box_data.border_left_style,
  ] {
    *style = BorderStyle::None;
  }
  for width in [
    &mut box_data.border_top_width,
    &mut box_data.border_right_width,
    &mut box_data.border_bottom_width,
    &mut box_data.border_left_width,
  ] {
    *width = LineWidth::Length(Length::zero());
  }

  let is_radio = matches!(control.part, ControlPart::Radio { .. });
  let surround = context.style_mut().surround_data_mut();

  for radius in [
    &mut surround.border_top_left_radius,
    &mut surround.border_top_right_radius,
    &mut surround.border_bottom_right_radius,
    &mut surround.border_bottom_left_radius,
  ] {
    *radius = SpacePair::from_single(if is_radio {
      Length::Percentage(50.0)
    } else {
      Length::zero()
    });
  }
}

fn default_summary() -> Node {
  Node::text(DEFAULT_SUMMARY).with_tag_name("summary")
}

/// Gives `select` the inner box a drop-down box draws: the label of the option it has selected,
/// over the text of every option to take the widest one's width, with Blink's arrow after them.
fn render_drop_down(select: &mut Node, in_disabled_fieldset: bool) {
  let disabled = in_disabled_fieldset || has_attribute(select, "disabled");
  let display_size = select_display_size(select);

  SELECT.push_to(select);
  if disabled {
    DISABLED_SELECT.push_to(select);
  }

  // The select's list of options in tree order, each with whether an `<optgroup>` holds it and
  // whether that group is disabled.
  let mut options: Vec<(&Node, bool, bool)> = Vec::new();

  for child in children(select) {
    if child.is_element(HtmlTag::Optgroup) {
      let group_disabled = has_attribute(child, "disabled");

      options.extend(
        children(child)
          .iter()
          .filter(|option| option.is_element(HtmlTag::Option))
          .map(|option| (option, true, group_disabled)),
      );
    } else if child.is_element(HtmlTag::Option) {
      options.push((child, false, false));
    }
  }

  let shown = selected_option(
    &options,
    display_size,
    |(option, ..)| has_attribute(option, "selected"),
    |(option, _, group_disabled)| group_disabled || has_attribute(option, "disabled"),
  );
  // An empty label still keeps a line, as Blink's `MenuListIntrinsicBlockSize` takes the font's
  // height whatever the box shows.
  let label = shown
    .map(|(option, ..)| display_label(option))
    .filter(|label| !label.is_empty())
    .unwrap_or_else(|| "\u{200B}".to_owned());
  let mut inner = vec![preset(Node::text(label), &LABEL)];

  // Blink's `TextIndentedToRespectGroupLabel`: an option in a group widens the box by four spaces.
  inner.extend(options.iter().map(|&(option, grouped, _)| {
    let indent = if grouped { "    " } else { "" };

    preset(
      Node::text(format!("{indent}{}", display_label(option))),
      &WIDTH_PROBE,
    )
  }));
  inner.push(preset(Node::container([]), &ARROW));

  let inner = preset(Node::container(inner), &INNER);

  match &mut select.kind {
    NodeKind::Container { children } => children.push(inner),
    kind => {
      *kind = NodeKind::Container {
        children: vec![inner],
      }
    }
  }
}

/// Blink's `HTMLOptionElement::DisplayLabel`: an option's `label` when it is not empty, else its
/// text with HTML white space stripped from the ends and collapsed inside.
fn display_label(option: &Node) -> String {
  if let Some(label) = option.attribute("label").filter(|label| !label.is_empty()) {
    return label.to_owned();
  }

  text_content(option)
    .split([' ', '\t', '\n', '\x0C', '\r'])
    .filter(|word| !word.is_empty())
    .collect::<Vec<_>>()
    .join(" ")
}

fn preset(mut node: Node, preset: &Preset) -> Node {
  preset.push_to(&mut node);
  node
}

/// Blink's `MenuListInnerElement::AdjustStyle` for a drop-down box's `inner` box: the select's
/// `text-overflow`, and with `line-height: normal` its primary font's height, without the line gap
/// `normal` adds elsewhere.
/// <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/html/forms/menu_list_inner_element.cc>
pub(crate) fn adjust_menu_list_inner(inner: &mut BoxStyle, select: &ResolvedStyle) {
  inner.style_mut().misc4_data_mut().text_overflow = select.style.misc4_data.text_overflow.clone();

  if inner.style.inherited_data.line_height != LineHeight::Normal {
    return;
  }

  let Some(metrics) = inner.primary_font_metrics(&inner.style, inner.font_size()) else {
    return;
  };
  let height = metrics.font_height();
  let height = inner
    .cascade_sizing()
    .to_css((height.ascent + height.descent).to_float());

  inner.style_mut().inherited_data_mut().line_height = LineHeight::Length(Length::Px(height));
}

fn children(node: &Node) -> &[Node] {
  match &node.kind {
    NodeKind::Container { children } => children,
    NodeKind::Text(_) | NodeKind::Image(_) => &[],
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_select_under_an_option_is_not_set_up() {
    let option = |child| Node::container([child]).with_tag_name("option");
    let select = |child| Node::container([option(child)]).with_tag_name("select");
    let mut root = select(select(Node::text("deep")));

    render_widgets(&mut root);

    let nested = &children(&children(&root)[0])[0];
    assert_eq!(children(&root).len(), 2);
    assert_eq!(children(nested).len(), 1);
  }
}
