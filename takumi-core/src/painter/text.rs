//! A block's inline text, painted after Blink's `TextFragmentPainter` in the order
//! [css-text-decor-3](https://drafts.csswg.org/css-text-decor-3/#painting-order) gives: shadows,
//! underlines and overlines, text, then line-through.

use super::{
  BoxBorderPainter, BoxFrame, FillShape, PaintDevice, PaintRole, PaintedInline, SnappedBox,
  StrokeStyle,
  background::{BackgroundClipArea, BoxBackground},
};
use crate::{
  Cache,
  context::BoxStyle,
  geometry::{ComputedLayout, Point, Size},
  layout::{
    inline::{DecorationLine, ImageGlyph, InlineBackgroundFragment, TextFragment},
    list_marker::{DisclosureOrientation, SymbolMarker, SymbolShape},
    tree::BoxRef,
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

  /// Draws `glyph`'s image stretched over `size` at the origin of `transform`, for a grapheme
  /// cluster the render draws as an image. Under a shadow it casts the image's alpha.
  /// A mask fill draws only the image's alpha.
  fn draw_image_glyph(
    &mut self,
    glyph: &ImageGlyph,
    size: Size<f32>,
    fill: GlyphFill,
    transform: Affine,
  );

  /// Writes `run`'s text for selection and search without painting it, under the image an image
  /// glyph draws in its place.
  fn write_hidden_text(&mut self, _run: &TextFragment<'_>, _frame: BoxFrame) {}

  /// Draws `run`'s glyphs in the block at `frame`, filled as `fill` says.
  fn draw_glyph_run(&mut self, run: &TextFragment<'_>, fill: GlyphFill, frame: BoxFrame);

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
  pub node: BoxRef<'a>,
  /// The context it paints under, which holds the sizing and transform the box paints with.
  pub context: &'a BoxStyle,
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
  run: &'r TextFragment<'r>,
  decorations: Vec<DecorationLine>,
}

/// A pass over a line's runs, and which of their pieces it draws.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RunPass {
  /// Decorations and glyphs themselves.
  Proper,
  /// The shadow of decorations and glyphs.
  Shadow,
  /// The shadow of decorations alone.
  DecorationShadow,
  /// The shadow of glyphs alone.
  GlyphShadow,
}

impl RunPass {
  fn paints_decorations(self) -> bool {
    self != Self::GlyphShadow
  }

  fn paints_glyphs(self) -> bool {
    self != Self::DecorationShadow
  }
}

/// Some of an inline layout's lines: the runs and span backgrounds on them.
pub struct InlineLines<'l> {
  cache: &'l Cache,
  runs: Vec<TextFragment<'l>>,
  background_fragments: Vec<&'l InlineBackgroundFragment<'l>>,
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
  pub fn of_run(run: &TextFragment<'_>, layout: ComputedLayout) -> Option<Self> {
    let offset = layout.content_box_offset().y;
    let baseline = offset + run.glyphs().next()?.y;
    let (line_top, line_bottom) = run.line_box;

    Some(Self {
      baseline,
      top: baseline - run.metrics.ascent,
      bottom: baseline + run.metrics.descent,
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

impl PaintedInline<'_> {
  /// Paints what the box paints of the content on lines `keep` accepts, the box at `origin`.
  pub fn paint_filtered(
    &self,
    origin: Point<f32>,
    keep: impl Fn(LineItem) -> bool,
    device: &mut dyn GlyphDevice,
  ) {
    let frame = self.frame(origin);

    if self.backgrounds.is_empty()
      && let Some(run) = self
        .items
        .single_run(self.node, self.layer, self.layout.location)
    {
      if LineItem::of_run(&run, self.layout).is_none_or(&keep) && run.style.parent.is_visible() {
        let cache = self.node.context.resources.cache();
        let painted = [PaintedRun {
          run: &run,
          decorations: run.decorations(
            cache,
            frame.layout,
            frame.translation(),
            device.transform(),
          ),
        }];

        InlineLines::paint_runs(&painted, frame, device);
      }
      return;
    }

    self.lines(keep).paint(frame, device);
  }

  /// Every run of the block, whichever layer paints it.
  pub(super) fn all_lines(&self) -> InlineLines<'_> {
    self.lines_of(self.items.runs(self.node, self.layout.location), |_| true)
  }

  /// `runs` and the span backgrounds of the box that `keep` accepts, as a page keeps the items it
  /// shows.
  pub(super) fn lines_of<'a>(
    &'a self,
    runs: impl Iterator<Item = TextFragment<'a>>,
    keep: impl Fn(LineItem) -> bool,
  ) -> InlineLines<'a> {
    let layout = self.layout;

    InlineLines {
      cache: self.node.context.resources.cache(),
      runs: runs
        .filter(|run| LineItem::of_run(run, layout).is_none_or(&keep))
        .collect(),
      background_fragments: self
        .backgrounds
        .iter()
        .filter(|fragment| {
          keep(LineItem::spanning(
            fragment.baseline,
            fragment.layout.location.y,
            fragment.layout.location.y + fragment.layout.size.height,
          ))
        })
        .collect(),
    }
  }
}

impl InlineLines<'_> {
  /// The runs on these lines, in visual order.
  pub fn runs(&self) -> &[TextFragment<'_>] {
    &self.runs
  }

  /// Paints the text of the block at `frame`: span backgrounds, then every shadow before any
  /// glyph, as css-text-decor-3 asks.
  pub fn paint(&self, frame: BoxFrame, device: &mut dyn GlyphDevice) {
    let runs = self.painted_runs(frame, device, None);

    for fragment in &self.background_fragments {
      Self::paint_fragment(fragment, &runs, frame, device);
    }

    Self::paint_runs(&runs, frame, device);
  }

  #[cfg(feature = "paint-tree")]
  /// The span fragments that paint a background or a border, in paint order.
  pub(crate) fn background_fragments(&self) -> &[&InlineBackgroundFragment<'_>] {
    &self.background_fragments
  }

  /// Paints one span's background and border on `fragment`, which `background_fragments`
  /// lists.
  pub fn paint_background(
    &self,
    fragment: &InlineBackgroundFragment,
    frame: BoxFrame,
    device: &mut dyn GlyphDevice,
  ) {
    // Only a background clipped to the text paints through the runs, and only through the ones
    // inside the fragment.
    let runs = if fragment.strip.is_some() && fragment.clips_text() {
      self.painted_runs(frame, device, Some(fragment))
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
    let snapped = fragment.snapped_box(frame.layout.location);
    let origin = frame.origin + fragment.layout.location + snapped.offset();

    if let Some(strip) = fragment.strip {
      fragment.paint_background(strip, (&snapped, origin), frame, runs, device);
    }

    device.set_role(PaintRole::Border);
    BoxBorderPainter::new(&fragment.border, snapped.size()).paint(origin, device);
  }

  #[cfg(feature = "paint-tree")]
  /// Paints the text of the block at `frame`, shadows then glyphs, without the span backgrounds.
  pub(crate) fn paint_glyphs(&self, frame: BoxFrame, device: &mut dyn GlyphDevice) {
    let runs = self.painted_runs(frame, device, None);

    Self::paint_runs(&runs, frame, device);
  }

  /// Paints `runs`' shadows, then their glyphs.
  fn paint_runs(runs: &[PaintedRun], frame: BoxFrame, device: &mut dyn GlyphDevice) {
    // Neighbouring runs that cast the same shadows at the same `text-fit` scale share each shadow
    // pass, so the passes stay as few as the element's distinct `text-shadow` lists.
    for batch in runs.chunk_by(|left, right| {
      left.run.line_scale.scale == right.run.line_scale.scale
        && left
          .run
          .style
          .painted_text_shadows()
          .eq(right.run.style.painted_text_shadows())
    }) {
      let Some(first) = batch.first() else {
        continue;
      };
      let scale = first.run.line_scale.scale;

      let commands = batch.iter().map(PaintedRun::commands).sum::<u64>();
      for shadow in first.run.style.painted_text_shadows() {
        if !first.run.node.context.resources.paint(commands) {
          break;
        }
        device.set_role(PaintRole::TextShadow);

        // Blink paints a scaled line's glyphs, shadows included, through `text-fit`'s scale, and
        // its decorations outside it.
        let passes: &[(SizedShadow, RunPass)] = if scale == 1.0 {
          &[(*shadow, RunPass::Shadow)]
        } else {
          &[
            (*shadow, RunPass::DecorationShadow),
            (shadow.scaled(scale), RunPass::GlyphShadow),
          ]
        };

        for (shadow, pass) in passes {
          device.begin_shadow(shadow);

          for painted in batch {
            painted.paint(GlyphFill::Text, frame, *pass, device);
          }

          device.end_shadow();
        }
      }
    }

    for painted in runs {
      if !painted.run.node.context.resources.paint(painted.commands()) {
        break;
      }
      painted.paint(GlyphFill::Text, frame, RunPass::Proper, device);
    }
  }
}

impl InlineLines<'_> {
  /// Paints the glyphs and decorations of the visible runs of the block at `frame` into a
  /// [`GlyphDevice::fill_text_clip`] mask.
  pub(crate) fn paint_mask(&self, frame: BoxFrame, device: &mut dyn GlyphDevice) {
    for painted in self.painted_runs(frame, device, None) {
      painted.paint_mask(frame, device);
    }
  }

  /// The runs that paint, `visibility: hidden` ones left out.
  /// With `within`, only the runs that lie in that fragment, left out before their decorations are
  /// built.
  fn painted_runs<'r>(
    &'r self,
    frame: BoxFrame,
    device: &dyn GlyphDevice,
    within: Option<&InlineBackgroundFragment>,
  ) -> Vec<PaintedRun<'r>> {
    let at = frame.translation();
    let device_transform = device.transform();

    self
      .runs
      .iter()
      .filter_map(|run| {
        let style = &run.style;

        // A run of `visibility: hidden` text keeps its place on the line but paints nothing.
        if !style.parent.is_visible() {
          return None;
        }

        if within.is_some_and(|fragment| !run.lies_in(fragment)) {
          return None;
        }

        Some(PaintedRun {
          run,
          decorations: run.decorations(self.cache, frame.layout, at, device_transform),
        })
      })
      .collect()
  }
}

