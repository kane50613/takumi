//! The `href` of an embedded image: a `data:` URL, or one waiting on its PNG data to deflate.

use std::rc::Rc;

use takumi_core::resources::{deflate::Deflating, image::to_data_url, image_buffer::ImageBuffer};

use crate::SvgDocument;

/// The `href` of an `<image>`: a `data:` URL, or the index of one whose PNG data still deflates.
#[derive(Clone)]
pub(crate) enum Href {
  Ready(Rc<str>),
  Deflating(usize),
}

impl Href {
  /// The bytes the URL takes, or none while it deflates.
  pub(crate) fn known_len(&self) -> usize {
    match self {
      Self::Ready(url) => url.len(),
      Self::Deflating(_) => 0,
    }
  }
}

/// `buffer` as a PNG `data:` URL, once its data deflates.
pub(crate) fn png_data_url(buffer: &ImageBuffer) -> Option<Deflating<String>> {
  buffer
    .encode_png_deflating()
    .map(|png| png.map(|png| to_data_url("image/png", &png)))
}

impl SvgDocument {
  /// The `href` of `url`, which the document holds until it deflates when it still has to.
  pub(crate) fn href(&mut self, url: Deflating<String>) -> Href {
    match url.try_ready() {
      Ok(url) => Href::Ready(url.into()),
      Err(url) => {
        self.deflating.push(url);
        Href::Deflating(self.deflating.len() - 1)
      }
    }
  }

  /// Writes an `href` attribute holding `href`, or marks where its URL goes once it deflates.
  pub(crate) fn attr_href(&mut self, href: &Href) {
    match href {
      Href::Ready(url) => self.attr_escaped("href", url),
      Href::Deflating(index) => {
        self.open_attr("href");
        self.holes.push((self.out.len(), *index));
        self.out.push('"');
      }
    }
  }
}

/// `svg` with the URL `urls` holds at each hole's index written at the hole's offset, the offsets
/// in order.
pub(crate) fn fill_holes(svg: &str, holes: &[(usize, usize)], urls: &[String]) -> String {
  let mut filled = String::with_capacity(
    svg.len()
      + holes
        .iter()
        .filter_map(|&(_, index)| urls.get(index))
        .map(String::len)
        .sum::<usize>(),
  );
  let mut written = 0;

  for &(offset, index) in holes {
    filled.push_str(&svg[written..offset]);
    if let Some(url) = urls.get(index) {
      filled.push_str(url);
    }
    written = offset;
  }
  filled.push_str(&svg[written..]);
  filled
}

#[cfg(test)]
mod tests {
  use super::fill_holes;

  #[test]
  fn urls_fill_their_holes_in_order() {
    let svg = r#"<image href=""/><image href=""/><image href=""/>"#;
    let urls = ["data:a".to_owned(), "data:b".to_owned()];

    assert_eq!(
      fill_holes(svg, &[(13, 1), (29, 0), (45, 1)], &urls),
      r#"<image href="data:b"/><image href="data:a"/><image href="data:b"/>"#
    );
  }
}
