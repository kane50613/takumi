//! Blink's [`length_utils`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/length_utils.cc),
//! in a horizontal writing mode, without `calc-size()`, quirks mode, scrollbars, or block
//! fragmentation. An aspect ratio transfers sizes in floating point where Blink multiplies and
//! divides layout units, which can differ by a layout unit.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use std::cell::Cell;

use crate::{
  layout::{
    constraint_space::{AutoSizeBehavior, ConstraintSpace},
    layout_style::{LayoutLength, LayoutStyle},
    logical_rect::{AvailableLogicalSize, LogicalBoxStrut, LogicalSize},
    min_max_sizes::{MinMaxSizes, MinMaxSizesResult, SizeType},
  },
  layout_unit::LayoutUnit,
  style::{BoxSizing, Direction, Overflow, SizingContext},
};

/// Blink's `LengthTypeInternal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LengthType {
  Min,
  Main,
  Max,
}

/// Blink's `FitContentMode`: what `fit-content` resolves to in an indefinite available size.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum FitContentMode {
  /// min-content for a min size, max-content for a max size.
  #[default]
  Normal,
  MinContribution,
  MaxContribution,
}

/// A box's min-content and max-content sizes, computed on demand.
pub(crate) type MinMaxSizesFn<'f> = dyn FnMut(SizeType) -> MinMaxSizesResult + 'f;

/// A box's intrinsic block size, computed on demand, `None` where indefinite.
type BlockSizeFn<'f> = dyn FnMut(SizeType) -> Option<LayoutUnit> + 'f;

/// The replaced content a box lays out, for Blink's `ComputeReplacedSize`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct NaturalSize {
  /// The natural content-box width, if it has one.
  pub(crate) inline_size: Option<LayoutUnit>,
  /// The natural content-box height, if it has one.
  pub(crate) block_size: Option<LayoutUnit>,
  /// The aspect ratio as width over height, `aspect-ratio` or the natural one.
  pub(crate) aspect_ratio: Option<f32>,
  /// The size it takes with no natural size and no aspect ratio.
  pub(crate) default_size: LogicalSize,
}

/// Blink's `ComputeDefaultNaturalSize`: 300 by 150 CSS pixels, in device pixels.
/// <https://www.w3.org/TR/CSS22/visudet.html#inline-replaced-width>
pub(crate) fn default_natural_size(sizing: &SizingContext) -> LogicalSize {
  LogicalSize::new(
    LayoutUnit::from_float(sizing.to_device(300.0)),
    LayoutUnit::from_float(sizing.to_device(150.0)),
  )
}

/// An aspect ratio, width over height, on a border box.
#[derive(Clone, Copy)]
pub(crate) struct AspectRatio {
  ratio: f32,
  border_padding: LogicalBoxStrut,
  box_sizing: BoxSizing,
}

impl AspectRatio {
  /// Blink's `InlineSizeFromAspectRatio`.
  pub(crate) fn inline_size(self, block_size: LayoutUnit) -> LayoutUnit {
    let (inline, block) = (
      self.border_padding.inline_sum(),
      self.border_padding.block_sum(),
    );
    let transfer = |size: LayoutUnit| LayoutUnit::from_float(size.to_float() * self.ratio);

    match self.box_sizing {
      BoxSizing::BorderBox => inline.max(transfer(block_size)),
      BoxSizing::ContentBox => transfer(block_size - block) + inline,
    }
  }

  /// Blink's `BlockSizeFromAspectRatio`.
  pub(crate) fn block_size(self, inline_size: LayoutUnit) -> LayoutUnit {
    let (inline, block) = (
      self.border_padding.inline_sum(),
      self.border_padding.block_sum(),
    );
    let transfer = |size: LayoutUnit| LayoutUnit::from_float(size.to_float() / self.ratio);

    match self.box_sizing {
      BoxSizing::BorderBox => block.max(transfer(inline_size)),
      BoxSizing::ContentBox => transfer(inline_size - inline) + block,
    }
  }