impl InlineBackgroundFragment<'_> {
  /// The fragment's border box pixel-snapped where its span paints.
  fn snapped_box(&self, offset: Point<f32>) -> SnappedBox {
    SnappedBox::new(offset + self.layout.location, self.layout.size)
  }

  /// Whether the span's background shows only through its text.
  fn clips_text(&self) -> bool {
    self.owner.context.style.background_data.background_clip == BackgroundClip::Text
  }

  /// Paints the span's background, laid over `strip`, in the fragment's `snapped` box at `at`, as
  /// Blink's `BoxPainterBase::PaintFillLayers`.
  fn paint_background(
    &self,
    strip: ComputedLayout,
    (snapped, at): (&SnappedBox, Point<f32>),
    frame: BoxFrame,
    runs: &[PaintedRun],
    device: &mut dyn GlyphDevice,
  ) {
    let context = &self.owner.get().context;
    let transform = Affine::translation(at.x, at.y);
    let background = StripBackground {
      node: self.owner,
      context,
      background: BoxBackground::new(
        context,
        strip,
        self.border,
        frame.layout.location + strip.location,
      ),
      strip: BoxFrame::new(strip, frame.origin + strip.location),
    };

    device.set_role(PaintRole::InlineBackground);

    if self.clips_text() {
      device.fill_text_clip(
        &background,
        &FillShape::Rect(snapped.size()),
        transform,
        &mut |mask| {
          for painted in runs.iter().filter(|painted| painted.run.lies_in(self)) {
            painted.paint_mask(frame, mask);
          }
        },
      );
      return;
    }

    if let Some(clip) =
      BackgroundClipArea::new(context, self.layout, self.border, snapped).shape(snapped.size())
    {
      background.fill(&clip, transform, device);
    }
  }
}

