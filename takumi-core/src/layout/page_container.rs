//! Blink's [`PageContainerLayoutAlgorithm`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/page_container_layout_algorithm.cc)
//! and `ResolvePageBoxGeometry`: a page's box model from its `@page` style, its page border box,
//! and its [page-margin boxes](https://drafts.csswg.org/css-page-3/#margin-boxes). In a horizontal
//! writing mode, without fitting a page to a sheet of another size or the safe printable inset.
//! The page area stays in the paged layout of the document, so the boxes come as trees to paint
//! around it.

use std::array;

use crate::{
  context::BoxStyle,
  geometry::{AvailableSpace, Point, Rect, Size},
  layout::{
    counters::{CountersAttachmentContext, ListItemCounter, PAGES_COUNTER, PageObject},
    floats_utils::Float,
    layout_style::{LayoutLength, LayoutStyle},
    page_sizes::PageBox,
    tree::{BoxBuilder, BoxId, Boxes, LayoutResults, LayoutTree},
  },
  layout_unit::LayoutUnit,
  style::{
    BoxSizing, ColorInput, ContentItem, ContentValue, Display, JustifyContent, Position,
    StyleDeclarationBlock, VerticalAlign, VerticalAlignKeyword, ZIndex,
    rules::page_rule::{PageMarginKind, PageStyles},
  },
};

/// What the page container does not paint of the page context's style: its border, which the
/// page border box paints.
const PAGE_CONTAINER_RESET: &str = "border:0;";
/// What the page border box does not paint of the page context's style: its background, which
/// the page container paints across the page.
const PAGE_BORDER_BOX_RESET: &str = "background:none;";
/// What no rule gives a page-margin box: the properties outside the
/// [ones that apply to it](https://drafts.csswg.org/css-page-3/#margin-property-list).
const MARGIN_BOX_RESET: &str = "display:block;position:static;float:none;transform:none;\
  rotate:none;scale:none;translate:none;";

/// One box of a page container: a tree to lay out in a viewport of `size` and paint at `offset`
/// from the page's top left corner.
pub struct PageFragment {
  /// Where the box's border box starts on the page.
  pub offset: Point<f32>,
  /// The box's border-box size.
  pub size: Size<f32>,
  /// The box, which lays out at `size` whatever space it is given.
  pub boxes: Boxes,
}

/// One page's boxes around its page area.
pub struct PageContainer {
  /// The page's box model: its size, and the used margins, borders, and padding around its area.
  pub page_box: PageBox,
  /// The page context's background across the whole page, margins included, which paints first.
  pub background: Option<PageFragment>,
  /// The page-margin boxes with a negative `z-index`, which paint under the page border box, in
  /// paint order.
  pub below: Vec<PageFragment>,
  /// The page border box's borders, which paint under the page's content.
  pub border_box: Option<PageFragment>,
  /// The other page-margin boxes, which paint over the page's content, in paint order.
  pub above: Vec<PageFragment>,
  /// Whether a box reads `counter(pages)` and no page count was given, so the container is to
  /// be laid out again once the document's pages are counted.
  pub needs_page_count: bool,
}

/// Lays out the page containers of a document's pages in order, carrying the counters from one
/// to the next as Blink's `PaginatedRootLayoutAlgorithm` does.
pub struct PageContainers {
  /// The root element's context, which the page context inherits from.
  root: BoxStyle,
  counters: CountersAttachmentContext,
}

/// One axis of the page.
#[derive(Clone, Copy, PartialEq)]
enum Axis {
  Horizontal,
  Vertical,
}

impl Axis {
  fn length<T>(self, size: &Size<T>) -> &T {
    match self {
      Self::Horizontal => &size.width,
      Self::Vertical => &size.height,
    }
  }

  /// The start and end sides of `rect`.
  fn sides<T>(self, rect: &Rect<T>) -> [&T; 2] {
    match self {
      Self::Horizontal => [&rect.left, &rect.right],
      Self::Vertical => [&rect.top, &rect.bottom],
    }
  }

  fn sum(self, rect: &Rect<f32>) -> f32 {
    let [start, end] = self.sides(rect);

    start + end
  }
}

