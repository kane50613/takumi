//! Encoded raster bytes go into the PDF as they came in, decoded by the
//! vendored writer or, for a JPEG, not decoded at all.

use std::sync::Arc;

use crate::writer::{Data, image::Image as PdfImage};

#[cfg(feature = "svg")]
pub(crate) fn embedded_image(bytes: &[u8]) -> Option<PdfImage> {
  let embed = image_decoder(bytes)?;

  embed(bytes.to_vec().into(), false).ok()
}

pub(crate) fn embedded_image_shared(bytes: Arc<[u8]>) -> Option<PdfImage> {
  let embed = image_decoder(&bytes)?;

  embed(Data::from(bytes), false).ok()
}

type ImageDecoder = fn(Data, bool) -> Result<PdfImage, String>;

fn image_decoder(bytes: &[u8]) -> Option<ImageDecoder> {
  match bytes {
    [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, ..] => Some(PdfImage::from_png),
    [0xFF, 0xD8, 0xFF, ..] => Some(PdfImage::from_jpeg),
    _ if is_webp(bytes) => Some(PdfImage::from_webp),
    _ => None,
  }
}

fn is_webp(bytes: &[u8]) -> bool {
  bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP"
}
