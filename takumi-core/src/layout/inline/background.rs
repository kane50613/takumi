//! Per-line fragments of inline spans, which paint their backgrounds and borders.

use crate::{
  geometry::{ComputedLayout, Point, Size},
  layout::{
    border::BorderProperties,
    tree::{BoxId, BoxRef},
  },
  style::{BackgroundClip, BoxDecorationBreak, Direction, SpacePair},
};

use super::items::InlineDecoration;

/// One span's border box on one line, which paints its background and border.
#[derive(Clone)]
#[non_exhaustive]
pub struct InlineBackgroundFragment<'c> {
  /// The span.
  pub owner: BoxRef<'c>,
  /// Its box in the border box of the block, without the sides a line wraps at.
  pub layout: ComputedLayout,
  /// The border, without the sides a line wraps at.
  pub border: BorderProperties,
  /// Baseline of the owning line in border-box space.
  pub baseline: f32,
  /// The top and bottom of the owning line box, below the content box's top.
  pub(crate) line_box: (f32, f32),
  /// The box the span's fragments would make on one line, which its background images lay over as
  /// Blink's `InlineBoxFragmentPainterBase::PaintRectForImageStrip` has it. `None` for a span
  /// without a background.
  pub strip: Option<ComputedLayout>,
}

/// The background fragments of each span's line fragments, which come grouped by span in line
/// order.
pub(super) fn resolve_span_fragments<'c>(
  fragments: &[(InlineDecoration<'c>, SpanFragment)],
) -> Vec<InlineBackgroundFragment<'c>> {
  let mut backgrounds = Vec::new();

  for span in fragments.chunk_by(|(_, a), (_, b)| a.id == b.id) {
    let strip_width: f32 = span.iter().map(|(_, fragment)| fragment.size.width).sum();
    let mut before = 0.0;

    for (link, fragment) in span {
      let strip_offset = before;

      before += fragment.size.width;
      resolve_fragment(link, *fragment, strip_offset, strip_width, &mut backgrounds);
    }
  }

  backgrounds
}

/// Resolves `fragment`, `strip_offset` along its span's strip of `strip_width`, into its
/// background fragment.
fn resolve_fragment<'c>(
  decoration: &InlineDecoration<'c>,
  fragment: SpanFragment,
  strip_offset: f32,
  strip_width: f32,
  backgrounds: &mut Vec<InlineBackgroundFragment<'c>>,
) {
  let SpanFragment { origin, size, .. } = fragment;

  if !decoration.paints || !size.has_area() {
    return;
  }

  let mut border = BorderProperties {
    radius: decoration.radii(size),
    ..decoration.border
  };
  let mut padding = decoration.padding;
  // The start edge sits on the first line, the end edge on the last;
  // wrap-edge corners stay square, like `box-decoration-break: slice`.
  let (has_left, has_right) = decoration
    .direction
    .inline_sides(fragment.has_start, fragment.has_end);

  if !has_left {
    border.width.left = 0.0;
    padding.left = 0.0;
    border.radius.0[0] = SpacePair::default();
    border.radius.0[3] = SpacePair::default();
  }
  if !has_right {
    border.width.right = 0.0;
    padding.right = 0.0;
    border.radius.0[1] = SpacePair::default();
    border.radius.0[2] = SpacePair::default();
  }

  let style = &decoration.owner.context.style;
  let layout = ComputedLayout::new(origin, size, border.width, padding);
  let strip = (decoration.has_background
    || style.background_data.background_clip == BackgroundClip::Text)
    .then(|| match style.box_data.box_decoration_break {
      BoxDecorationBreak::Clone => layout,
      BoxDecorationBreak::Slice => ComputedLayout::new(
        Point {
          x: match decoration.direction {
            Direction::Rtl => origin.x + size.width + strip_offset - strip_width,
            _ => origin.x - strip_offset,
          },
          y: origin.y,
        },
        Size {
          width: strip_width,
          height: size.height,
        },
        decoration.border.width,
        decoration.padding,
      ),
    });

  if border.has_visible_sides() || strip.is_some() {
    backgrounds.push(InlineBackgroundFragment {
      owner: decoration.owner,
      layout,
      border,
      baseline: fragment.baseline,
      line_box: fragment.line_box,
      strip,
    });
  }
}

/// One span's border box on one line.
#[derive(Clone, Copy)]
pub(super) struct SpanFragment {
  pub(super) id: BoxId,
  pub(super) line_index: usize,
  pub(super) origin: Point<f32>,
  pub(super) size: Size<f32>,
  pub(super) baseline: f32,
  pub(super) line_box: (f32, f32),
  /// Whether the span's start edge sits on this line, its first.
  pub(super) has_start: bool,
  /// Whether the span's end edge sits on this line, its last.
  pub(super) has_end: bool,
}

/// An inline span that contains out-of-flow boxes.
#[derive(Clone, Copy)]
pub(crate) struct InlineContainingBlock<'c> {
  /// The span.
  pub(crate) owner: BoxRef<'c>,
  /// The box the span bounds the boxes it contains with.
  pub(crate) padding_box: PaddingBox,
}

/// A padding box, placed in its inline formatting context's border box.
#[derive(Clone, Copy)]
pub(crate) struct PaddingBox {
  pub(crate) origin: Point<f32>,
  pub(crate) size: Size<f32>,
}

impl PaddingBox {
  /// The padding box of the inline formatting context `layout` lays out.
  pub(crate) fn of(layout: ComputedLayout) -> Self {
    Self {
      origin: Point {
        x: layout.border.left,
        y: layout.border.top,
      },
      size: Size {
        width: layout.padding_box_width(),
        height: layout.padding_box_height(),
      },
    }
  }
}

/// The padding box each span bounds its out-of-flow boxes with, from its line fragments grouped
/// by span in line order, after Blink's `OutOfFlowLayoutPart::AddInlineContainingBlockInfo`, in a
/// `direction` formatting context.
pub(super) fn containing_blocks<'c>(
  fragments: &[(InlineDecoration<'c>, SpanFragment)],
  direction: Direction,
) -> Vec<InlineContainingBlock<'c>> {
  let rtl = direction == Direction::Rtl;
  // The inline offset of a rect's logical start, measured against the formatting context's
  // direction from an origin that cancels out when converting back.
  let inline_start = |x: f32, width: f32| if rtl { -(x + width) } else { x };

  fragments
    .chunk_by(|(_, a), (_, b)| a.id == b.id)
    .filter_map(|span| {
      let ((decoration, first), (_, last)) = (span.first()?, span.last()?);
      let widths = decoration.border.width;
      let same_direction = decoration.direction == direction;
      let (border_start, border_end) = if rtl {
        (widths.right, widths.left)
      } else {
        (widths.left, widths.right)
      };
      let mut start = Point {
        x: inline_start(first.origin.x, first.size.width),
        y: first.origin.y + widths.top,
      };
      let mut end = Point {
        x: inline_start(last.origin.x, last.size.width) + last.size.width,
        y: last.origin.y + last.size.height - widths.bottom,
      };

      if same_direction {
        start.x += border_start;
        end.x -= border_end;
      }
      end.x = end.x.max(start.x);
      end.y = end.y.max(start.y);

      let size = Size {
        width: end.x - start.x,
        height: end.y - start.y,
      };

      Some(InlineContainingBlock {
        owner: decoration.owner,
        padding_box: PaddingBox {
          origin: Point {
            x: if rtl {
              -(start.x + size.width)
            } else {
              start.x
            },
            y: start.y,
          },
          size,
        },
      })
    })
    .collect()
}
