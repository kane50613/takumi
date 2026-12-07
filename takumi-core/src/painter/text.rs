//! A block's inline text, painted after Blink's `TextFragmentPainter` in the order
//! [css-text-decor-3](https://drafts.csswg.org/css-text-decor-3/#painting-order) gives, one text
//! fragment at a time: the text's shadows, the underlines and overlines with their shadows, the
//! text, then the line-throughs with theirs.

use std::ptr;

use super::{
  BoxBorderPainter, BoxFrame, FillShape, PaintDevice, PaintRole, SnappedBox, StrokeStyle,
  background::{BackgroundClipArea, BoxBackground},
};
use crate::{
  Cache,
  context::RenderContext,
  font_style::SizedFontStyle,
  geometry::{ComputedLayout, Point, Size},
  layout::{
    inline::{
      DecorationLine, DecorationLink, FragmentBackground, InlineBackgroundFragment,
      InlineOutlineRect, InlineRunLayout, OutlineIsland, PositionedInlineRun, ProcessedInlineSpan,
    },
    list_marker::{DisclosureOrientation, SymbolMarker, SymbolShape},
    tree::RenderNode,
  },
  shadow::SizedShadow,
  style::{Affine, BackgroundClip, Color, SpacePair},
};

/// What a device fills a run's glyphs with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlyphFill {
  /// The run's own paint: its colour or the font's colour layers, faux bold, and
  /// `-webkit-text-stroke`.
  Text,
  /// The glyphs and their stroke in opaque black, colour glyphs by their alpha, for a
  /// [`GlyphDevice::fill_text_clip`] mask.
  Mask,
}

/// A device that can also draw text: glyph runs, and the shadows text and its decorations cast.
pub trait GlyphDevice: PaintDevice {
  /// Paints only the shadow of what is drawn until the matching [`GlyphDevice::end_shadow`]:
  /// each draw moved by the shadow's offset, filled with its colour, and blurred.
  fn begin_shadow(&mut self, shadow: &SizedShadow);

  /// Stops painting shadows.
  fn end_shadow(&mut self);

  /// Draws `run`'s glyphs in the block at `frame`, filled as `fill` says.
  fn draw_glyph_run(
    &mut self,
    run: &PositionedInlineRun,
    style: &SizedFontStyle,
    fill: GlyphFill,
    frame: BoxFrame,
  );

  /// Paints `background`'s `background-image` layers, clipped to `clip` under `transform`.
  fn fill_background_layers(
    &mut self,
    background: &StripBackground<'_>,
    clip: &FillShape,
    transform: Affine,
  );

  /// Fills `clip` with `background` where `mask` draws, as Blink's `PaintFillLayerTextFillBox`.
  fn fill_text_clip(
    &mut self,
    background: &StripBackground<'_>,
    clip: &FillShape,
    transform: Affine,
    mask: &mut dyn FnMut(&mut dyn GlyphDevice),
  );
}

/// A background laid over a strip: an inline span's over the strip its fragments would make on
/// one line, or a box's over its border box.
pub struct StripBackground<'a> {
  /// The span or box.
  pub node: &'a RenderNode,
  /// The context it paints under, which holds the sizing and transform the box paints with.
  pub context: &'a RenderContext,
  /// Unique among the backgrounds one device paints.
  pub id: usize,
  /// Its background.
  pub background: BoxBackground<'a>,
  /// The strip, placed in the block.
  pub strip: BoxFrame,
}

impl StripBackground<'_> {
  /// Fills `clip` under `transform` with the colour, then the layers.
  pub fn fill(&self, clip: &FillShape, transform: Affine, device: &mut dyn GlyphDevice) {
    if let Some(color) = self.background.color {
      device.fill_shape(clip, color, transform);
    }
    if !self.background.layers.is_empty() {
      device.fill_background_layers(self, clip, transform);
    }
  }
}