/// Where a page-margin box lies around the page area.
#[derive(Clone, Copy)]
struct Place {
  /// The edge it runs along, clockwise from the top.
  edge: usize,
  /// The axis of that edge.
  axis: Axis,
  /// Which of the edge's boxes it is, in Blink's start, center, end order along the page's own axes,
  /// none for a corner.
  slot: Option<usize>,
  /// On each axis, whether it lies in the start margin, between the margins, or in the end margin.
  column: usize,
  row: usize,
}

impl Place {
  fn track(&self, axis: Axis) -> usize {
    match axis {
      Axis::Horizontal => self.column,
      Axis::Vertical => self.row,
    }
  }
}

impl PageMarginKind {
  /// The boxes go clockwise, a corner and then the three boxes of the edge after it.
  fn place(self) -> Place {
    let (edge, step) = (self as usize / 4, self as usize % 4);
    let follows_axis = edge < 2;
    let slot = step
      .checked_sub(1)
      .map(|slot| if follows_axis { slot } else { 2 - slot });
    let along = match slot {
      Some(_) => 1,
      None if follows_axis => 0,
      None => 2,
    };
    let across = if matches!(edge, 1 | 2) { 2 } else { 0 };
    let (axis, column, row) = if edge % 2 == 0 {
      (Axis::Horizontal, along, across)
    } else {
      (Axis::Vertical, across, along)
    };

    Place {
      edge,
      axis,
      slot,
      column,
      row,
    }
  }

  /// The [alignment](https://drafts.csswg.org/css-page-3/#margin-text-alignment) Blink's UA sheet
  /// gives the box.
  fn default_css(self) -> String {
    let place = self.place();
    let (text_align, vertical_align) = match (place.slot, place.axis) {
      (None, _) if place.column == 0 => ("right", "middle"),
      (None, _) => ("left", "middle"),
      (Some(slot), Axis::Horizontal) => (["left", "center", "right"][slot], "middle"),
      (Some(slot), Axis::Vertical) => ("center", ["top", "middle", "bottom"][slot]),
    };

    format!("text-align:{text_align};vertical-align:{vertical_align};")
  }
}

impl PageBox {
  /// Where the start margin, the space between the margins, or the end margin starts on `axis`, and
  /// how long it is, as Blink's `LayoutAllMarginBoxes` has them.
  fn track(&self, axis: Axis, track: usize) -> (f32, f32) {
    let [&start, &end] = axis.sides(&self.margin);
    let length = *axis.length(&self.size);

    match track {
      0 => (0.0, start.max(0.0)),
      1 => (start, length - start - end),
      _ => (length - end, end.max(0.0)),
    }
  }

  /// The area of the corner or edge at `place`: where it starts, and its size.
  fn margin_area(&self, place: Place) -> (Point<f32>, Size<f32>) {
    let (x, width) = self.track(Axis::Horizontal, place.column);
    let (y, height) = self.track(Axis::Vertical, place.row);

    (Point::new(x, y), Size::new(width, height))
  }
}

/// The length `length` computes to against `basis`, zero for `auto`. A length in px stays as
/// written, where a layout unit would round it.
fn px(length: &LayoutLength, basis: f32) -> f32 {
  match length {
    LayoutLength::Fixed(px) => *px,
    LayoutLength::Percent(fraction) => fraction * basis,
    LayoutLength::Calculated(value) => value.evaluate(basis),
    length => length
      .resolve_or_zero(Some(LayoutUnit::from_float(basis)))
      .to_float(),
  }
}

/// A box's padding and margins against `available`, each side's percentage taking the size on its
/// own axis as Blink's `kContainingBlockSize` has them, with `auto` margins zero.
struct Decorations {
  padding: Rect<f32>,
  margin: Rect<f32>,
}

impl Decorations {
  fn of(style: &LayoutStyle, available: Size<f32>) -> Self {
    let sides = |lengths: &Rect<LayoutLength>| Rect {
      top: px(&lengths.top, available.height),
      right: px(&lengths.right, available.width),
      bottom: px(&lengths.bottom, available.height),
      left: px(&lengths.left, available.width),
    };

    Self {
      padding: sides(&style.padding),
      margin: sides(&style.margin),
    }
  }