  /// Blink's `ComputeTransferredMinMaxInlineSizes` and `ComputeTransferredMinMaxBlockSizes`: the
  /// limits `sizes` of one axis set on the other, whose size `transfer` gives.
  pub(crate) fn transferred(
    self,
    sizes: MinMaxSizes,
    transfer: impl Fn(Self, LayoutUnit) -> LayoutUnit,
  ) -> MinMaxSizes {
    let mut transferred = MinMaxSizes::UNCONSTRAINED;

    if sizes.min_size > LayoutUnit::ZERO {
      transferred.min_size = transfer(self, sizes.min_size);
    }
    if sizes.max_size != LayoutUnit::MAX {
      transferred.max_size = transfer(self, sizes.max_size);
    }
    // Minimum size wins over maximum size.
    transferred.max_size = transferred.max_size.max(transferred.min_size);
    transferred
  }
}

/// Blink's `ResolveInlineAutoMargins`: `margins` with its auto inline sides taking the space a box
/// `inline_size` wide leaves.
pub(crate) fn resolve_inline_auto_margins(
  style: &LayoutStyle,
  container_direction: Direction,
  available_inline_size: LayoutUnit,
  inline_size: LayoutUnit,
  margins: &mut LogicalBoxStrut,
) {
  let used_space = inline_size + margins.inline_sum();
  let available_space = available_inline_size - used_space;
  let (start, end) = container_direction.inline_sides(&style.margin.left, &style.margin.right);

  match (start.is_auto(), end.is_auto()) {
    (true, true) => {
      margins.inline_start = (available_space / 2).clamp_negative_to_zero();
      margins.inline_end = available_inline_size - inline_size - margins.inline_start;
    }
    (true, false) => margins.inline_start = available_space.clamp_negative_to_zero(),
    (false, true) => {
      margins.inline_end = available_inline_size - inline_size - margins.inline_start
    }
    (false, false) => {}
  }
}

/// Blink's `ComputePhysicalMargins` converted to `direction`: `style`'s margins, percentages against
/// `percentage_inline_size`, `auto` as zero.
pub(crate) fn margins_for(
  style: &LayoutStyle,
  percentage_inline_size: Option<LayoutUnit>,
  direction: Direction,
) -> LogicalBoxStrut {
  LogicalBoxStrut::from_physical(
    style
      .margin
      .as_ref()
      .map(|margin| margin.resolve_or_zero(percentage_inline_size)),
    direction,
  )
}

/// Blink's `ComputeBorders`: the used border widths in the box's own direction.
pub(crate) fn borders(style: &LayoutStyle) -> LogicalBoxStrut {
  LogicalBoxStrut::from_physical(style.border.map(LayoutUnit::from_float), style.direction)
}

/// Blink's `ComputePadding`: percentages against the space's inline percentage size, zero where
/// indefinite. A `calc()` that comes out negative is clamped to zero.
pub(crate) fn padding(space: &ConstraintSpace, style: &LayoutStyle) -> LogicalBoxStrut {
  LogicalBoxStrut::from_physical(
    style.padding.as_ref().map(|padding| {
      padding
        .resolve_or_zero(space.percentage_resolution_inline_size)
        .max(LayoutUnit::ZERO)
    }),
    style.direction,
  )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis {
  Inline,
  Block,
}

/// A box's style and border box resolved under a constraint space, which resolve its sizes: the
/// arguments every Blink `length_utils` function shares.
#[derive(Clone, Copy)]
pub(crate) struct LengthResolver<'a> {
  pub(crate) space: &'a ConstraintSpace,
  pub(crate) style: &'a LayoutStyle,
  pub(crate) border_padding: LogicalBoxStrut,
  /// The space's, but for a table, whose captions take their part first.
  pub(crate) available_block_size: Option<LayoutUnit>,
}

impl<'a> LengthResolver<'a> {
  /// The resolver for `style` under `space`, its border and padding computed.
  pub(crate) fn new(space: &'a ConstraintSpace, style: &'a LayoutStyle) -> Self {
    Self {
      space,
      style,
      border_padding: borders(style) + padding(space, style),
      available_block_size: space.available_block_size,
    }
  }

  /// Blink's `ComputeMarginsForSelf`.
  pub(crate) fn margins_for_self(&self) -> LogicalBoxStrut {
    margins_for(
      self.style,
      self.space.percentage_resolution_inline_size,
      self.style.direction,
    )
  }