impl TextFragment<'_> {
  fn lies_in(&self, fragment: &InlineBackgroundFragment) -> bool {
    self.line_box == fragment.line_box
      && self
        .block
        .inline_ancestors_up(self.owner)
        .any(|node| node == fragment.owner)
  }
}

impl PaintedRun<'_> {
  fn commands(&self) -> u64 {
    self.run.glyphs().len().max(1) as u64 + self.decorations.len() as u64
  }

  /// Paints the run's glyphs and decorations into a `background-clip: text` mask, as Blink's
  /// `kTextClip` phase does: in black, without shadows or opacity.
  fn paint_mask(&self, frame: BoxFrame, device: &mut dyn GlyphDevice) {
    if !self.run.node.context.resources.paint(self.commands()) {
      return;
    }
    if let Some(symbol_marker) = self.run.symbol_marker {
      return symbol_marker.paint(self.run, Color::black(), frame, device);
    }

    for decoration in &self.decorations {
      decoration.paint_mask(device);
    }
    match &self.run.image_glyph {
      Some(glyph) => paint_image_glyph(self.run, glyph, GlyphFill::Mask, frame, device),
      None => device.draw_glyph_run(self.run, GlyphFill::Mask, frame),
    }
  }

  /// Paints what `pass` draws of the run: underline and overline, glyphs, then line-through.
  fn paint(&self, fill: GlyphFill, frame: BoxFrame, pass: RunPass, device: &mut dyn GlyphDevice) {
    let PaintedRun { run, decorations } = self;
    let shadow_pass = pass != RunPass::Proper;
    let paints_decorations = pass.paints_decorations();

    // Blink's `TextFragmentPainter::Paint` paints a symbol marker's shape alone: no shadow, no
    // decoration.
    if let Some(symbol_marker) = run.symbol_marker {
      if !shadow_pass {
        device.set_role(PaintRole::Text);
        symbol_marker.paint(run, run.style.color, frame, device);
      }
      return;
    }

    if paints_decorations {
      if !shadow_pass {
        device.set_role(PaintRole::TextDecoration);
      }
      for decoration in decorations.iter().filter(|decoration| !decoration.over) {
        decoration.paint(device);
      }
    }

    if pass.paints_glyphs() {
      if !shadow_pass {
        device.set_role(PaintRole::Text);
      }
      match &run.image_glyph {
        Some(glyph) => {
          paint_image_glyph(run, glyph, fill, frame, device);
          if !shadow_pass {
            device.write_hidden_text(run, frame);
          }
        }
        None => device.draw_glyph_run(run, fill, frame),
      }
    }

    if paints_decorations {
      if !shadow_pass {
        device.set_role(PaintRole::TextDecoration);
      }
      for decoration in decorations.iter().filter(|decoration| decoration.over) {
        decoration.paint(device);
      }
    }
  }
}

/// Paints the image of `run`, a grapheme cluster the render draws as an image, placed from the pen
/// on the baseline at the start of its space, which also holds its letter spacing.
fn paint_image_glyph(
  run: &TextFragment<'_>,
  glyph: &ImageGlyph,
  fill: GlyphFill,
  frame: BoxFrame,
  device: &mut dyn GlyphDevice,
) {
  let (placed, size) = glyph.placement(run.font_size);
  let origin = frame.layout.content_box_offset()
    + Point {
      x: run.offset,
      y: run.baseline,
    }
    + placed;

  device.draw_image_glyph(
    glyph,
    size,
    fill,
    run.transform(frame.translation()) * Affine::translation(origin.x, origin.y),
  );
}

impl SymbolMarker {
  /// Blink's `TextFragmentPainter::PaintSymbol`: paints `run`'s marker in the block at `frame`.
  fn paint(
    self,
    run: &TextFragment<'_>,
    color: Color,
    frame: BoxFrame,
    device: &mut dyn GlyphDevice,
  ) {
    let origin = frame.layout.content_box_offset()
      + Point {
        x: run.offset + self.offset.x,
        y: run.baseline + self.offset.y,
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
