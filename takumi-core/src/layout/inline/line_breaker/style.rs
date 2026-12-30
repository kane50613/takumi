//! The wrapping rules of the style around the current item.

use super::{BreakTokenStyle, LineBreaker, LineBreakerMode};
use crate::{
  context::BoxStyle,
  style::{Hyphens, LineBreak, WordBreak},
  text::line_break_iterator::{BreakOptions, BreakSpaceType, LineBreakStrictness, LineBreakType},
};

impl<'c> LineBreaker<'_, '_, 'c> {
  pub(in crate::layout::inline) fn current_context(&self) -> &'c BoxStyle {
    self
      .items_data
      .break_token_context(self.current_style, &self.node.block.get().context)
  }

  /// Blink's `SetCurrentStyle`.
  pub(in crate::layout::inline) fn set_style(&mut self, style: BreakTokenStyle) {
    if self.current_style != style {
      self.apply_style(style);
    }
  }

  /// Blink's `ComputedStyle::ShouldBreakOnlyAfterWhiteSpace`, with `line-break` always `auto`.
  pub(super) fn breaks_only_after_white_space(&self) -> bool {
    let style = &self.current_context().style.inherited_data;

    style.white_space_collapse.should_preserve_white_spaces()
      && style.text_wrap_mode.should_wrap_line()
  }

  /// Blink's `SetCurrentStyleForce`: takes the wrapping and breaking rules from `style`.
  pub(super) fn apply_style(&mut self, style: BreakTokenStyle) {
    self.current_style = style;

    let style = &self.current_context().style;

    self.auto_wrap = style.inherited_data.text_wrap_mode.should_wrap_line();

    if !self.auto_wrap {
      return;
    }

    let rules = &style.misc_inherited_data;
    let break_spaces = style
      .inherited_data
      .white_space_collapse
      .should_break_spaces();

    self.disable_score_line_break |= break_spaces;
    // `anywhere` changes layout and min-content, `break-word` only layout.
    self.break_anywhere_if_overflow = rules.line_break != LineBreak::Anywhere
      && (rules.word_break == WordBreak::BreakWord
        || rules.overflow_wrap.is_anywhere()
        || (rules.overflow_wrap.is_break_word() && self.mode == LineBreakerMode::Content));
    self.override_break_anywhere |=
      self.break_anywhere_if_overflow && self.mode == LineBreakerMode::MinContent;

    let breaks_anywhere = rules.line_break == LineBreak::Anywhere
      || (self.break_anywhere_if_overflow && self.override_break_anywhere);
    let options = BreakOptions::for_style(style, breaks_anywhere);

    if self.break_iterator.options != options {
      self.break_iterator = self.items_data.break_iterator(options);
    }
  }
}

impl BreakOptions {
  pub(in crate::layout::inline) fn for_style(
    style: &crate::style::ComputedStyle,
    breaks_anywhere: bool,
  ) -> Self {
    let rules = &style.misc_inherited_data;
    let break_spaces = style
      .inherited_data
      .white_space_collapse
      .should_break_spaces();
    BreakOptions {
      break_type: match rules.word_break {
        _ if breaks_anywhere => LineBreakType::BreakCharacter,
        WordBreak::Normal | WordBreak::BreakWord => LineBreakType::Normal,
        WordBreak::BreakAll => LineBreakType::BreakAll,
        WordBreak::KeepAll => LineBreakType::KeepAll,
      },
      break_space: if break_spaces {
        BreakSpaceType::AfterEverySpace
      } else {
        BreakSpaceType::AfterSpaceRun
      },
      strictness: match rules.line_break {
        LineBreak::Auto | LineBreak::Anywhere => LineBreakStrictness::Default,
        LineBreak::Loose => LineBreakStrictness::Loose,
        LineBreak::Normal => LineBreakStrictness::Normal,
        LineBreak::Strict => LineBreakStrictness::Strict,
      },
      disable_soft_hyphen: rules.hyphens == Hyphens::None,
    }
  }
}