/// A run as the paint passes see it.
struct PaintedRun<'r> {
  run: &'r PositionedInlineRun,
  decorations: Vec<DecorationLine>,
  style: &'r SizedFontStyle<'r>,
  /// The spans around the run, innermost first.
  chain: Option<&'r DecorationLink<'r>>,
  /// The run's baseline in the block's border box.
  baseline: f32,
}

/// Some of an inline layout's lines: the runs, span backgrounds, and outline rects on them.
pub struct InlineLines<'l> {
  cache: &'l Cache,
  runs: Vec<&'l PositionedInlineRun>,
  background_fragments: Vec<&'l InlineBackgroundFragment<'l>>,
  outline_rects: Vec<InlineOutlineRect>,
}

/// Where an item of a line sits, in its block's border box: the line's baseline and box, and the
/// item's top and bottom.
#[derive(Clone, Copy)]
pub struct LineItem {
  /// The baseline of the line holding it.
  pub baseline: f32,
  /// Its top.
  pub top: f32,
  /// Its bottom.
  pub bottom: f32,
  /// The top and bottom of the line box holding it.
  pub line: (f32, f32),
}

impl LineItem {
  /// `run`'s glyphs in the block at `layout`, between its ascent and descent, or `None` when it
  /// has none.
  pub fn of_run(run: &PositionedInlineRun, layout: ComputedLayout) -> Option<Self> {
    let shaped = &run.glyph_run;
    let offset = run.glyph_offset(layout).y;
    let baseline = offset + shaped.glyphs.first()?.y;
    let (line_top, line_bottom) = run.line_box;

    Some(Self {
      baseline,
      top: baseline - shaped.metrics.ascent,
      bottom: baseline + shaped.metrics.descent,
      line: (offset + line_top, offset + line_bottom),
    })
  }

  /// An item spanning `top` to `bottom` on the line with `baseline`, its own extent standing in
  /// for the line box.
  pub fn spanning(baseline: f32, top: f32, bottom: f32) -> Self {
    Self {
      baseline,
      top,
      bottom,
      line: (top, bottom),
    }
  }

  /// The item with its block's border box moved down by `y`.
  pub fn below(self, y: f32) -> Self {
    Self {
      baseline: self.baseline + y,
      top: self.top + y,
      bottom: self.bottom + y,
      line: (self.line.0 + y, self.line.1 + y),
    }
  }
}

impl InlineRunLayout<'_> {
  /// The runs, span backgrounds and outline rects of the block at `layout` that `keep` accepts, as
  /// a page keeps the items it shows.
  pub fn lines(&self, layout: ComputedLayout, keep: impl Fn(LineItem) -> bool) -> InlineLines<'_> {
    InlineLines {
      cache: &self.cache,
      runs: self
        .runs
        .iter()
        .filter(|run| LineItem::of_run(run, layout).is_none_or(&keep))
        .collect(),
      background_fragments: self
        .background_fragments
        .iter()
        .filter(|fragment| {
          keep(LineItem::spanning(
            fragment.baseline,
            fragment.y,
            fragment.y + fragment.height,
          ))
        })
        .collect(),
      outline_rects: self
        .outline_rects
        .iter()
        .copied()
        .filter(|rect| {
          keep(LineItem::spanning(
            rect.y + rect.height / 2.0,
            rect.y,
            rect.y + rect.height,
          ))
        })
        .collect(),
    }
  }
}