  /// The box's `aspect-ratio`.
  pub(crate) fn aspect_ratio(&self) -> Option<AspectRatio> {
    self.style.aspect_ratio.map(|ratio| self.with_ratio(ratio))
  }

  fn with_ratio(&self, ratio: f32) -> AspectRatio {
    AspectRatio {
      ratio,
      border_padding: self.border_padding,
      box_sizing: self.style.box_sizing_for_aspect_ratio(),
    }
  }

  /// The available size less the margins, none where indefinite.
  fn stretch_size(&self, axis: Axis) -> Option<LayoutUnit> {
    match axis {
      Axis::Inline => self
        .space
        .available_inline_size
        .map(|available_size| available_size - self.margins_for_self().inline_sum()),
      Axis::Block => self.available_block_size.map(|available_size| {
        let margins = self.margins_for_self();
        let (ignore_start, ignore_end) = self.space.ignore_block_margins_for_stretch;
        let used = |margin, is_ignored| if is_ignored { LayoutUnit::ZERO } else { margin };

        available_size
          - used(margins.block_start, ignore_start)
          - used(margins.block_end, ignore_end)
      }),
    }
  }

  /// Blink's `ResolveInlineLengthInternal` and `ResolveBlockLengthInternal`: the border-box size of
  /// `length`, one that names the content's size from `content_size`.
  fn resolve_length(
    &self,
    axis: Axis,
    length: &LayoutLength,
    length_type: LengthType,
    content_size: &mut dyn FnMut(&LayoutLength) -> Option<LayoutUnit>,
  ) -> Option<LayoutUnit> {
    let (border_padding, percentage_size) = match axis {
      Axis::Inline => (
        self.border_padding.inline_sum(),
        self.space.percentage_resolution_inline_size,
      ),
      Axis::Block => (
        self.border_padding.block_sum(),
        self.space.percentage_resolution_block_size,
      ),
    };
    // A block size that cannot resolve is the content's.
    let is_content_if_indefinite = axis == Axis::Block && length_type == LengthType::Main;

    match length {
      LayoutLength::Stretch => match self.stretch_size(axis) {
        Some(size) => Some(border_padding.max(size)),
        None if is_content_if_indefinite => content_size(&LayoutLength::FitContent),
        None => None,
      },
      LayoutLength::Fixed(_) | LayoutLength::Percent(_) | LayoutLength::Calculated(_) => {
        let basis = match percentage_size {
          None if length_type == LengthType::Min => Some(LayoutUnit::ZERO),
          None if length.has_percent() => {
            return is_content_if_indefinite
              .then(|| content_size(&LayoutLength::FitContent))
              .flatten();
          }
          percentage_size => percentage_size,
        };
        let value = length.resolve(basis)?;

        Some(match self.style.box_sizing {
          BoxSizing::BorderBox => border_padding.max(value),
          BoxSizing::ContentBox => value + border_padding,
        })
      }
      LayoutLength::Auto => (length_type == LengthType::Min).then_some(border_padding),
      LayoutLength::MinContent
      | LayoutLength::MaxContent
      | LayoutLength::FitContent
      | LayoutLength::MinIntrinsic => content_size(length),
    }
  }

  /// What a `length` that names the content's size takes of `min_max_sizes`.
  fn inline_content_size(
    &self,
    min_max_sizes: &mut MinMaxSizesFn<'_>,
    length: &LayoutLength,
    length_type: LengthType,
    fit_content_mode: FitContentMode,
  ) -> Option<LayoutUnit> {
    let takes_max_size = match length {
      LayoutLength::MinIntrinsic => return Some(min_max_sizes(SizeType::Intrinsic).sizes.min_size),
      LayoutLength::FitContent => {
        if let Some(size) = self.stretch_size(Axis::Inline) {
          let sizes = min_max_sizes(SizeType::Content).sizes;

          return Some(sizes.shrink_to_fit(size.clamp_negative_to_zero()));
        }
        match (fit_content_mode, length_type) {
          (FitContentMode::Normal, LengthType::Main) => return None,
          (FitContentMode::Normal, length_type) => length_type == LengthType::Max,
          (mode, _) => mode == FitContentMode::MaxContribution,
        }
      }
      length => *length == LayoutLength::MaxContent,
    };
    let sizes = min_max_sizes(SizeType::Content).sizes;

    Some(if takes_max_size {
      sizes.max_size
    } else {
      sizes.min_size
    })
  }

