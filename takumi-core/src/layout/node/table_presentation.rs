//! The style a table's attributes map to: Blink's `CollectStyleForPresentationAttribute` of
//! `HTMLTableElement`, `HTMLTablePartElement`, `HTMLTableCellElement`, and `HTMLTableColElement`,
//! and the style `HTMLTableElement::AdditionalCellStyle` gives the cells of a table
//! (`third_party/blink/renderer/core/html/html_table_element.cc` and its neighbors).
//! <https://html.spec.whatwg.org/multipage/rendering.html#tables-2>

use std::rc::Rc;

use cssparser::match_ignore_ascii_case;

use crate::{
  layout::{
    node::{
      Node,
      html_color::parse_legacy_color,
      html_dimension::parse_dimension_value,
      html_integer::{parse_integer, parse_non_negative_integer},
      tag::HtmlTag,
    },
    table::TABLE_CELL_TAGS,
  },
  style::{
    BorderSpacing, BorderStyle, ColorInput, Float, FromCssStr, Length, LineWidth, SpacePair, Style,
    StyleDeclaration, TextAlign, TextWrapMode, VerticalAlign, VerticalAlignKeyword,
    WhiteSpaceCollapse,
  },
};

impl Node {
  /// Pushes the attributes of a table, row group, row, column, or cell into its presentation
  /// attributes' style.
  pub(super) fn push_table_presentation(&self, presentation: &mut Option<Box<Style>>) {
    let Some(tag) = self.html_tag() else {
      return;
    };

    if tag == HtmlTag::Table {
      self.push_table_element_presentation(presentation);
      return;
    }

    let is_cell = TABLE_CELL_TAGS.contains(&tag);
    let is_column = matches!(tag, HtmlTag::Col | HtmlTag::Colgroup);
    let is_part = is_cell
      || is_column
      || matches!(
        tag,
        HtmlTag::Tr | HtmlTag::Thead | HtmlTag::Tbody | HtmlTag::Tfoot
      );

    if !is_part {
      return;
    }

    let mut push = |declaration| {
      presentation
        .get_or_insert_default()
        .push(declaration, false);
    };

    if let Some(color) = self.attribute("bgcolor").and_then(parse_legacy_color) {
      push(StyleDeclaration::background_color(ColorInput::from(color)));
    }
    if let Some(align) = self.attribute("valign").and_then(vertical_align) {
      push(StyleDeclaration::vertical_align(align));
    }
    if let Some(align) = self.attribute("align").and_then(part_text_align) {
      push(StyleDeclaration::text_align(align));
    }
    if is_cell && self.attribute("nowrap").is_some() {
      push(StyleDeclaration::white_space_collapse(
        WhiteSpaceCollapse::Collapse,
      ));
      push(StyleDeclaration::text_wrap_mode(TextWrapMode::NoWrap));
    }
    // A cell ignores a zero size.
    if let Some(height) = self.dimension("height")
      && !(is_cell && height.is_zero())
    {
      push(StyleDeclaration::height(height));
    }
    if (is_cell || is_column)
      && let Some(width) = self.dimension("width")
      && !(is_cell && width.is_zero())
    {
      push(StyleDeclaration::width(width));
    }
  }

  fn push_table_element_presentation(&self, presentation: &mut Option<Box<Style>>) {
    let mut push = |declaration| {
      presentation
        .get_or_insert_default()
        .push(declaration, false);
    };

    if let Some(width) = self.dimension("width").filter(|width| !width.is_zero()) {
      push(StyleDeclaration::width(width));
    }
    if let Some(height) = self.dimension("height") {
      push(StyleDeclaration::height(height));
    }
    if let Some(color) = self.attribute("bgcolor").and_then(parse_legacy_color) {
      push(StyleDeclaration::background_color(ColorInput::from(color)));
    }
    if let Some(align) = self
      .attribute("valign")
      .and_then(|value| VerticalAlign::from_css_str(value).ok())
    {
      push(StyleDeclaration::vertical_align(align));
    }
    if let Some(spacing) = self
      .dimension("cellspacing")
      .filter(|spacing| !matches!(spacing, Length::Percentage(_)))
    {
      push(StyleDeclaration::border_spacing(BorderSpacing(
        SpacePair::from_single(spacing),
      )));
    }
    if let Some(align) = self.attribute("align") {
      if align.eq_ignore_ascii_case("center") {
        push(StyleDeclaration::margin_left(Length::Auto));
        push(StyleDeclaration::margin_right(Length::Auto));
      } else if let Ok(float) = Float::from_css_str(align) {
        push(StyleDeclaration::float(float));
      }
    }
    if let Some(width) = self.table_border() {
      let width_value = LineWidth::Length(Length::Px(width as f32));

      for declaration in [
        StyleDeclaration::border_top_width,
        StyleDeclaration::border_right_width,
        StyleDeclaration::border_bottom_width,
        StyleDeclaration::border_left_width,
      ] {
        push(declaration(width_value.clone()));
      }
      if width > 0 {
        push_border_styles(&mut push, BorderStyle::Outset);
      }
    }
  }

