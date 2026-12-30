//! Blink's [`FragmentationLayoutInput`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/fragmentation_layout_input.h),
//! empty without the `fragmentation` feature.

#[cfg(not(feature = "fragmentation"))]
use std::marker::PhantomData;
#[cfg(feature = "fragmentation")]
use std::rc::Rc;

#[cfg(feature = "fragmentation")]
use crate::layout::{block_break_token::BlockBreakToken, early_break::EarlyBreak};

/// Where a child resumes, as Blink's `BlockChildIterator::Entry` gives it. The fragment before
/// holds the token.
#[cfg(feature = "fragmentation")]
pub(crate) type ChildBreakToken<'a> = Option<&'a Rc<BlockBreakToken>>;
#[cfg(not(feature = "fragmentation"))]
pub(crate) type ChildBreakToken<'a> = PhantomData<&'a ()>;

/// A [`ChildBreakToken`] that outlives the layout it came from.
#[cfg(feature = "fragmentation")]
pub(crate) type KeptBreakToken = Option<Rc<BlockBreakToken>>;
#[cfg(not(feature = "fragmentation"))]
pub(crate) type KeptBreakToken = ();

/// Where a layout resumes the box, and where it has to break.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FragmentationLayoutInput<'a> {
  pub(crate) break_token: ChildBreakToken<'a>,
  #[cfg(feature = "fragmentation")]
  pub(crate) early_break: Option<&'a EarlyBreak>,
}

impl FragmentationLayoutInput<'_> {
  /// Early breaks and repeats always run their own layout.
  pub(crate) fn is_cacheable(&self) -> bool {
    #[cfg(feature = "fragmentation")]
    return self.early_break.is_none() && self.break_token.is_none_or(|token| !token.is_repeated);
    #[cfg(not(feature = "fragmentation"))]
    return true;
  }

  /// Where the layout resumes the box, which a cached layout must have resumed at too.
  pub(crate) fn kept_break_token(&self) -> KeptBreakToken {
    #[cfg(feature = "fragmentation")]
    return self.break_token.cloned();
  }

  /// Whether the layout resumes the box at `break_token`.
  pub(crate) fn resumes_at(&self, break_token: &KeptBreakToken) -> bool {
    #[cfg(feature = "fragmentation")]
    return match (self.break_token, break_token) {
      (Some(left), Some(right)) => Rc::ptr_eq(left, right) || left == right,
      (None, None) => true,
      _ => false,
    };
    #[cfg(not(feature = "fragmentation"))]
    {
      let () = break_token;

      true
    }
  }

  /// Whether the layout starts the box afresh with no breakpoint to honor, which a cached layout
  /// stands in for.
  pub(crate) fn is_fresh(&self) -> bool {
    #[cfg(feature = "fragmentation")]
    return self.break_token.is_none() && self.early_break.is_none();
    #[cfg(not(feature = "fragmentation"))]
    return true;
  }
}