impl InlineLines<'_> {
  /// The items the layer of the span `layer` among `spans` paints, or the block itself for
  /// `None`: those whose innermost span painting as a layer of its own is that one.
  pub fn in_layer(mut self, spans: &[ProcessedInlineSpan<'_>], layer: Option<usize>) -> Self {
    self
      .runs
      .retain(|run| run.span_chain(spans).and_then(DecorationLink::layer) == layer);
    self
      .background_fragments
      .retain(|fragment| fragment.link.layer() == layer);
    self.outline_rects.retain(|rect| rect.layer == layer);
    self
  }

  /// The runs on these lines, in visual order.
  pub fn runs(&self) -> &[&PositionedInlineRun] {
    &self.runs
  }

  /// Paints the text of the block at `frame`: span backgrounds, every shadow before any glyph, as
  /// css-text-decor-3 asks, then outlines.
  pub fn paint(
    &self,
    spans: &[ProcessedInlineSpan<'_>],
    style: &SizedFontStyle,
    frame: BoxFrame,
    device: &mut dyn GlyphDevice,
  ) {
    let runs = self.painted_runs(spans, style, frame, device, None);

    for fragment in &self.background_fragments {
      Self::paint_fragment(fragment, &runs, frame, device);
    }

    Self::paint_runs(&self.outline_rects, &runs, frame, device);
  }

  /// The span fragments that paint a background or a border, in paint order.
  pub fn background_fragments(&self) -> &[&InlineBackgroundFragment<'_>] {
    &self.background_fragments
  }

  /// Paints one span's background and border on `fragment`, which [`Self::background_fragments`]
  /// lists.
  pub fn paint_background(
    &self,
    fragment: &InlineBackgroundFragment,
    spans: &[ProcessedInlineSpan<'_>],
    style: &SizedFontStyle,
    frame: BoxFrame,
    device: &mut dyn GlyphDevice,
  ) {
    // Only a background clipped to the text paints through the runs, and only through the ones
    // inside the fragment.
    let runs = if fragment
      .background
      .is_some_and(|background| background.clips_text())
    {
      self.painted_runs(spans, style, frame, device, Some(fragment))
    } else {
      Vec::new()
    };

    Self::paint_fragment(fragment, &runs, frame, device);
  }

  /// Paints `fragment`'s background, then its border.
  fn paint_fragment(
    fragment: &InlineBackgroundFragment,
    runs: &[PaintedRun],
    frame: BoxFrame,
    device: &mut dyn GlyphDevice,
  ) {
    if let Some(background) = &fragment.background {
      background.paint(fragment, frame, runs, device);
    }

    let snapped = fragment.snapped_box();

    device.set_role(PaintRole::Border);
    BoxBorderPainter::new(&fragment.border, snapped.size()).paint(
      Point {
        x: frame.origin.x + fragment.x,
        y: frame.origin.y + fragment.y,
      } + snapped.offset(),
      device,
    );
  }

  /// Paints the text of the block at `frame`, shadows then glyphs, and its outlines, without the
  /// span backgrounds.
  pub fn paint_glyphs(
    &self,
    spans: &[ProcessedInlineSpan<'_>],
    style: &SizedFontStyle,
    frame: BoxFrame,
    device: &mut dyn GlyphDevice,
  ) {
    let runs = self.painted_runs(spans, style, frame, device, None);

    Self::paint_runs(&self.outline_rects, &runs, frame, device);
  }

  /// Paints `runs` a text fragment at a time, then the outline islands of `outline_rects`.
  fn paint_runs(
    outline_rects: &[InlineOutlineRect],
    runs: &[PaintedRun],
    frame: BoxFrame,
    device: &mut dyn GlyphDevice,
  ) {
    for fragment in runs.chunk_by(PaintedRun::shares_fragment) {
      PaintedRun::paint_fragment(fragment, frame, device);
    }

    for island in OutlineIsland::of(outline_rects) {
      island.paint(frame.origin, device);
    }
  }
}

impl InlineLines<'_> {
  /// Paints the glyphs and decorations of the visible runs of the block at `frame` into a
  /// [`GlyphDevice::fill_text_clip`] mask.
  pub fn paint_mask(
    &self,
    spans: &[ProcessedInlineSpan<'_>],
    style: &SizedFontStyle,
    frame: BoxFrame,
    device: &mut dyn GlyphDevice,
  ) {
    for painted in self.painted_runs(spans, style, frame, device, None) {
      painted.paint_mask(frame, device);
    }
  }

  /// The runs that paint, `visibility: hidden` ones left out, each in its span's style or `style`.
  /// With `within`, only the runs that lie in that fragment, left out before their decorations are
  /// built.
  fn painted_runs<'r>(
    &'r self,
    spans: &'r [ProcessedInlineSpan<'_>],
    style: &'r SizedFontStyle,
    frame: BoxFrame,
    device: &dyn GlyphDevice,
    within: Option<&InlineBackgroundFragment>,
  ) -> Vec<PaintedRun<'r>> {
    let at = frame.translation();
    let device_transform = device.transform();

    self
      .runs
      .iter()
      .filter_map(|&run| {
        let style = run.style(spans).unwrap_or(style);

        // A run of `visibility: hidden` text keeps its place on the line but paints nothing.
        if !style.parent.is_visible() {
          return None;
        }

        let chain = run.span_chain(spans);
        let baseline = run.glyph_offset(frame.layout).y + run.glyph_run.baseline;

        if within.is_some_and(|fragment| !PaintedRun::lies_within(chain, baseline, fragment)) {
          return None;
        }

        Some(PaintedRun {
          run,
          decorations: run.decorations(self.cache, frame.layout, at, device_transform),
          style,
          chain,
          baseline,
        })
      })
      .collect()
  }
}