  /// The border-box size on `axis` of a box in a space that stretches it: its specified size, or
  /// the `available` size its margins leave.
  fn border_box(&self, style: &LayoutStyle, axis: Axis, available: f32) -> f32 {
    let border_padding = axis.sum(&self.padding) + axis.sum(&style.border);
    let border_box = |size: &Size<LayoutLength>| {
      let length = axis.length(size);

      length.resolve(Some(LayoutUnit::from_float(available)))?;
      Some(match style.box_sizing {
        BoxSizing::BorderBox => px(length, available).max(border_padding),
        BoxSizing::ContentBox => px(length, available) + border_padding,
      })
    };

    border_box(&style.size)
      .unwrap_or(available - axis.sum(&self.margin))
      .min(border_box(&style.max_size).unwrap_or(f32::INFINITY))
      .max(border_box(&style.min_size).unwrap_or(border_padding))
      .max(border_padding)
  }
}

/// `style` with its box model resolved, as a block that stays where it is put: a border box of
/// `size`, no margins, and its padding in px.
fn resolved_style(
  style: &LayoutStyle,
  size: Size<LayoutLength>,
  padding: Rect<f32>,
) -> LayoutStyle {
  LayoutStyle {
    display: Display::FlowRoot,
    position: Position::Static,
    float: Float::None,
    size,
    min_size: Size::all(LayoutLength::Auto),
    max_size: Size::all(LayoutLength::Auto),
    box_sizing: BoxSizing::BorderBox,
    margin: Rect::default(),
    padding: padding.map(LayoutLength::Fixed),
    ..style.clone()
  }
}

/// The declarations of `rule` over those of `before` and under those of `after`.
fn declarations(before: &str, rule: &StyleDeclarationBlock, after: &str) -> StyleDeclarationBlock {
  let mut declarations = StyleDeclarationBlock::parse_loosy(before);

  for declaration in rule
    .iter()
    .chain(StyleDeclarationBlock::parse_loosy(after).iter())
  {
    declarations.push(declaration.clone(), false);
  }
  declarations
}

/// Blink's `ResolveAutoMargins` on one axis: the `auto` ones of `margins` share `additional`.
fn resolve_auto_margins(
  lengths: [&LayoutLength; 2],
  additional: f32,
  [start, end]: [f32; 2],
) -> [f32; 2] {
  match lengths.map(LayoutLength::is_auto) {
    [true, true] => [additional / 2.0, additional - additional / 2.0],
    [true, false] => [additional, end],
    [false, true] => [start, additional],
    [false, false] => [start, end],
  }
}

/// Blink's `ResolveMarginsForPageMarginBox` on one axis: `auto` margins share what the box leaves
/// of `available`, and a box that still does not fill it gives up the margin facing the page's
/// edge.
fn resolve_margin_box_margins(
  lengths: [&LayoutLength; 2],
  border_box: f32,
  available: f32,
  at_start_edge: bool,
  margins: [f32; 2],
) -> [f32; 2] {
  let left_over = |[start, end]: [f32; 2]| available - border_box - start - end;
  let margins = resolve_auto_margins(lengths, left_over(margins).max(0.0), margins);
  let [start, end] = margins;

  if at_start_edge {
    [start + left_over(margins), end]
  } else {
    [start, end + left_over(margins)]
  }
}

/// Blink's `PreferredSizeInfo`: a box's margin-box size range along its edge, and what its margins
/// take of it.
#[derive(Clone, Copy, Default)]
struct PreferredSize {
  min: f32,
  max: f32,
  margin_sum: f32,
  is_auto: bool,
}

/// Blink's `ResolveTwoEdgeMarginBoxLengths`: the margin-box sizes of `sizes[0]` and `sizes[2]`
/// in `available`, around the fixed `sizes[1]`.
fn resolve_two_lengths(sizes: [PreferredSize; 3], available: f32) -> (f32, f32) {
  let (mut flexible, mut auto_min, mut auto_max) = (available, 0.0, 0.0);

  for size in sizes {
    if size.is_auto {
      auto_min += size.min;
      auto_max += size.max;
    } else {
      flexible -= size.min;
    }
  }

  let (min, max) = (sizes.map(|size| size.min), sizes.map(|size| size.max));
  let (flex_space, [mut first, _, mut second], factors) = if flexible > auto_max {
    (flexible - auto_max, max, max)
  } else if flexible > auto_min {
    (
      flexible - auto_min,
      min,
      sizes.map(|size| size.max - size.min),
    )
  } else {
    (flexible - auto_min, min, min)
  };

  if sizes[0].is_auto {
    let total = factors[0] + factors[2];

    if !sizes[2].is_auto {
      first = available - second;
    } else if total > 0.0 {
      first += flex_space * factors[0] / total;
    }
  }
  if sizes[2].is_auto {
    second = available - first;
  }
  (first, second)
}

