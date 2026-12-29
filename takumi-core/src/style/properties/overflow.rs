use crate::style::impl_css_enum;

impl_css_enum! {
  /// How children overflowing their container should affect layout
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  #[non_exhaustive]
  pub enum Overflow {
    /// The automatic minimum size of this node as a flexbox/grid item should be based on the size of its content.
    /// Content that overflows this node *should* contribute to the scroll region of its parent.
    #[default]
    Visible => "visible",
    /// The automatic minimum size of this node as a flexbox/grid item should be based on the size of its content.
    /// Content that overflows this node should *not* contribute to the scroll region of its parent.
    Clip => "clip",
    /// The automatic minimum size of this node as a flexbox/grid item should be `0`.
    /// Content that overflows this node should *not* contribute to the scroll region of its parent.
    Hidden => "hidden",
    /// Draws as `hidden`, since a render does not scroll, without its scrollbars.
    Scroll => "scroll",
    /// Draws as `hidden`, since a render does not scroll, without its scrollbars.
    Auto => "auto" | "overlay",
  }
}

impl Overflow {
  /// Blink's `IsOverflowClipOrVisible`.
  pub(crate) fn is_clip_or_visible(self) -> bool {
    matches!(self, Overflow::Visible | Overflow::Clip)
  }

  /// Whether the box may show a scrollbar, which `hidden` never does.
  pub(crate) fn is_auto_or_scroll(self) -> bool {
    matches!(self, Overflow::Auto | Overflow::Scroll)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::FromCssStr;

  #[test]
  fn parses_css_clip() {
    assert_eq!(Overflow::from_css_str("clip"), Ok(Overflow::Clip));
  }

  #[test]
  fn only_visible_and_clip_leave_a_companion_axis_alone() {
    assert!(Overflow::Visible.is_clip_or_visible());
    assert!(Overflow::Clip.is_clip_or_visible());
    assert!(!Overflow::Hidden.is_clip_or_visible());
  }
}