  /// Blink's `ResolveMinInlineLength`.
  pub(crate) fn resolve_min_inline_length(
    &self,
    min_max_sizes: &mut MinMaxSizesFn<'_>,
    length: &LayoutLength,
  ) -> LayoutUnit {
    let (length_type, mode) = (LengthType::Min, FitContentMode::Normal);

    self
      .resolve_length(Axis::Inline, length, length_type, &mut |length| {
        self.inline_content_size(min_max_sizes, length, length_type, mode)
      })
      .unwrap_or(self.border_padding.inline_sum())
  }

  /// Blink's `ResolveMainInlineLength`.
  pub(crate) fn resolve_main_inline_length(
    &self,
    min_max_sizes: &mut MinMaxSizesFn<'_>,
    length: &LayoutLength,
  ) -> Option<LayoutUnit> {
    let (length_type, mode) = (LengthType::Main, FitContentMode::Normal);

    self.resolve_length(Axis::Inline, length, length_type, &mut |length| {
      self.inline_content_size(min_max_sizes, length, length_type, mode)
    })
  }

  /// Blink's `ResolveInitialMinBlockLength`.
  pub(crate) fn resolve_initial_min_block_length(&self, length: &LayoutLength) -> LayoutUnit {
    self
      .resolve_length(Axis::Block, length, LengthType::Min, &mut |_| None)
      .unwrap_or(self.border_padding.block_sum())
  }

  /// Blink's `ResolveMainBlockLength`.
  pub(crate) fn resolve_main_block_length(
    &self,
    length: &LayoutLength,
    block_size: &mut BlockSizeFn<'_>,
  ) -> Option<LayoutUnit> {
    self.resolve_length(Axis::Block, length, LengthType::Main, &mut |length| {
      block_size(content_size_type(length))
    })
  }

  /// The least and the greatest size of the box in `axis`, `auto_min_length` for a min size of
  /// `auto`.
  fn min_max_lengths(
    &self,
    axis: Axis,
    auto_min_length: Option<&LayoutLength>,
    content_size: &mut dyn FnMut(&LayoutLength, LengthType) -> Option<LayoutUnit>,
  ) -> MinMaxSizes {
    let (min_length, max_length, border_padding) = match axis {
      Axis::Inline => (
        &self.style.min_size.width,
        &self.style.max_size.width,
        self.border_padding.inline_sum(),
      ),
      Axis::Block => (
        &self.style.min_size.height,
        &self.style.max_size.height,
        self.border_padding.block_sum(),
      ),
    };
    let auto_min_length = auto_min_length.filter(|_| min_length.is_auto());
    let mut resolve = |length: &LayoutLength, length_type| {
      self.resolve_length(axis, length, length_type, &mut |length| {
        content_size(length, length_type)
      })
    };
    let min_size =
      resolve(auto_min_length.unwrap_or(min_length), LengthType::Min).unwrap_or(border_padding);
    let max_size = resolve(max_length, LengthType::Max).unwrap_or(LayoutUnit::MAX);

    if auto_min_length.is_some() {
      // Clamp the auto min-size by the max-size.
      return MinMaxSizes {
        min_size: min_size.min(max_size),
        max_size,
      };
    }
    MinMaxSizes {
      min_size,
      max_size: max_size.max(min_size),
    }
  }

  /// Blink's `ComputeInitialMinMaxBlockSizes`.
  pub(crate) fn initial_min_max_block_sizes(&self) -> MinMaxSizes {
    self.min_max_block_sizes(None, &mut |_| None)
  }

  /// Blink's `ComputeMinMaxBlockSizes`.
  pub(crate) fn min_max_block_sizes(
    &self,
    auto_min_length: Option<&LayoutLength>,
    block_size: &mut BlockSizeFn<'_>,
  ) -> MinMaxSizes {
    self.min_max_lengths(Axis::Block, auto_min_length, &mut |length, _| {
      block_size(content_size_type(length))
    })
  }