/// Blink's `CalculateEdgeMarginBoxSizes`: the border-box sizes of an edge's boxes along it.
fn edge_sizes(sizes: [Option<PreferredSize>; 3], available: f32) -> [f32; 3] {
  let has_center = sizes[1].is_some();
  let mut sizes = sizes.map(Option::unwrap_or_default);

  if sizes.iter().all(|size| !size.is_auto || size.max == 0.0) {
    for size in sizes.iter_mut().filter(|size| size.is_auto) {
      *size = PreferredSize {
        min: 1.0,
        max: 1.0,
        margin_sum: 0.0,
        is_auto: true,
      };
    }
  }

  let [first, center, last] = sizes;
  let mut lengths = sizes.map(|size| size.max);

  if has_center {
    if center.is_auto {
      let center_beside = |side: PreferredSize| {
        let sides = PreferredSize {
          min: side.min * 2.0,
          max: side.max * 2.0,
          ..side
        };

        resolve_two_lengths([center, PreferredSize::default(), sides], available).0
      };

      lengths[1] = center_beside(first).min(center_beside(last));
    }

    let side = (available - lengths[1]) / 2.0;

    if first.is_auto {
      lengths[0] = side;
    }
    if last.is_auto {
      lengths[2] = side;
    }
  } else {
    (lengths[0], lengths[2]) = resolve_two_lengths(sizes, available);
  }

  array::from_fn(|slot| (lengths[slot] - sizes[slot].margin_sum).max(0.0))
}

/// A page-margin box that generates content, before it is sized.
struct MarginBox<'a> {
  place: Place,
  context: BoxStyle,
  /// How its style lays it out, as a block that aligns its content as a table cell does.
  style: LayoutStyle,
  /// The area of its corner or edge.
  origin: Point<f32>,
  area: Size<f32>,
  decorations: Decorations,
  counters: &'a CountersAttachmentContext,
}

impl MarginBox<'_> {
  /// The box with a border box of `size` and the content its `content` generates.
  fn node(&self, size: Size<LayoutLength>) -> Boxes {
    let mut builder = BoxBuilder::default();
    let children = builder.page_margin_content(&self.context, &mut self.counters.clone());
    let style = resolved_style(&self.style, size, self.decorations.padding);

    builder.page_box(self.context.clone(), children, style)
  }

  /// The box's border-box min-content and max-content widths.
  fn min_max_widths(&self) -> (f32, f32) {
    let node = self.node(Size::new(
      LayoutLength::Auto,
      self.style.size.height.clone(),
    ));

    LayoutTree::new(&node).root_min_max_widths(AvailableSpace::Definite(self.area.height))
  }

  /// The box's border-box height around its content.
  fn content_height(&self) -> f32 {
    let width = self.border_box(Axis::Horizontal);
    let node = self.node(Size::new(LayoutLength::Fixed(width), LayoutLength::Auto));
    let results = LayoutResults::compute_for_paint(&node, self.area.map(AvailableSpace::Definite));

    results.layout(BoxId::ROOT).size.height
  }

  /// The box's border-box size on `axis` in a space that stretches it: its specified size, a size
  /// its content gives, or the size its area leaves its margins.
  fn border_box(&self, axis: Axis) -> f32 {
    let length = axis.length(&self.style.size);
    let available = *axis.length(&self.area);

    if !length.is_content_or_intrinsic() {
      return self.decorations.border_box(&self.style, axis, available);
    }
    if axis == Axis::Vertical {
      return self.content_height();
    }

    let (min, max) = self.min_max_widths();

    match length {
      LayoutLength::MinContent => min,
      LayoutLength::MaxContent => max,
      _ => (available - axis.sum(&self.decorations.margin))
        .min(max)
        .max(min),
    }
  }

  /// Blink's `EdgeMarginNodePreferredSize` along the box's edge.
  fn preferred_size(&self) -> PreferredSize {
    let axis = self.place.axis;
    let is_auto = axis.length(&self.style.size).is_auto();
    let (min, max) = if is_auto && axis == Axis::Horizontal {
      self.min_max_widths()
    } else {
      let size = if is_auto {
        self.content_height()
      } else {
        self.border_box(axis)
      };

      (size, size)
    };
    let margin_sum = axis.sum(&self.decorations.margin);

    PreferredSize {
      min: min + margin_sum,
      max: max + margin_sum,
      margin_sum,
      is_auto,
    }
  }

  /// The box's border-box size on `axis` and how far into its area it starts there, on an edge
  /// whose boxes are `edge_sizes` long.
  fn extent(&self, axis: Axis, edge_sizes: &[f32; 3]) -> (f32, f32) {
    let available = *axis.length(&self.area);
    let margins = axis.sides(&self.decorations.margin).map(|side| *side);

    if let Some(slot) = self.place.slot.filter(|_| axis == self.place.axis) {
      let size = edge_sizes[slot];
      let left_over = available - size - margins[0] - margins[1];

      return (size, left_over * slot as f32 / 2.0 + margins[0]);
    }

    // Blink's `ResolveMargins`, where the box lies along the page's edge.
    let size = self.border_box(axis);
    let [start, _] = resolve_margin_box_margins(
      axis.sides(&self.style.margin),
      size,
      available,
      self.place.track(axis) == 0,
      margins,
    );

    (size, start)
  }

  fn fragment(&self, edge_sizes: &[f32; 3]) -> PageFragment {
    let (width, left) = self.extent(Axis::Horizontal, edge_sizes);
    let (height, top) = self.extent(Axis::Vertical, edge_sizes);
    let size = Size::new(width, height);

    PageFragment {
      offset: self.origin + Point::new(left, top),
      size,
      boxes: self.node(size.map(LayoutLength::Fixed)),
    }
  }

  fn z_index(&self) -> i32 {
    match self.context.style.box_data.z_index {
      ZIndex::Integer(z_index) => z_index,
      ZIndex::Auto => 0,
    }
  }
}

