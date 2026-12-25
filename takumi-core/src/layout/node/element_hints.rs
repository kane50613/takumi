//! The style an element's `hidden`, `open`, and `type` attributes map to: Blink's
//! `HTMLElement::CollectStyleForPresentationAttribute`
//! (`third_party/blink/renderer/core/html/html_element.cc`) and those of the list elements beside
//! it. The `dialog:not([open])` rule of `html.css` joins the preset.

use std::sync::Arc;

use cssparser::match_ignore_ascii_case;

use crate::{
  layout::node::{Node, tag::HtmlTag},
  style::{Display, ListStyleType, Style, StyleDeclaration},
};

impl Node {
  /// Pushes `html.css`'s `dialog:not([open])` into the element's preset, where `revert` lands on
  /// it. Without presets the element keeps its bare style.
  pub(super) fn push_closed_dialog_preset(&self, preset: &mut Option<Arc<Style>>) {
    let Some(preset) = preset
      .as_mut()
      .filter(|_| self.is_element(HtmlTag::Dialog) && self.attribute("open").is_none())
    else {
      return;
    };

    Arc::make_mut(preset).push(StyleDeclaration::display(Display::None), false);
  }

  /// Pushes the element's `hidden` and `type` attributes into its presentation attributes'
  /// style.
  pub(super) fn push_element_presentation(&self, presentation: &mut Option<Box<Style>>) {
    let Some(tag) = self.tag_name() else {
      return;
    };
    let mut push = |declaration| {
      presentation
        .get_or_insert_default()
        .push(declaration, false);
    };

    if self.is_hidden(tag) {
      push(StyleDeclaration::display(Display::None));
    }
    if let Some(list_style) = self
      .attribute("type")
      .and_then(|value| list_type(tag, value))
    {
      push(StyleDeclaration::list_style_type(list_style));
    }
  }

  fn is_hidden(&self, tag: &str) -> bool {
    // `hidden` is an attribute of HTML elements alone, and `until-found` keeps the box.
    !tag.eq_ignore_ascii_case("svg")
      && self
        .attribute("hidden")
        .is_some_and(|value| !value.eq_ignore_ascii_case("until-found"))
  }
}

/// The marker a list element of `tag` draws for a `type` of `value`: an `<ol>` takes the numbered
/// ones, a `<ul>` the named ones, and an `<li>` both.
fn list_type(tag: &str, value: &str) -> Option<ListStyleType> {
  let (numbered, named) = match_ignore_ascii_case! { tag,
    "ol" => (true, false),
    "ul" => (false, true),
    "li" => (true, true),
    _ => return None,
  };

  match value {
    "1" if numbered => return Some(ListStyleType::Decimal),
    "a" if numbered => return Some(ListStyleType::LowerAlpha),
    "A" if numbered => return Some(ListStyleType::UpperAlpha),
    "i" if numbered => return Some(ListStyleType::LowerRoman),
    "I" if numbered => return Some(ListStyleType::UpperRoman),
    _ if !named => return None,
    _ => {}
  }

  match_ignore_ascii_case! { value,
    "disc" => Some(ListStyleType::Disc),
    "circle" => Some(ListStyleType::Circle),
    "square" => Some(ListStyleType::Square),
    "none" => Some(ListStyleType::None),
    _ => None,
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
  fn hidden_elements_and_closed_dialogs_take_no_box() {
    let hidden = [StyleDeclaration::display(Display::None)];

    for html in [
      "<p hidden>a</p>",
      "<p hidden=hidden>a</p>",
      "<dialog open hidden>a</dialog>",
    ] {
      assert_eq!(presentation(html), hidden, "{html}");
    }
    for html in [
      "<p>a</p>",
      "<p hidden=until-found>a</p>",
      "<dialog>a</dialog>",
      "<dialog open>a</dialog>",
      "<svg hidden></svg>",
    ] {
      assert_eq!(presentation(html), [], "{html}");
    }
  }

  #[test]
  fn a_list_takes_the_marker_types_of_its_element() {
    for (html, expected) in [
      ("<ol type=a></ol>", Some(ListStyleType::LowerAlpha)),
      ("<ol type=A></ol>", Some(ListStyleType::UpperAlpha)),
      ("<ol type=i></ol>", Some(ListStyleType::LowerRoman)),
      ("<li type=I>a</li>", Some(ListStyleType::UpperRoman)),
      ("<li type=Circle>a</li>", Some(ListStyleType::Circle)),
      ("<ul type=SQUARE></ul>", Some(ListStyleType::Square)),
      ("<ul type=none></ul>", Some(ListStyleType::None)),
      ("<ol type=square></ol>", None),
      ("<ul type=a></ul>", None),
      ("<div type=a></div>", None),
    ] {
      let expected: Vec<_> = expected
        .map(StyleDeclaration::list_style_type)
        .into_iter()
        .collect();

      assert_eq!(presentation(html), expected, "{html}");
    }
  }
}