  /// Blink's `ComputeMinMaxInlineSizesFromAspectRatio`.
  pub(crate) fn min_max_inline_sizes_from_aspect_ratio(&self) -> Option<MinMaxSizes> {
    self
      .aspect_ratio()
      .map(|ratio| ratio.transferred(self.initial_min_max_block_sizes(), AspectRatio::inline_size))
  }

  /// Blink's `ComputeMinMaxInlineSizes`.
  pub(crate) fn min_max_inline_sizes(
    &self,
    auto_min_length: Option<&LayoutLength>,
    min_max_sizes: &mut MinMaxSizesFn<'_>,
    transfers_sizes: bool,
  ) -> MinMaxSizes {
    let mode = FitContentMode::Normal;

    self.min_max_inline_sizes_in(mode, auto_min_length, min_max_sizes, transfers_sizes)
  }

  fn min_max_inline_sizes_in(
    &self,
    fit_content_mode: FitContentMode,
    auto_min_length: Option<&LayoutLength>,
    min_max_sizes: &mut MinMaxSizesFn<'_>,
    transfers_sizes: bool,
  ) -> MinMaxSizes {
    let mut sizes = self.min_max_lengths(Axis::Inline, auto_min_length, &mut |length, kind| {
      self.inline_content_size(min_max_sizes, length, kind, fit_content_mode)
    });

    // https://drafts.csswg.org/css-sizing-4/#aspect-ratio-size-transfers
    if transfers_sizes
      && self.style.size.width.is_auto()
      && self.space.inline_auto_behavior != AutoSizeBehavior::StretchExplicit
      && let Some(transferred) = self.min_max_inline_sizes_from_aspect_ratio()
    {
      sizes.min_size = sizes.min_size.max(transferred.min_size.min(sizes.max_size));
      sizes.max_size = sizes.max_size.min(transferred.max_size);
    }

    // Tables can't shrink below their min-intrinsic size.
    if self.style.display.is_table() {
      sizes.encompass(min_max_sizes(SizeType::Intrinsic).sizes.min_size);
    }

    sizes.max_size = sizes.max_size.max(sizes.min_size);
    sizes
  }

  /// Blink's `ComputeInlineSizeForFragmentInternal`.
  pub(crate) fn inline_size_for_fragment_ignoring_fixed(
    &self,
    min_max_sizes: &mut MinMaxSizesFn<'_>,
  ) -> LayoutUnit {
    let (style, space) = (self.style, self.space);
    let applies_aspect_ratio = style.aspect_ratio.is_some()
      && !(style.size.height.is_auto()
        && space.block_auto_behavior != AutoSizeBehavior::StretchExplicit)
      && self.block_size_for_fragment(None, None).is_some();
    let length = style
      .size
      .width
      .or_auto(if space.available_inline_size.is_none() {
        &LayoutLength::MinContent
      } else {
        space.inline_auto_behavior.auto_length(applies_aspect_ratio)
      });
    // https://drafts.csswg.org/css-sizing-4/#aspect-ratio-minimum
    let applies_automatic_min_size = style.overflow.x == Overflow::Visible
      && applies_aspect_ratio
      && length.is_content_or_intrinsic();
    let extent = self.resolve_main_inline_length(min_max_sizes, length);
    let min_max = self.min_max_inline_sizes(
      applies_automatic_min_size.then_some(&LayoutLength::MinIntrinsic),
      min_max_sizes,
      true,
    );

    min_max.clamp_size_to_min_and_max(extent.unwrap_or(LayoutUnit::ZERO))
  }

  /// Blink's `ComputeInlineSizeForFragment`, for a box that is not a table.
  pub(crate) fn inline_size_for_fragment(
    &self,
    min_max_sizes: &mut MinMaxSizesFn<'_>,
  ) -> LayoutUnit {
    if self.space.is_fixed_inline_size {
      return self.space.inline_size();
    }

    self.inline_size_for_fragment_ignoring_fixed(min_max_sizes)
  }

