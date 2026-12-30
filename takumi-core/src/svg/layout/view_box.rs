//! How a `viewBox` fits a viewport, after Blink's `SVGFitToViewBox::ViewBoxToViewTransform` and
//! `SVGPreserveAspectRatio::ComputeTransform`.

use crate::{geometry::Size, resources::svg_size::ViewBox, style::Affine};

/// The `preserveAspectRatio` attribute.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PreserveAspectRatio {
  /// How much of the free space lies before the content on each axis, none to stretch it instead.
  align: Option<(f32, f32)>,
  /// `slice` fills the viewport and crops, where `meet` fits inside it.
  pub(super) slice: bool,
}

impl Default for PreserveAspectRatio {
  fn default() -> Self {
    Self {
      align: Some((0.5, 0.5)),
      slice: false,
    }
  }
}

impl PreserveAspectRatio {
  /// `none`, which stretches the view box over the viewport.
  pub(super) const NONE: Self = Self {
    align: None,
    slice: false,
  };

  /// `[defer] <align> [meet | slice]`.
  pub(super) fn parse(text: &str) -> Option<Self> {
    let mut words = text.split_ascii_whitespace().peekable();

    words.next_if_eq(&"defer");

    let align = match words.next()? {
      "none" => None,
      keyword => {
        let (x, y) = keyword.split_at_checked(4)?;
        let fraction = |side: &str| match side {
          "Min" => Some(0.0),
          "Mid" => Some(0.5),
          "Max" => Some(1.0),
          _ => None,
        };

        Some((
          fraction(x.strip_prefix('x')?)?,
          fraction(y.strip_prefix('Y')?)?,
        ))
      }
    };
    let slice = match words.next() {
      None | Some("meet") => false,
      Some("slice") => true,
      Some(_) => return None,
    };

    Some(Self { align, slice })
  }

  /// Whether the aspect ratio is not preserved.
  pub(super) fn stretches(self) -> bool {
    self.align.is_none()
  }

  /// `(x, y)` moved into the free `width` and `height` as far as the alignment says.
  pub(super) fn aligned_position(self, x: f32, y: f32, width: f32, height: f32) -> (f32, f32) {
    let (across, down) = self.align.unwrap_or_default();

    (x + width * across, y + height * down)
  }
}

impl ViewBox {
  /// The transform that fits the `viewBox` to a viewport of `size`.
  pub(super) fn to_transform(self, aspect: PreserveAspectRatio, size: Size<f32>) -> Affine {
    let mut a = size.width / self.width;
    let mut d = size.height / self.height;

    if !aspect.stretches() {
      a = if aspect.slice { a.max(d) } else { a.min(d) };
      d = a;
    }

    let (x, y) = aspect.aligned_position(
      -self.x * a,
      -self.y * d,
      size.width - self.width * a,
      size.height - self.height * d,
    );

    Affine {
      a,
      b: 0.0,
      c: 0.0,
      d,
      x,
      y,
    }
  }
}