  /// Blink's `AdditionalCellStyle`: what a `<table>`'s `cellpadding` and `border` give each of its
  /// cells.
  pub(crate) fn table_cell_style(&self) -> Option<Rc<Style>> {
    let mut style = Style::default();
    let mut push = |declaration| style.push(declaration, false);

    if self.table_border().is_some_and(|width| width > 0) {
      let width = LineWidth::Length(Length::Px(1.0));

      for declaration in [
        StyleDeclaration::border_top_width,
        StyleDeclaration::border_right_width,
        StyleDeclaration::border_bottom_width,
        StyleDeclaration::border_left_width,
      ] {
        push(declaration(width.clone()));
      }
      push_border_styles(&mut push, BorderStyle::Inset);
    }
    if let Some(value) = self
      .attribute("cellpadding")
      .filter(|value| !value.is_empty())
    {
      let padding = parse_integer(value)
        .unwrap_or(0)
        .clamp(0, i32::from(u16::MAX));
      let padding = Length::Px(padding as f32);

      for declaration in [
        StyleDeclaration::padding_top,
        StyleDeclaration::padding_right,
        StyleDeclaration::padding_bottom,
        StyleDeclaration::padding_left,
      ] {
        push(declaration(padding.clone()));
      }
    }

    (!style.declarations.is_empty()).then(|| Rc::new(style))
  }

  /// Blink's `ParseBorderWidthAttribute` of a `<table>`, where a `border` that is no number is 1px
  /// wide.
  fn table_border(&self) -> Option<u32> {
    self
      .attribute("border")
      .map(|value| parse_non_negative_integer(value).unwrap_or(1))
  }

  fn dimension(&self, name: &str) -> Option<Length> {
    self.attribute(name).and_then(parse_dimension_value)
  }
}

fn push_border_styles(push: &mut impl FnMut(StyleDeclaration), style: BorderStyle) {
  for declaration in [
    StyleDeclaration::border_top_style,
    StyleDeclaration::border_right_style,
    StyleDeclaration::border_bottom_style,
    StyleDeclaration::border_left_style,
  ] {
    push(declaration(style));
  }
}

/// The `vertical-align` a `valign` on a part of a table names.
fn vertical_align(value: &str) -> Option<VerticalAlign> {
  let keyword = match_ignore_ascii_case! { value,
    "top" => VerticalAlignKeyword::Top,
    "middle" => VerticalAlignKeyword::Middle,
    "bottom" => VerticalAlignKeyword::Bottom,
    "baseline" => VerticalAlignKeyword::Baseline,
    _ => return VerticalAlign::from_css_str(value).ok(),
  };

  Some(VerticalAlign::Keyword(keyword))
}

/// The `text-align` an `align` on a part of a table names, which also places its block children.
fn part_text_align(value: &str) -> Option<TextAlign> {
  match_ignore_ascii_case! { value,
    "middle" | "center" => Some(TextAlign::WebkitCenter),
    "absmiddle" => Some(TextAlign::Center),
    "left" => Some(TextAlign::WebkitLeft),
    "right" => Some(TextAlign::WebkitRight),
    _ => TextAlign::from_css_str(value).ok(),
  }
}

#[cfg(all(test, feature = "html"))]
mod tests {
  use super::*;
  use crate::html::{FromHtmlOptions, from_html};

  fn presentation(html: &str) -> Vec<StyleDeclaration> {
    from_html(html, FromHtmlOptions::default())
      .unwrap()
      .take_style_layers()
      .presentation
      .map(|style| style.declarations.iter().cloned().collect())
      .unwrap_or_default()
  }

  #[test]
  fn a_table_part_takes_its_alignment_and_size_attributes() {
    assert_eq!(
      presentation("<tr align=Center valign=BOTTOM height=0 width=5></tr>"),
      [
        StyleDeclaration::vertical_align(VerticalAlign::Keyword(VerticalAlignKeyword::Bottom)),
        StyleDeclaration::text_align(TextAlign::WebkitCenter),
        StyleDeclaration::height(Length::Px(0.0)),
      ]
    );
    assert_eq!(presentation("<td width=0 height=0 border=1></td>"), []);
    assert_eq!(presentation("<div align=right bgcolor=red></div>"), []);
  }
}