  /// Blink's `ComputeBlockSizeForFragment`: `None` where it depends on an indefinite
  /// `intrinsic_size`.
  pub(crate) fn block_size_for_fragment(
    &self,
    intrinsic_size: Option<LayoutUnit>,
    inline_size: Option<LayoutUnit>,
  ) -> Option<LayoutUnit> {
    let (style, space) = (self.style, self.space);
    let encompasses_intrinsic_size = space.min_block_size_should_encompass_intrinsic_size();

    if space.is_fixed_block_size {
      return if encompasses_intrinsic_size {
        self.available_block_size.max(intrinsic_size)
      } else {
        self.available_block_size
      };
    }
    if space.is_table_cell && intrinsic_size.is_some() {
      return intrinsic_size;
    }
    // https://drafts.csswg.org/css-tables-3/#row-layout
    if space.is_restricted_block_size_table_cell_child {
      return Some(self.resolve_initial_min_block_length(&style.min_size.height));
    }

    let ratio_block_size = self
      .aspect_ratio()
      .zip(inline_size)
      .map(|(ratio, inline_size)| ratio.block_size(inline_size));
    let length = style
      .size
      .height
      .or_auto(if self.available_block_size.is_none() {
        &LayoutLength::FitContent
      } else {
        space
          .block_auto_behavior
          .auto_length(ratio_block_size.is_some())
      });
    // https://drafts.csswg.org/css-sizing-4/#aspect-ratio-minimum
    let applies_automatic_min_size = intrinsic_size.is_some()
      && style.overflow.y == Overflow::Visible
      && ratio_block_size.is_some()
      && length.is_content_or_intrinsic();
    let mut block_size = |size_type| match size_type {
      SizeType::Content => ratio_block_size.or(intrinsic_size),
      SizeType::Intrinsic => intrinsic_size,
    };
    let extent = self.resolve_main_block_length(length, &mut block_size)?;
    let mut min_max = self.min_max_block_sizes(
      applies_automatic_min_size.then_some(&LayoutLength::MinIntrinsic),
      &mut block_size,
    );

    if encompasses_intrinsic_size && let Some(intrinsic_size) = intrinsic_size {
      min_max.encompass(intrinsic_size.min(min_max.max_size));
    }
    Some(min_max.clamp_size_to_min_and_max(extent))
  }

  /// Blink's `ComputeInitialBlockSizeForFragment`.
  pub(crate) fn initial_block_size_for_fragment(
    &self,
    intrinsic_size: Option<LayoutUnit>,
    inline_size: Option<LayoutUnit>,
  ) -> Option<LayoutUnit> {
    if self.space.is_initial_block_size_indefinite {
      return intrinsic_size;
    }

    self.block_size_for_fragment(intrinsic_size, inline_size)
  }

  /// Blink's `ComputeNormalizedNaturalSize`: the border-box natural size of replaced content.
  fn normalized_natural_size(&self, natural: NaturalSize) -> Option<LogicalSize> {
    let (inline, block) = (
      self.border_padding.inline_sum(),
      self.border_padding.block_sum(),
    );
    let Some(ratio) = natural.aspect_ratio.map(|ratio| self.with_ratio(ratio)) else {
      let default_size = natural.default_size;

      return Some(LogicalSize::new(
        natural.inline_size.unwrap_or(default_size.inline_size) + inline,
        natural.block_size.unwrap_or(default_size.block_size) + block,
      ));
    };
    // The natural block size always follows the aspect ratio when there is one.
    let inline_size = match natural.inline_size {
      Some(size) => size + inline,
      None => ratio.inline_size(natural.block_size? + block),
    };

    Some(LogicalSize::new(inline_size, ratio.block_size(inline_size)))
  }

