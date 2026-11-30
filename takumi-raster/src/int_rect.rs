//! Skia's `SkIRect`: the whole pixels a raster draw touches.

#[cfg(any(feature = "svg", test))]
use takumi_core::geometry::Rect;
use takumi_core::geometry::Size;

/// A rect of whole pixels, with its far edges exclusive.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct IntRect {
  pub(crate) left: i32,
  pub(crate) top: i32,
  pub(crate) right: i32,
  pub(crate) bottom: i32,
}

impl IntRect {
  /// The rect at `x`, `y` of `width` by `height` pixels, its far edges saturating.
  #[cfg(feature = "svg")]
  pub(crate) fn from_size(x: i32, y: i32, width: u32, height: u32) -> Self {
    Self {
      left: x,
      top: y,
      right: x.saturating_add_unsigned(width),
      bottom: y.saturating_add_unsigned(height),
    }
  }

  /// The rect at `x`, `y` of `width` by `height` pixels, none where it is empty or its far edges
  /// overflow.
  pub(crate) fn checked_from_size(x: i32, y: i32, width: u32, height: u32) -> Option<Self> {
    let right = x.checked_add(i32::try_from(width).ok()?)?;
    let bottom = y.checked_add(i32::try_from(height).ok()?)?;

    (width > 0 && height > 0).then_some(Self {
      left: x,
      top: y,
      right,
      bottom,
    })
  }

  /// The rect between the edges, none where it is empty.
  pub(crate) fn checked_from_edges(left: i32, top: i32, right: i32, bottom: i32) -> Option<Self> {
    let width = u32::try_from(right.checked_sub(left)?).ok()?;
    let height = u32::try_from(bottom.checked_sub(top)?).ok()?;

    Self::checked_from_size(left, top, width, height)
  }

  /// `SkRect::roundOut`: the pixels `rect` touches, at least one each way.
  #[cfg(any(feature = "svg", test))]
  pub(crate) fn round_out(rect: Rect<f32>) -> Option<Self> {
    let left = rect.left.floor() as i32;
    let top = rect.top.floor() as i32;
    let right = rect.right.ceil() as i32;
    let bottom = rect.bottom.ceil() as i32;

    Self::checked_from_size(
      left,
      top,
      right.saturating_sub(left).max(1) as u32,
      bottom.saturating_sub(top).max(1) as u32,
    )
  }

  /// The distance between the left and right edges.
  pub(crate) fn width(&self) -> u32 {
    self.right.abs_diff(self.left)
  }

  /// The distance between the top and bottom edges.
  pub(crate) fn height(&self) -> u32 {
    self.bottom.abs_diff(self.top)
  }

  /// The width and height.
  pub(crate) fn size(&self) -> Size<u32> {
    Size::new(self.width(), self.height())
  }

  /// The pixels both rects cover, none when there are none.
  pub(crate) fn intersection(&self, other: &Self) -> Option<Self> {
    let rect = Self {
      left: self.left.max(other.left),
      top: self.top.max(other.top),
      right: self.right.min(other.right),
      bottom: self.bottom.min(other.bottom),
    };

    (rect.left < rect.right && rect.top < rect.bottom).then_some(rect)
  }

  /// The rect moved by `dx` and `dy`, its edges saturating.
  #[cfg(feature = "svg")]
  pub(crate) fn translated(&self, dx: i32, dy: i32) -> Self {
    Self {
      left: self.left.saturating_add(dx),
      top: self.top.saturating_add(dy),
      right: self.right.saturating_add(dx),
      bottom: self.bottom.saturating_add(dy),
    }
  }

  /// [`Self::translated`], none where it is empty or an edge overflows.
  #[cfg(any(feature = "svg", test))]
  pub(crate) fn checked_translated(&self, dx: i32, dy: i32) -> Option<Self> {
    let translated = Self {
      left: self.left.checked_add(dx)?,
      top: self.top.checked_add(dy)?,
      right: self.right.checked_add(dx)?,
      bottom: self.bottom.checked_add(dy)?,
    };

    (translated.width() > 0 && translated.height() > 0).then_some(translated)
  }
}

#[cfg(test)]
mod tests {
  use super::IntRect;

  #[test]
  fn a_rect_wider_than_i32_translates_while_its_edges_fit() {
    let rect = IntRect {
      left: -2_000_000_000,
      top: 0,
      right: 2_000_000_000,
      bottom: 1,
    };

    assert_eq!(
      rect.checked_translated(1, 1),
      Some(IntRect {
        left: -1_999_999_999,
        top: 1,
        right: 2_000_000_001,
        bottom: 2,
      })
    );
    assert_eq!(rect.checked_translated(i32::MAX, 0), None);
  }
}