impl<'c> FragmentBackground<'c> {
  /// Whether the span's background shows only through its text.
  fn clips_text(&self) -> bool {
    self.node.context.style.background_data.background_clip == BackgroundClip::Text
  }

  /// The span's background on `fragment` of the block at `frame`.
  fn background(
    &self,
    fragment: &InlineBackgroundFragment,
    frame: BoxFrame,
  ) -> StripBackground<'c> {
    StripBackground {
      node: self.node,
      context: &self.node.context,
      id: fragment.link.decoration.id,
      background: BoxBackground::new(
        &self.node.context,
        self.strip,
        fragment.border,
        self.node.context.paint_offset() + self.strip_origin,
      ),
      strip: BoxFrame::new(self.strip, frame.origin + self.strip_origin),
    }
  }

  /// Paints a span's background on `fragment`, as Blink's `BoxPainterBase::PaintFillLayers`.
  fn paint(
    &self,
    fragment: &InlineBackgroundFragment,
    frame: BoxFrame,
    runs: &[PaintedRun],
    device: &mut dyn GlyphDevice,
  ) {
    let context = &self.node.context;
    let snapped = fragment.snapped_box();
    let at = frame.origin + self.fragment.location + snapped.offset();
    let transform = Affine::translation(at.x, at.y);
    let background = self.background(fragment, frame);

    device.set_role(PaintRole::InlineBackground);

    if self.clips_text() {
      device.fill_text_clip(
        &background,
        &FillShape::Rect(snapped.size()),
        transform,
        &mut |mask| {
          for painted in runs.iter().filter(|painted| painted.lies_in(fragment)) {
            painted.paint_mask(frame, mask);
          }
        },
      );
      return;
    }

    if let Some(clip) = BackgroundClipArea::new(context, self.fragment, fragment.border, &snapped)
      .shape(snapped.size())
    {
      background.fill(&clip, transform, device);
    }
  }
}

impl PositionedInlineRun {
  /// The style of the span the run came from, when it came from one.
  pub(crate) fn style<'s>(
    &self,
    spans: &'s [ProcessedInlineSpan<'_>],
  ) -> Option<&'s SizedFontStyle<'s>> {
    let span_id = self.glyph_run.brush.source_span_id?;

    match spans.get(span_id as usize)? {
      ProcessedInlineSpan::Text { style, .. } => Some(style),
      _ => None,
    }
  }

  /// The spans around the run, innermost first.
  pub(crate) fn span_chain<'s, 'c>(
    &self,
    spans: &'s [ProcessedInlineSpan<'c>],
  ) -> Option<&'s DecorationLink<'c>> {
    spans
      .get(self.glyph_run.brush.source_span_id? as usize)?
      .chain()
  }
}

