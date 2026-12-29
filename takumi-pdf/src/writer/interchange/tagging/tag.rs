use std::num::{NonZeroU16, NonZeroU32};

use pdf_writer::types::{
  ListNumbering as PdfListNumbering, TableHeaderScope as PdfTableHeaderScope,
};
use smallvec::SmallVec;

use crate::writer::surface::Location;

/// The semantics of a [`TagGroup`](super::TagGroup), with the attributes its kind takes.
#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
  pub(crate) location: Option<Location>,
  pub(crate) kind: TagKind,
  pub(crate) id: Option<TagId>,
  pub(crate) alt_text: Option<String>,
  pub(crate) title: Option<String>,
  pub(crate) numbering: Option<ListNumbering>,
  pub(crate) scope: Option<TableHeaderScope>,
  pub(crate) row_span: Option<NonZeroU32>,
  pub(crate) col_span: Option<NonZeroU32>,
}

impl Tag {
  pub const ARTICLE: Self = Self::plain(TagKind::Article);
  pub const SECTION: Self = Self::plain(TagKind::Section);
  pub const BLOCK_QUOTE: Self = Self::plain(TagKind::BlockQuote);
  pub const CAPTION: Self = Self::plain(TagKind::Caption);
  pub const P: Self = Self::plain(TagKind::P);
  pub const LI: Self = Self::plain(TagKind::LI);
  pub const LBL: Self = Self::plain(TagKind::Lbl);
  pub const L_BODY: Self = Self::plain(TagKind::LBody);
  pub const TABLE: Self = Self::plain(TagKind::Table);
  pub const TR: Self = Self::plain(TagKind::TR);
  pub const T_HEAD: Self = Self::plain(TagKind::THead);
  pub const T_BODY: Self = Self::plain(TagKind::TBody);
  pub const T_FOOT: Self = Self::plain(TagKind::TFoot);
  pub const CODE: Self = Self::plain(TagKind::Code);
  pub const LINK: Self = Self::plain(TagKind::Link);
  pub const STRONG: Self = Self::plain(TagKind::Strong);
  pub const EM: Self = Self::plain(TagKind::Em);

  const fn plain(kind: TagKind) -> Self {
    Self {
      location: None,
      kind,
      id: None,
      alt_text: None,
      title: None,
      numbering: None,
      scope: None,
      row_span: None,
      col_span: None,
    }
  }

  pub fn heading(level: NonZeroU16, title: Option<String>) -> Self {
    Self {
      title,
      ..Self::plain(TagKind::Hn { level })
    }
  }

  pub fn list(numbering: ListNumbering) -> Self {
    Self {
      numbering: Some(numbering),
      ..Self::plain(TagKind::L)
    }
  }

  pub fn table_header(
    scope: TableHeaderScope,
    row_span: Option<NonZeroU32>,
    col_span: Option<NonZeroU32>,
  ) -> Self {
    Self {
      scope: Some(scope),
      row_span,
      col_span,
      ..Self::plain(TagKind::TH)
    }
  }

  pub fn table_data(row_span: Option<NonZeroU32>, col_span: Option<NonZeroU32>) -> Self {
    Self {
      row_span,
      col_span,
      ..Self::plain(TagKind::TD)
    }
  }

  pub fn figure(alt_text: Option<String>) -> Self {
    Self {
      alt_text,
      ..Self::plain(TagKind::Figure)
    }
  }

  pub(crate) fn is_list_item(&self) -> bool {
    matches!(self.kind, TagKind::LI)
  }

  pub(crate) fn is_link(&self) -> bool {
    matches!(self.kind, TagKind::Link)
  }

  pub(crate) fn is_list(&self) -> bool {
    matches!(self.kind, TagKind::L)
  }

  pub(crate) fn is_figure(&self) -> bool {
    matches!(self.kind, TagKind::Figure)
  }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TagKind {
  Article,
  Section,
  BlockQuote,
  Caption,
  P,
  Hn { level: NonZeroU16 },
  L,
  LI,
  Lbl,
  LBody,
  Table,
  TR,
  TH,
  TD,
  THead,
  TBody,
  TFoot,
  Code,
  Link,
  Figure,
  Strong,
  Em,
}

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct TagId(pub(crate) SmallVec<[u8; 16]>);

impl<I: IntoIterator<Item = u8>> From<I> for TagId {
  fn from(value: I) -> Self {
    Self(std::iter::once(b'U').chain(value).collect())
  }
}

impl TagId {
  pub fn as_bytes(&self) -> &[u8] {
    self.0.as_slice()
  }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum ListNumbering {
  None,
  Disc,
  Circle,
  Square,
  Decimal,
  LowerRoman,
  UpperRoman,
  LowerAlpha,
  UpperAlpha,
}

impl ListNumbering {
  pub(crate) fn to_pdf(self) -> PdfListNumbering {
    match self {
      Self::None => PdfListNumbering::None,
      Self::Disc => PdfListNumbering::Disc,
      Self::Circle => PdfListNumbering::Circle,
      Self::Square => PdfListNumbering::Square,
      Self::Decimal => PdfListNumbering::Decimal,
      Self::LowerRoman => PdfListNumbering::LowerRoman,
      Self::UpperRoman => PdfListNumbering::UpperRoman,
      Self::LowerAlpha => PdfListNumbering::LowerAlpha,
      Self::UpperAlpha => PdfListNumbering::UpperAlpha,
    }
  }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum TableHeaderScope {
  Row,
  Column,
}

impl TableHeaderScope {
  pub(crate) fn to_pdf(self) -> PdfTableHeaderScope {
    match self {
      Self::Row => PdfTableHeaderScope::Row,
      Self::Column => PdfTableHeaderScope::Column,
    }
  }
}
