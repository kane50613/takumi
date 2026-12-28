//! Writes the cross-reference stream that ends a file from PDF 1.5 onwards.

use pdf_writer::{Filter, Pdf, Ref, XRefFilter};

use crate::writer::{object_stream::ObjectStreams, stream::deflate_encode};

/// Ends `pdf` with a cross-reference stream numbered `xref_ref`, the last object of the file.
///
/// Each row is stored as its difference from the row above, the PNG "up" predictor. Rows count up,
/// so most differences repeat.
pub(crate) fn finish_with_stream(
  pdf: Pdf,
  xref_ref: Ref,
  object_streams: Option<&ObjectStreams>,
) -> Vec<u8> {
  const FILTER: &[u8] = b"/FlateDecode";

  let row_count = xref_ref.get() as usize + 1;
  let xref_offset = pdf.len();
  let mut columns = 0;

  let mut file = pdf.finish_with_xref_stream_and_filter(xref_ref, |data| {
    let mut rows = data.to_vec();

    if let Some(object_streams) = object_streams {
      object_streams.patch_xref(&mut rows, row_count);
    }

    columns = rows.len() / row_count;

    (
      deflate_encode(&subtract_row_above(&rows, columns)),
      XRefFilter::Single(Filter::FlateDecode),
    )
  });

  // `pdf-writer` has no way to write the entry that names the predictor.
  if let Some(at) = file[xref_offset..]
    .windows(FILTER.len())
    .position(|window| window == FILTER)
  {
    let end = xref_offset + at + FILTER.len();
    let params = format!("/DecodeParms<</Predictor 12/Columns {columns}>>");

    file.splice(end..end, params.into_bytes());
  }

  file
}

/// `rows` with each byte less the one above it, and the PNG filter type in front of each row.
fn subtract_row_above(rows: &[u8], columns: usize) -> Vec<u8> {
  const UP: u8 = 2;

  let mut above = vec![0; columns];
  let mut out = Vec::with_capacity(rows.len() + rows.len() / columns);

  for row in rows.chunks_exact(columns) {
    out.push(UP);
    out.extend(
      row
        .iter()
        .zip(&above)
        .map(|(byte, above)| byte.wrapping_sub(*above)),
    );
    above.copy_from_slice(row);
  }

  out
}