impl PaintedRun<'_> {
  /// Whether the run sits inside `fragment`: within its span, on its line.
  fn lies_in(&self, fragment: &InlineBackgroundFragment) -> bool {
    Self::lies_within(self.chain, self.baseline, fragment)
  }

  /// Whether a run around `chain` with its baseline at `baseline` sits inside `fragment`.
  fn lies_within(
    chain: Option<&DecorationLink>,
    baseline: f32,
    fragment: &InlineBackgroundFragment,
  ) -> bool {
    chain.is_some_and(|chain| {
      chain
        .ancestors()
        .any(|link| link.decoration.id == fragment.link.decoration.id)
    }) && (fragment.y..=fragment.y + fragment.height).contains(&baseline)
  }

  /// Paints the run's glyphs and decorations into a `background-clip: text` mask, as Blink's
  /// `kTextClip` phase does: in black, without shadows or opacity.
  fn paint_mask(&self, frame: BoxFrame, device: &mut dyn GlyphDevice) {
    if let Some(symbol_marker) = self.run.glyph_run.symbol_marker {
      return symbol_marker.paint(self.run, Color::black(), frame, device);
    }

    for decoration in &self.decorations {
      decoration.paint_mask(device);
    }
    device.draw_glyph_run(self.run, self.style, GlyphFill::Mask, frame);
  }

  /// Whether `next` paints in the same Blink text fragment as `self`: the same span on the same
  /// line, at the same `text-fit` scale.
  fn shares_fragment(&self, next: &Self) -> bool {
    ptr::eq(self.style, next.style)
      && self.run.line_box == next.run.line_box
      && self.run.line_scale.scale == next.run.line_scale.scale
  }

  /// Paints the runs of one text fragment in the order of Blink's `TextFragmentPainter::Paint`:
  /// every glyph shadow (`PaintOriginatingShadow`), the underlines and overlines with their
  /// shadows (`PaintExceptLineThrough`), the glyphs, then the line-throughs with theirs
  /// (`PaintOnlyLineThrough`). Each set of lines casts each shadow from one layer
  /// (`PaintWithTextShadow`).
  fn paint_fragment(runs: &[Self], frame: BoxFrame, device: &mut dyn GlyphDevice) {
    let Some(first) = runs.first() else {
      return;
    };
    let scale = first.run.line_scale.scale;

    // Blink paints a scaled line's glyphs, shadows included, through `text-fit`'s scale, and its
    // decorations outside it.
    for shadow in first.style.painted_text_shadows() {
      device.set_role(PaintRole::TextShadow);
      device.begin_shadow(&shadow.scaled(scale));

      for painted in runs {
        painted.paint_glyph_shadow(frame, device);
      }

      device.end_shadow();
    }

    for over in [false, true] {
      let has_lines = runs.iter().any(|painted| painted.has_lines(over));

      for shadow in first.style.painted_text_shadows().filter(|_| has_lines) {
        device.set_role(PaintRole::TextShadow);
        device.begin_shadow(shadow);

        for painted in runs {
          painted.paint_lines(over, device);
        }

        device.end_shadow();
      }

      for painted in runs {
        device.set_role(PaintRole::TextDecoration);
        painted.paint_lines(over, device);
      }

      if !over {
        for painted in runs {
          painted.paint(frame, device);
        }
      }
    }
  }

  /// Paints the run's glyphs, or its symbol marker's shape alone.
  fn paint(&self, frame: BoxFrame, device: &mut dyn GlyphDevice) {
    let PaintedRun { run, style, .. } = self;

    device.set_role(PaintRole::Text);

    // Blink's `TextFragmentPainter::Paint` paints a symbol marker's shape alone: no shadow, no
    // decoration.
    if let Some(symbol_marker) = run.glyph_run.symbol_marker {
      symbol_marker.paint(run, run.glyph_run.brush.color, frame, device);
      return;
    }

    device.draw_glyph_run(run, style, GlyphFill::Text, frame);
  }

  /// Draws the run's glyphs into the open shadow.
  fn paint_glyph_shadow(&self, frame: BoxFrame, device: &mut dyn GlyphDevice) {
    if self.run.glyph_run.symbol_marker.is_none() {
      device.draw_glyph_run(self.run, self.style, GlyphFill::Text, frame);
    }
  }

  /// The run's line-throughs when `over`, or else its underlines and overlines, none for a
  /// symbol marker.
  fn lines(&self, over: bool) -> impl Iterator<Item = &DecorationLine> {
    self.decorations.iter().filter(move |decoration| {
      self.run.glyph_run.symbol_marker.is_none() && decoration.over == over
    })
  }

  fn has_lines(&self, over: bool) -> bool {
    self.lines(over).next().is_some()
  }

  /// Draws the run's line-throughs when `over`, or else its underlines and overlines.
  fn paint_lines(&self, over: bool, device: &mut dyn GlyphDevice) {
    for decoration in self.lines(over) {
      decoration.paint(device);
    }
  }
}

