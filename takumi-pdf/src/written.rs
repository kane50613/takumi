//! A rendered PDF, which a build without `zlib` finishes once its host deflates each round of data.

use takumi_core::resources::deflate::{Deflate, Deflating};

use crate::{PdfError, writer::chunk_container::Assembly};

/// A PDF, or the data its host deflates before it finishes.
pub enum Written {
  /// The PDF's bytes.
  Pdf(Vec<u8>),
  /// A round of data to deflate: the document's streams, then the cross-reference stream their
  /// lengths lay out.
  Deflating(DeflatingPdf),
}

/// A PDF waiting on its host to deflate a round of data.
pub struct DeflatingPdf(Round);

enum Round {
  Streams(Deflating<Assembly>),
  Xref(Deflating<Vec<u8>>),
}

impl Written {
  /// The PDF the document's `streams` assemble into, or the first round it waits on.
  pub(crate) fn from_streams(streams: Deflating<Assembly>) -> Result<Self, PdfError> {
    Self::advance(Round::Streams(streams))
  }

  /// The PDF `round` and the rounds after it finish, as far as they need nothing deflated.
  fn advance(round: Round) -> Result<Self, PdfError> {
    match round {
      Round::Streams(streams) => match streams.try_ready() {
        Ok(assembly) => Self::advance(Round::Xref(assembly.finish().map_err(PdfError::Writer)?)),
        Err(streams) => Ok(Self::Deflating(DeflatingPdf(Round::Streams(streams)))),
      },
      Round::Xref(xref) => Ok(match xref.try_ready() {
        Ok(pdf) => Self::Pdf(pdf),
        Err(xref) => Self::Deflating(DeflatingPdf(Round::Xref(xref))),
      }),
    }
  }

  /// The PDF, which a build with `zlib` writes with every round deflated.
  #[cfg(feature = "zlib")]
  pub(crate) fn into_pdf(self) -> Result<Vec<u8>, PdfError> {
    match self {
      Self::Pdf(pdf) => Ok(pdf),
      Self::Deflating(pdf) => pdf.finish(Vec::new())?.into_pdf(),
    }
  }
}

impl DeflatingPdf {
  /// The data this round deflates, which it no longer holds.
  pub fn take_needs(&mut self) -> Vec<Deflate> {
    match &mut self.0 {
      Round::Streams(streams) => streams.take_needs(),
      Round::Xref(xref) => xref.take_needs(),
    }
  }

  /// The PDF, or its next round, from a zlib stream of each data this round gave, in order.
  pub fn finish(self, streams: Vec<Vec<u8>>) -> Result<Written, PdfError> {
    match self.0 {
      Round::Streams(deflating) => {
        let assembly = deflating.finish(streams).map_err(PdfError::Deflate)?;

        Written::advance(Round::Xref(assembly.finish().map_err(PdfError::Writer)?))
      }
      Round::Xref(xref) => Ok(Written::Pdf(
        xref.finish(streams).map_err(PdfError::Deflate)?,
      )),
    }
  }
}
