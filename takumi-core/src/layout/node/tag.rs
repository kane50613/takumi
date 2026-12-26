use cssparser::match_ignore_ascii_case;

use super::Name;

macro_rules! html_tags {
  ($($variant:ident => $name:literal,)*) => {
    /// An HTML element takumi gives behavior of its own, interned as Blink's generated
    /// `html_names` intern them.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum HtmlTag {
      $($variant,)*
    }

    impl HtmlTag {
      /// The element named `name`, which HTML compares ASCII case-insensitively.
      fn from_name(name: &str) -> Option<Self> {
        match_ignore_ascii_case! { name,
          $($name => Some(Self::$variant),)*
          _ => None,
        }
      }
    }
  };
}

html_tags! {
  A => "a",
  Address => "address",
  Article => "article",
  Aside => "aside",
  Audio => "audio",
  Bdi => "bdi",
  Bdo => "bdo",
  Blockquote => "blockquote",
  Body => "body",
  Br => "br",
  Button => "button",
  Canvas => "canvas",
  Caption => "caption",
  Center => "center",
  Col => "col",
  Colgroup => "colgroup",
  Dd => "dd",
  Details => "details",
  Dialog => "dialog",
  Dir => "dir",
  Div => "div",
  Dl => "dl",
  Dt => "dt",
  Embed => "embed",
  Fieldset => "fieldset",
  Figcaption => "figcaption",
  Figure => "figure",
  Footer => "footer",
  Form => "form",
  H1 => "h1",
  H2 => "h2",
  H3 => "h3",
  H4 => "h4",
  H5 => "h5",
  H6 => "h6",
  Header => "header",
  Hgroup => "hgroup",
  Hr => "hr",
  Html => "html",
  Iframe => "iframe",
  Img => "img",
  Input => "input",
  Legend => "legend",
  Li => "li",
  Main => "main",
  Menu => "menu",
  Meter => "meter",
  Nav => "nav",
  Object => "object",
  Ol => "ol",
  Optgroup => "optgroup",
  Option => "option",
  Output => "output",
  P => "p",
  Pre => "pre",
  Picture => "picture",
  Progress => "progress",
  Script => "script",
  Search => "search",
  Section => "section",
  Select => "select",
  Source => "source",
  Style => "style",
  Summary => "summary",
  Svg => "svg",
  Table => "table",
  Tbody => "tbody",
  Td => "td",
  Textarea => "textarea",
  Tfoot => "tfoot",
  Th => "th",
  Thead => "thead",
  Tr => "tr",
  Ul => "ul",
  Video => "video",
  Wbr => "wbr",
}

/// An element's tag name as written, with the [`HtmlTag`] it names when takumi knows it.
#[derive(Debug, Clone)]
pub(crate) struct Tag {
  name: Name,
  html: Option<HtmlTag>,
}

impl Tag {
  pub(crate) fn new(name: Name) -> Self {
    Self {
      html: HtmlTag::from_name(&name),
      name,
    }
  }

  pub(crate) fn name(&self) -> &str {
    &self.name
  }

  pub(crate) fn html(&self) -> Option<HtmlTag> {
    self.html
  }
}