  /// Blink's `ComputeReplacedSize`: the border box of replaced content with natural size
  /// `natural`, ignoring the inline or block lengths as `mode` says.
  pub(crate) fn replaced_size(&self, natural: NaturalSize, mode: ReplacedSizeMode) -> LogicalSize {
    let (style, space) = (self.style, self.space);
    let ratio = natural.aspect_ratio.map(|ratio| self.with_ratio(ratio));
    let natural_size = self.normalized_natural_size(natural);
    let (block_limits, replaced_block) = if mode == ReplacedSizeMode::IgnoreBlockLengths {
      (MinMaxSizes::UNCONSTRAINED, None)
    } else {
      let mut content_size = |_| match ratio {
        Some(_) if mode == ReplacedSizeMode::Normal => {
          let size = self.replaced_size(natural, ReplacedSizeMode::IgnoreBlockLengths);

          Some(size.block_size)
        }
        _ => natural_size.map(|size| size.block_size),
      };
      let limits = self.min_max_block_sizes(None, &mut content_size);
      let block_size = if space.is_fixed_block_size {
        space.available_block_size
      } else {
        let auto_length = space.block_auto_behavior.auto_length(false);

        self
          .resolve_main_block_length(style.size.height.or_auto(auto_length), &mut content_size)
          .map(|block_size| limits.clamp_size_to_min_and_max(block_size))
      };

      (limits, block_size)
    };
    let transferred = ratio.map_or(MinMaxSizes::UNCONSTRAINED, |ratio| {
      ratio.transferred(block_limits, AspectRatio::inline_size)
    });
    let (inline_limits, mut replaced_inline) = if mode == ReplacedSizeMode::IgnoreInlineLengths {
      (transferred, None)
    } else {
      let mut content_size = |_| {
        let size = match (ratio, replaced_block, natural_size) {
          (Some(ratio), Some(block_size), _) => Some(ratio.inline_size(block_size)),
          (Some(_), None, Some(_)) if mode == ReplacedSizeMode::Normal => {
            let size = self.replaced_size(natural, ReplacedSizeMode::IgnoreInlineLengths);

            Some(size.inline_size)
          }
          _ => natural_size.map(|size| size.inline_size),
        };

        // An unknown natural size resolves as indefinite, which Blink spells `kIndefiniteSize`.
        MinMaxSizesResult::new(
          MinMaxSizes::both(size.unwrap_or(LayoutUnit::from_int(-1))),
          false,
        )
      };
      let mut limits = self.min_max_lengths(Axis::Inline, None, &mut |length, length_type| {
        self.inline_content_size(
          &mut content_size,
          length,
          length_type,
          FitContentMode::Normal,
        )
      });
      let inline_size = if space.is_fixed_inline_size {
        space.available_inline_size
      } else {
        let auto_length = space.inline_auto_behavior.auto_length(false);

        self
          .resolve_main_inline_length(&mut content_size, style.size.width.or_auto(auto_length))
          .filter(|size| *size >= LayoutUnit::ZERO)
          .map(|inline_size| limits.clamp_size_to_min_and_max(inline_size))
      };

      // https://drafts.csswg.org/css-sizing-4/#aspect-ratio-size-transfers
      if inline_size.is_none() {
        limits.min_size = limits
          .min_size
          .max(transferred.min_size.min(limits.max_size));
        limits.max_size = limits.max_size.min(transferred.max_size);
      }

      (limits, inline_size)
    };

    // An aspect-ratio alone, with no sizes natural or otherwise, stretches.
    if natural_size.is_none() && replaced_inline.is_none() && replaced_block.is_none() {
      let border_padding = self.border_padding.inline_sum();
      let stretch_fit = match self.stretch_size(Axis::Inline) {
        Some(size) => border_padding.max(size),
        // All browsers now use the default natural-size for a percentage.
        None if style.size.width.has_percent() => natural.default_size.inline_size + border_padding,
        None => border_padding,
      };

      replaced_inline = Some(inline_limits.clamp_size_to_min_and_max(stretch_fit));
    }

    let size = match (replaced_inline, replaced_block, ratio) {
      (Some(inline_size), Some(block_size), _) => return LogicalSize::new(inline_size, block_size),
      (Some(inline_size), None, Some(ratio)) => {
        LogicalSize::new(inline_size, ratio.block_size(inline_size))
      }
      (None, Some(block_size), Some(ratio)) => {
        LogicalSize::new(ratio.inline_size(block_size), block_size)
      }
      _ => natural_size.unwrap_or(natural.default_size),
    };

    LogicalSize::new(
      replaced_inline.unwrap_or_else(|| inline_limits.clamp_size_to_min_and_max(size.inline_size)),
      replaced_block.unwrap_or_else(|| block_limits.clamp_size_to_min_and_max(size.block_size)),
    )
  }