impl PageContainers {
  /// The containers of a document whose root element's context is `root`.
  pub fn new(root: BoxStyle) -> Self {
    let mut counters = CountersAttachmentContext::default();

    // Page boxes inherit from the document root element.
    counters.enter_object(&root.style, ListItemCounter::None);

    Self { root, counters }
  }

  /// Blink's `PageContainerLayoutAlgorithm::Layout` for the next page: its boxes as `styles`
  /// style them over `base`, the page's size and the margins no rule sets. `page_count` is what
  /// `counter(pages)` reads.
  pub fn lay_out_next(
    &mut self,
    styles: &PageStyles,
    base: PageBox,
    page_count: Option<usize>,
  ) -> PageContainer {
    let context = Self::page_context(&self.root, styles, &base, "");
    let style = LayoutStyle::from_computed(&context.style, context.zoom(), false);
    let (page_box, border_box_size) = Self::resolve_page_box_geometry(&style, base);

    self.counters.page_count = page_count.map(|count| count as i32);
    self
      .counters
      .enter_page_object(&context.style, PageObject::PageBox);

    let fragment = |reset: &str, offset: Point<f32>, size: Size<f32>, padding: Rect<f32>| {
      let context = Self::page_context(&self.root, styles, &base, reset);
      let style = resolved_style(&style, size.map(LayoutLength::Fixed), padding);

      PageFragment {
        offset,
        size,
        boxes: BoxBuilder::default().page_box(context, Vec::new(), style),
      }
    };
    let paints_background = context.style.background_data.background_image.is_some()
      || context.style.background_data.background_color != ColorInput::transparent();
    let background = paints_background.then(|| {
      fragment(
        PAGE_CONTAINER_RESET,
        Point::default(),
        page_box.size,
        Rect::default(),
      )
    });
    let has_border = style.border != Rect::default();
    let border_box = has_border.then(|| {
      fragment(
        PAGE_BORDER_BOX_RESET,
        Point::new(page_box.margin.left, page_box.margin.top),
        border_box_size,
        page_box.padding,
      )
    });
    let (below, above, needs_page_count) =
      self.lay_out_all_margin_boxes(&context, styles, &page_box, page_count);

    self
      .counters
      .leave_page_object(&context.style, PageObject::PageBox);

    PageContainer {
      page_box,
      background,
      below,
      border_box,
      above,
      needs_page_count,
    }
  }

  /// Passes the next page without laying its container out, as a page that is not drawn still
  /// moves the counters.
  pub fn skip_next(&mut self, styles: &PageStyles, base: PageBox) {
    let context = Self::page_context(&self.root, styles, &base, "");

    self
      .counters
      .enter_page_object(&context.style, PageObject::PageBox);
    self
      .counters
      .leave_page_object(&context.style, PageObject::PageBox);
  }

