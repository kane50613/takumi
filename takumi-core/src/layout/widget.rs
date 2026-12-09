//! HTML's rendering of the widgets a static frame shows: a `<details>` as its summary, with the
//! rest of its content when it is open, and a drop-down `<select>` as the option it has selected.
//! <https://html.spec.whatwg.org/multipage/rendering.html#widgets>
//!
//! Blink draws both from a shadow tree and its theme. takumi has neither, so it sets up the same
//! boxes on the node tree before the cascade, as presets the author's styles still override, and
//! the render tree leaves out what a closed `<details>` hides, and a drop-down box's options,
//! whatever the author's styles say.
//! Building them as ordinary boxes keeps them in reach of both the HTML and the JSX entry points,
//! and of every renderer, without a painter of its own.

use std::{
  mem::replace,
  sync::{Arc, OnceLock},
};

use crate::{
  context::RenderContext,
  form_control::{
    has_attribute, is_drop_down_select, is_element, select_display_size, selected_option,
    text_content,
  },
  layout::node::{Node, NodeKind},
  layout_unit::LayoutUnit,
  style::{Length, LineHeight, Style, StyleDeclarationBlock},
};

/// A preset parsed once from `html.css`-style declarations.
struct Preset {
  css: &'static str,
  style: OnceLock<Arc<Style>>,
}

impl Preset {
  const fn new(css: &'static str) -> Self {
    Self {
      css,
      style: OnceLock::new(),
    }
  }

  /// Adds the preset's declarations after those `node` already has, so they win over them.
  fn push_to(&self, node: &mut Node) {
    let style = self
      .style
      .get_or_init(|| Arc::new(Style::from(StyleDeclarationBlock::parse_loosy(self.css))));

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
/// takes them.
static SELECT: Preset = Preset::new(
  "margin:0;font-style:normal;font-variant:normal;font-weight:normal;font-stretch:normal;font-size:13.333333px;font-family:system-ui;color:#000;letter-spacing:0;word-spacing:0;line-height:normal;text-transform:none;text-indent:0;text-shadow:none;text-align:start;display:inline-block;box-sizing:border-box;white-space:pre;background-color:#fff;border:1px solid #767676;border-radius:0",
);
/// `LayoutThemeDefault`'s inline padding around a drop-down box's label: 4px at the start, and 1px
/// and the 15px arrow at the end, which [`INNER`] lays out.
pub(crate) const MENU_LIST_INLINE_PADDING: f32 = 20.0;
/// `LayoutThemeDefault`'s block padding around a drop-down box's label: 1px at the top and bottom.
pub(crate) const MENU_LIST_BLOCK_PADDING: f32 = 2.0;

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
  "display:grid;grid-template-columns:minmax(0,1fr) 15px;column-gap:1px;align-items:center;padding:1px 0 1px 4px",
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

/// Sets up the widgets under `root` as HTML renders them, before the cascade reads its tree.
pub(crate) fn render_widgets(root: &mut Node) {
  let mut stack = vec![(root, false)];

  while let Some((node, in_disabled_fieldset)) = stack.pop() {
    if is_element(node, "details") {
      render_details(node);
    } else if is_drop_down_select(node) {
      render_drop_down(node, in_disabled_fieldset);
    }

    let disables = is_element(node, "fieldset") && has_attribute(node, "disabled");
    let first_legend = children(node)
      .iter()
      .position(|child| is_element(child, "legend"));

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
pub(crate) fn shown_child(node: &Node, children: &[Node]) -> Option<usize> {
  if is_drop_down_select(node) {
    return children.len().checked_sub(1);
  }

  if !is_element(node, "details") || has_attribute(node, "open") {
    return None;
  }

  children
    .iter()
    .position(|child| is_element(child, "summary"))
}

/// Marks the first `<summary>` of `details` with its disclosure triangle, giving it the default
/// one when it has none.
fn render_details(details: &mut Node) {
  let open = has_attribute(details, "open");
  // A `<details>` holding only text is a text node, whose text becomes its content beside the
  // summary.
  let content = match replace(
    &mut details.kind,
    NodeKind::Container {
      children: Vec::new(),
    },
  ) {
    NodeKind::Container { children } => children,
    NodeKind::Text(text) => vec![Node::text(text.text)],
    NodeKind::Image(image) => vec![Node::image(image)],
  };

  details.kind = NodeKind::Container { children: content };

  let NodeKind::Container { children } = &mut details.kind else {
    return;
  };
  let index = match children
    .iter()
    .position(|child| is_element(child, "summary"))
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
    if is_element(child, "optgroup") {
      let group_disabled = has_attribute(child, "disabled");

      options.extend(
        children(child)
          .iter()
          .filter(|option| is_element(option, "option"))
          .map(|option| (option, true, group_disabled)),
      );
    } else if is_element(child, "option") {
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

/// Blink's `MenuListIntrinsicBlockSize`: a drop-down box's content block size, its primary font's
/// height and the theme's block padding, whatever it holds.
pub(crate) fn menu_list_block_size(select: &RenderContext) -> LayoutUnit {
  let height = select
    .primary_font_metrics(&select.style, select.sizing.font_size)
    .map_or(LayoutUnit::ZERO, |metrics| {
      let height = metrics.font_height();

      height.ascent + height.descent
    });

  height + LayoutUnit::from_float(MENU_LIST_BLOCK_PADDING)
}

/// Blink's `MenuListInnerElement`: a line of a drop-down box's inner box with `line-height: normal`
/// lines up at its primary font's height, without the line gap `normal` adds elsewhere.
/// <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/html/forms/menu_list_inner_element.cc>
pub(crate) fn fit_menu_list_line_height(line: &mut RenderContext) {
  if line.style.inherited_data.line_height != LineHeight::Normal {
    return;
  }

  let Some(metrics) = line.primary_font_metrics(&line.style, line.sizing.font_size) else {
    return;
  };
  let height = metrics.font_height();

  line.style_mut().inherited_data_mut().line_height =
    LineHeight::Length(Length::Px((height.ascent + height.descent).to_float()));
}

fn children(node: &Node) -> &[Node] {
  match &node.kind {
    NodeKind::Container { children } => children,
    NodeKind::Text(_) | NodeKind::Image(_) => &[],
  }
}
