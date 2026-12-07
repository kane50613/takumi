//! Encoded raster bytes go into the PDF as they came in, decoded by the
//! vendored writer or, for a JPEG, not decoded at all.

use takumi_core::resources::image::sniff_mime;

use crate::writer::image::Image as PdfImage;

pub(crate) fn embedded_image(bytes: &[u8]) -> Option<PdfImage> {
  let embed = match sniff_mime(bytes) {
    "image/png" => PdfImage::from_png,
    "image/jpeg" => PdfImage::from_jpeg,
    "image/webp" => PdfImage::from_webp,
    _ => return None,
  };

  embed(bytes.to_vec().into(), false).ok()
}