  /// Blink's `StyleForPage`: the page context `styles` give a page under `root`, over the margins
  /// of `base`, which stand in for the ones Blink takes from the print settings, and under the
  /// declarations of `reset`.
  fn page_context(root: &BoxStyle, styles: &PageStyles, base: &PageBox, reset: &str) -> BoxStyle {
    let margin = &base.margin;
    let margins = format!(
      "margin:{}px {}px {}px {}px",
      margin.top, margin.right, margin.bottom, margin.left
    );

    root.for_page_box(declarations(&margins, &styles.page, reset))
  }

  /// The box of a page `styles` style under `root` over `base`, its size and the margins no rule
  /// sets.
  pub fn page_box(root: &BoxStyle, styles: &PageStyles, base: PageBox) -> PageBox {
    let context = Self::page_context(root, styles, &base, "");
    let style = LayoutStyle::from_computed(&context.style, context.zoom(), false);

    Self::resolve_page_box_geometry(&style, base).0
  }

  /// Blink's `ResolvePageBoxGeometry`: the page's box model as `style` gives it in `base`'s size,
  /// and its border-box size. A style that leaves less than a pixel of page area on either axis is
  /// ignored, as Blink's `LayoutPageContainer` ignores one that leaves none.
  fn resolve_page_box_geometry(style: &LayoutStyle, base: PageBox) -> (PageBox, Size<f32>) {
    let decorations = Decorations::of(style, base.size);
    let resolve = |axis: Axis| {
      let available = *axis.length(&base.size);
      let border_box = decorations.border_box(style, axis, available);
      // This may result in negative margins, if the specified width or height is larger than the
      // page. <https://github.com/w3c/csswg-drafts/issues/8508>
      let [start, end] = resolve_auto_margins(
        axis.sides(&style.margin),
        available - (border_box + axis.sum(&decorations.margin)),
        axis.sides(&decorations.margin).map(|side| *side),
      );
      // The page is as large as its margin box: Blink sizes a PDF's pages from the `@page`
      // properties alone, so a border box and margins that do not add up to `size` change it.
      let margin_box = border_box + start + end;
      let size = if (margin_box - available).abs() < LayoutUnit::epsilon() {
        available
      } else {
        margin_box
      };

      (border_box, [start, end], size)
    };
    let (border_box_width, [left, right], width) = resolve(Axis::Horizontal);
    let (border_box_height, [top, bottom], height) = resolve(Axis::Vertical);
    let page_box = PageBox {
      size: Size::new(width, height),
      margin: Rect {
        left,
        right,
        top,
        bottom,
      },
      border: style.border,
      padding: decorations.padding,
      ..base
    };
    let area = page_box.area();

    if area.width >= 1.0 && area.height >= 1.0 {
      (page_box, Size::new(border_box_width, border_box_height))
    } else {
      (base, base.size.inset(base.margin))
    }
  }