  /// Blink's `ComputeMinAndMaxContentContributionInternal`: the box's min-content and max-content
  /// contributions from its content sizes `min_max_sizes`, in an indefinite available inline size.
  pub(crate) fn min_and_max_content_contribution(
    &self,
    min_max_sizes: &mut MinMaxSizesFn<'_>,
  ) -> MinMaxSizesResult {
    let style = self.style;
    let depends_on_block_constraints = Cell::new(false);
    let applied_aspect_ratio = Cell::new(false);
    let mut sizes_fn = |size_type| {
      let result = min_max_sizes(size_type);

      depends_on_block_constraints
        .set(depends_on_block_constraints.get() | result.depends_on_block_constraints);
      applied_aspect_ratio.set(applied_aspect_ratio.get() | result.applied_aspect_ratio);
      result
    };
    let width = style.size.width.or_auto(&LayoutLength::FitContent);
    let mut sizes = match self.resolve_main_inline_length(&mut sizes_fn, width) {
      Some(extent) => MinMaxSizes::both(extent),
      None => sizes_fn(SizeType::Content).sizes,
    };
    // https://drafts.csswg.org/css-sizing-4/#aspect-ratio-minimum
    let auto_min_length = (style.overflow.x == Overflow::Visible && applied_aspect_ratio.get())
      .then_some(&LayoutLength::MinIntrinsic);
    let mut limits =
      |mode| self.min_max_inline_sizes_in(mode, auto_min_length, &mut sizes_fn, true);
    let min_limits = limits(FitContentMode::MinContribution);
    // A `fit-content` min or max size resolves once as min-content and once as max-content.
    // https://github.com/w3c/csswg-drafts/issues/10721
    let max_limits =
      if [&style.min_size.width, &style.max_size.width].contains(&&LayoutLength::FitContent) {
        limits(FitContentMode::MaxContribution)
      } else {
        min_limits
      };

    sizes.min_size = min_limits.clamp_size_to_min_and_max(sizes.min_size);
    sizes.max_size = max_limits.clamp_size_to_min_and_max(sizes.max_size);
    MinMaxSizesResult::new(sizes, depends_on_block_constraints.get())
  }

  /// Blink's `ComputeMinAndMaxContentContributionForReplaced`.
  pub(crate) fn min_and_max_content_contribution_for_replaced(
    &self,
    natural: NaturalSize,
  ) -> MinMaxSizesResult {
    let style = self.style;
    let size = self.replaced_size(natural, ReplacedSizeMode::Normal);
    let mut sizes = MinMaxSizes::both(size.inline_size);

    if style.size.width.has_percent() || style.max_size.width.has_percent() {
      let content_sizes = MinMaxSizesResult::new(sizes, false);

      sizes.min_size =
        self.resolve_min_inline_length(&mut |_| content_sizes, &style.min_size.width);
    }

    // Replaced elements which have a percentage block-size always depend on their block
    // constraints, as their aspect ratio changes their min and max content sizes.
    let depends_on_block_constraints = style
      .block_lengths()
      .into_iter()
      .any(LayoutLength::has_percent)
      || (style.size.height.is_auto() && self.space.is_block_auto_behavior_stretch());

    MinMaxSizesResult::new(sizes, depends_on_block_constraints)
  }
}

/// Which size of a box's content a block length that names one takes.
fn content_size_type(length: &LayoutLength) -> SizeType {
  match length {
    LayoutLength::MinIntrinsic => SizeType::Intrinsic,
    _ => SizeType::Content,
  }
}

/// Blink's `ReplacedSizeMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReplacedSizeMode {
  Normal,
  IgnoreInlineLengths,
  IgnoreBlockLengths,
}

/// Blink's `CalculateChildPercentageSize`: an anonymous block passes its parent's percentage block
/// size through.
pub(crate) fn child_percentage_size(
  space: &ConstraintSpace,
  is_anonymous: bool,
  child_available_size: AvailableLogicalSize,
) -> AvailableLogicalSize {
  if is_anonymous {
    return AvailableLogicalSize {
      inline_size: child_available_size.inline_size,
      block_size: space.percentage_resolution_block_size,
    };
  }

  child_available_size
}