impl SymbolMarker {
  /// Blink's `TextFragmentPainter::PaintSymbol`: paints `run`'s marker in the block at `frame`.
  fn paint(
    self,
    run: &PositionedInlineRun,
    color: Color,
    frame: BoxFrame,
    device: &mut dyn GlyphDevice,
  ) {
    let shaped = &run.glyph_run;
    let origin = run.glyph_offset(frame.layout)
      + Point {
        x: shaped.offset + self.offset.x,
        y: shaped.baseline + self.offset.y,
      };
    let size = Size {
      width: self.side,
      height: self.side,
    };
    let local = run.transform(frame.translation());
    let snapped = SnappedBox::new(run.paint_offset + origin, size);
    let snapped_origin = origin + snapped.offset();
    let snapped_size = snapped.size();
    let at_snapped = local * Affine::translation(snapped_origin.x, snapped_origin.y);
    let ellipse = FillShape::Ellipse {
      center: Point {
        x: snapped_size.width / 2.0,
        y: snapped_size.height / 2.0,
      },
      radius: SpacePair {
        x: snapped_size.width / 2.0,
        y: snapped_size.height / 2.0,
      },
    };

    match self.shape {
      SymbolShape::Disc => device.fill_shape(&ellipse, color, at_snapped),
      SymbolShape::Circle => device.stroke_shape(
        &ellipse,
        &StrokeStyle {
          color,
          width: 1.0,
          dash: None,
          round_cap: false,
        },
        at_snapped,
      ),
      SymbolShape::Square => device.fill_shape(&FillShape::Rect(snapped_size), color, at_snapped),
      // Blink's `GetCanonicalDisclosurePath` fills the rect before it snaps.
      SymbolShape::Disclosure(orientation) => device.fill_shape(
        &FillShape::polygons([orientation.unit_points().map(|point| Point {
          x: point.x * size.width,
          y: point.y * size.height,
        })]),
        color,
        local * Affine::translation(origin.x, origin.y),
      ),
    }
  }
}

impl DisclosureOrientation {
  /// Blink's `GetDisclosurePathPoints`: the triangle's corners in a unit square.
  fn unit_points(self) -> [Point<f32>; 3] {
    let corners = match self {
      Self::Left => [(1.0, 0.0), (0.14, 0.5), (1.0, 1.0)],
      Self::Right => [(0.0, 0.0), (0.86, 0.5), (0.0, 1.0)],
      Self::Down => [(0.0, 0.07), (0.5, 0.93), (1.0, 0.07)],
    };

    corners.map(|(x, y)| Point { x, y })
  }
}

impl InlineBackgroundFragment<'_> {
  /// The fragment's border box pixel-snapped where its span paints.
  fn snapped_box(&self) -> SnappedBox {
    SnappedBox::new(
      self.owner().context.paint_offset()
        + Point {
          x: self.x,
          y: self.y,
        },
      Size {
        width: self.width,
        height: self.height,
      },
    )
  }
}