  /// Blink's `LayoutAllMarginBoxes`: the page-margin boxes that generate content, those with a
  /// negative `z-index` and the rest, each in paint order, and whether one reads a page count that
  /// was not given.
  fn lay_out_all_margin_boxes(
    &mut self,
    page_context: &BoxStyle,
    styles: &PageStyles,
    page_box: &PageBox,
    page_count: Option<usize>,
  ) -> (Vec<PageFragment>, Vec<PageFragment>, bool) {
    let mut needs_page_count = false;
    let mut boxes: Vec<MarginBox> = styles
      .margins
      .iter()
      .filter_map(|(kind, rule)| {
        let context =
          page_context.for_page_box(declarations(&kind.default_css(), rule, MARGIN_BOX_RESET));
        let ContentValue::Items(items) = &context.style.misc1_data.content else {
          return None;
        };

        needs_page_count |= page_count.is_none()
          && items.iter().any(
            |item| matches!(item, ContentItem::Counter(counter) if &*counter.name == PAGES_COUNTER),
          );

        let place = kind.place();
        let (origin, area) = page_box.margin_area(place);
        let mut style = LayoutStyle::from_computed(&context.style, context.zoom(), false);

        style.align_content = match context.style.base_data.vertical_align {
          VerticalAlign::Keyword(VerticalAlignKeyword::Middle) => JustifyContent::Center,
          VerticalAlign::Keyword(VerticalAlignKeyword::Bottom) => JustifyContent::End,
          _ => JustifyContent::Start,
        };
        Some(MarginBox {
          place,
          decorations: Decorations::of(&style, area),
          style,
          context,
          origin,
          area,
          counters: &self.counters,
        })
      })
      .collect();
    let edges: [[f32; 3]; 4] = array::from_fn(|edge| {
      let preferred = array::from_fn(|slot| {
        boxes
          .iter()
          .find(|margin_box| margin_box.place.edge == edge && margin_box.place.slot == Some(slot))
      });
      let available = preferred
        .iter()
        .flatten()
        .next()
        .map_or(0.0, |margin_box: &&MarginBox| {
          *margin_box.place.axis.length(&margin_box.area)
        });

      edge_sizes(
        preferred.map(|margin_box| margin_box.map(MarginBox::preferred_size)),
        available,
      )
    });

    // Each box is a stacking context, painted by its `z-index`, then clockwise from the top left
    // corner, the order the rules come in.
    boxes.sort_by_key(MarginBox::z_index);

    let above = boxes.partition_point(|margin_box| margin_box.z_index() < 0);
    let fragments = |boxes: &[MarginBox]| {
      boxes
        .iter()
        .map(|margin_box| margin_box.fragment(&edges[margin_box.place.edge]))
        .collect()
    };

    (
      fragments(&boxes[..above]),
      fragments(&boxes[above..]),
      needs_page_count,
    )
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn auto(min: f32, max: f32, margin_sum: f32) -> Option<PreferredSize> {
    Some(PreferredSize {
      min: min + margin_sum,
      max: max + margin_sum,
      margin_sum,
      is_auto: true,
    })
  }

  fn fixed(size: f32) -> Option<PreferredSize> {
    Some(PreferredSize {
      min: size,
      max: size,
      margin_sum: 0.0,
      is_auto: false,
    })
  }

  /// WPT `css/css-page/margin-boxes/dimensions-003-print.html`: the space two `auto` boxes leave
  /// goes to each by its max-content size, margins included.
  #[test]
  fn two_auto_boxes_share_the_edge_by_their_max_content_sizes() {
    assert_eq!(
      edge_sizes(
        [auto(32.0, 32.0, 16.0), None, auto(16.0, 16.0, 16.0)],
        320.0
      ),
      [176.0, 0.0, 112.0]
    );
  }

  #[test]
  fn an_auto_center_box_stays_centered_between_unequal_sides() {
    let sizes = edge_sizes(
      [
        auto(100.0, 100.0, 0.0),
        auto(50.0, 50.0, 0.0),
        auto(20.0, 20.0, 0.0),
      ],
      400.0,
    );

    assert_eq!(sizes[0], sizes[2]);
    assert_eq!(sizes.iter().sum::<f32>(), 400.0);
    assert_eq!(sizes[1], 80.0);
  }

  #[test]
  fn a_lone_auto_box_takes_the_edge_and_empty_ones_split_it() {
    assert_eq!(
      edge_sizes([auto(0.0, 0.0, 0.0), None, None], 200.0),
      [200.0, 0.0, 0.0]
    );
    assert_eq!(
      edge_sizes([auto(0.0, 0.0, 0.0), None, auto(0.0, 0.0, 0.0)], 200.0),
      [100.0, 0.0, 100.0]
    );
    assert_eq!(
      edge_sizes([fixed(60.0), None, auto(10.0, 30.0, 0.0)], 200.0),
      [60.0, 0.0, 140.0]
    );
  }

  #[test]
  fn each_box_lies_in_the_margin_its_name_says() {
    let page_box = PageBox {
      size: Size::new(400.0, 300.0),
      margin: Rect {
        top: 10.0,
        right: 20.0,
        bottom: 30.0,
        left: 40.0,
      },
      ..PageBox::default()
    };
    let area = |kind: PageMarginKind| {
      let (origin, size) = page_box.margin_area(kind.place());

      (origin.x, origin.y, size.width, size.height)
    };

    assert_eq!(area(PageMarginKind::TopLeftCorner), (0.0, 0.0, 40.0, 10.0));
    assert_eq!(area(PageMarginKind::TopCenter), (40.0, 0.0, 340.0, 10.0));
    assert_eq!(
      area(PageMarginKind::RightMiddle),
      (380.0, 10.0, 20.0, 260.0)
    );
    assert_eq!(
      area(PageMarginKind::BottomRightCorner),
      (380.0, 270.0, 20.0, 30.0)
    );
    assert_eq!(area(PageMarginKind::LeftBottom), (0.0, 10.0, 40.0, 260.0));
  }

  #[test]
  fn auto_margins_take_what_a_box_leaves_and_an_over_constrained_box_leaves_the_edge() {
    let auto = LayoutLength::Auto;
    let zero = LayoutLength::Fixed(0.0);
    let resolve = |lengths, at_start_edge| {
      resolve_margin_box_margins(lengths, 20.0, 100.0, at_start_edge, [0.0, 0.0])
    };

    assert_eq!(resolve([&auto, &auto], true), [40.0, 40.0]);
    assert_eq!(resolve([&auto, &zero], true), [80.0, 0.0]);
    assert_eq!(resolve([&zero, &zero], true), [80.0, 0.0]);
    assert_eq!(resolve([&zero, &zero], false), [0.0, 80.0]);
  }
  fn base() -> PageBox {
    PageBox {
      size: Size::new(400.0, 300.0),
      margin: Rect {
        top: 10.0,
        right: 20.0,
        bottom: 10.0,
        left: 20.0,
      },
      ..PageBox::default()
    }
  }

  /// The page style the base page's margins give, as [`PageContainers::page_context`] sets them.
  fn page_style() -> LayoutStyle {
    LayoutStyle {
      margin: base().margin.map(LayoutLength::Fixed),
      ..LayoutStyle::default()
    }
  }

  #[test]
  fn a_page_without_a_size_of_its_own_keeps_its_base_box() {
    let (page_box, border_box) = PageContainers::resolve_page_box_geometry(&page_style(), base());

    assert_eq!(page_box, base());
    assert_eq!(border_box, Size::new(360.0, 280.0));
  }

  #[test]
  fn auto_margins_center_a_narrower_page_area_and_fixed_ones_resize_the_page() {
    let narrow = LayoutStyle {
      size: Size::new(LayoutLength::Fixed(300.0), LayoutLength::Auto),
      ..page_style()
    };
    let centered = LayoutStyle {
      margin: Rect {
        left: LayoutLength::Auto,
        right: LayoutLength::Auto,
        ..narrow.margin.clone()
      },
      ..narrow.clone()
    };
    let (page_box, border_box) = PageContainers::resolve_page_box_geometry(&centered, base());

    assert_eq!(border_box.width, 300.0);
    assert_eq!(page_box.size, base().size);
    assert_eq!((page_box.margin.left, page_box.margin.right), (50.0, 50.0));

    let (page_box, _) = PageContainers::resolve_page_box_geometry(&narrow, base());

    assert_eq!(page_box.size, Size::new(340.0, 300.0));
    assert_eq!((page_box.margin.left, page_box.margin.right), (20.0, 20.0));
  }

  #[test]
  fn borders_and_padding_lie_between_the_margins_and_the_page_area() {
    let style = LayoutStyle {
      border: Rect {
        top: 4.0,
        right: 4.0,
        bottom: 4.0,
        left: 4.0,
      },
      padding: Rect {
        top: LayoutLength::Fixed(12.0),
        right: LayoutLength::Percent(0.1),
        bottom: LayoutLength::Fixed(12.0),
        left: LayoutLength::Percent(0.1),
      },
      ..page_style()
    };
    let (page_box, border_box) = PageContainers::resolve_page_box_geometry(&style, base());

    assert_eq!(border_box, Size::new(360.0, 280.0));
    assert_eq!(page_box.padding.left, 40.0);
    assert_eq!(page_box.area(), Size::new(272.0, 248.0));
    assert_eq!(page_box.area_origin(), Point::new(64.0, 26.0));
  }

  #[test]
  fn a_style_that_leaves_no_page_area_is_ignored() {
    let style = LayoutStyle {
      padding: Rect {
        top: LayoutLength::Fixed(200.0),
        right: LayoutLength::Fixed(0.0),
        bottom: LayoutLength::Fixed(200.0),
        left: LayoutLength::Fixed(0.0),
      },
      ..page_style()
    };

    assert_eq!(
      PageContainers::resolve_page_box_geometry(&style, base()).0,
      base()
    );
  }
}
