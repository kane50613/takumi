//! Resolves a shaped glyph to a bitmap or an outline, COLR layers included.

use std::{ops::Range, sync::Arc};

use rustc_hash::{FxHashMap, FxHashSet};
use skrifa::{
  GlyphId,
  bitmap::{BitmapData, BitmapGlyph, BitmapStrikes, Origin},
  color::{
    Brush, ColorGlyphCollection, ColorGlyphFormat, ColorPainter, ColorPalette, CompositeMode,
    PaintCachedColorGlyph, Transform,
  },
  instance::LocationRef,
  outline::{
    AdjustedMetrics, DrawError, DrawSettings, OutlineGlyph, OutlineGlyphCollection, OutlinePen,
  },
  raw::types::BoundingBox,
};

#[cfg(feature = "png")]
use crate::resources::{
  image::ImageLimits,
  image_decoder::{DetectedImageFormat, decode_png_level},
};
use crate::{
  budget::{Budget, COLOR_COMMANDS, GLYPH_COMMANDS},
  content_key::ContentKey,
  diagnostics::{WarningKind, Warnings},
  geometry::{PathCommand as Command, Placement, Point, Size},
  resources::{
    cache::{Allocation, HeapSize},
    glyph_cache::GlyphCache,
    image_buffer::{ImageBuffer, rgba_len},
    mip_level::MipLevel,
  },
  style::{Affine, Color},
};

/// The glyphs of a face looked up so far, by glyph id, `None` for one that draws nothing.
pub(crate) type GlyphTable = FxHashMap<u32, Option<Arc<ResolvedGlyph>>>;

/// A resolved glyph, either an embedded bitmap or a vector outline.
#[derive(Clone)]
pub enum ResolvedGlyph {
  /// Embedded bitmap glyph.
  Bitmap(ResolvedBitmapGlyph),
  /// Vector outline glyph.
  Outline(ResolvedOutlineGlyph),
}

/// A picture a font holds for a glyph, its size read from its header alone.
pub struct FontPicture<'a> {
  /// The picture as the font stores it, never a mask.
  pub glyph: BitmapGlyph<'a>,
  /// Its size in pixels.
  pub size: Size<u32>,
}

impl<'a> FontPicture<'a> {
  /// The picture of `glyph` in the strike that suits `size`, `None` for one past the limits of an
  /// image.
  pub fn of(
    strikes: &BitmapStrikes<'a>,
    size: skrifa::instance::Size,
    glyph: GlyphId,
  ) -> Option<Self> {
    let glyph = strikes.glyph_for_size(size, glyph)?;
    let (width, height) = match glyph.data {
      #[cfg(feature = "png")]
      BitmapData::Png(bytes) => DetectedImageFormat::Png
        .dimensions(bytes, ImageLimits::default())
        .ok()?,
      BitmapData::Bgra(bytes) => {
        bytes.get(..rgba_len(glyph.width, glyph.height)?)?;
        (glyph.width, glyph.height)
      }
      _ => return None,
    };

    Some(Self {
      glyph,
      size: Size::new(width, height),
    })
  }

  /// Whether the picture decodes, which `cache` remembers. `font` is the file it is in, which
  /// `font_id` names, and `font_size` the size it draws at.
  pub fn is_sound(
    &self,
    font: &[u8],
    font_id: ContentKey,
    font_size: f32,
    cache: &GlyphCache,
  ) -> bool {
    ResolvedBitmapGlyph::in_font(self, font, font_id, font_size)
      .is_some_and(|bitmap| bitmap.is_sound(font, cache))
  }
}

/// Where the pixels of a bitmap glyph come from.
#[derive(Clone)]
enum BitmapSource {
  Decoded(Arc<ImageBuffer>),
  /// A picture in the font file, which decodes when it draws.
  Font {
    bytes: Range<usize>,
    is_png: bool,
    /// The key of the font and of all that places the picture in it.
    key: ContentKey,
  },
}

/// A glyph backed by an embedded bitmap.
#[derive(Clone)]
pub struct ResolvedBitmapGlyph {
  source: BitmapSource,
  /// The size of the source bitmap.
  pub size: Size<u32>,
  /// Horizontal scale from source to placement.
  pub scale_x: f32,
  /// Vertical scale from source to placement.
  pub scale_y: f32,
  /// Pixel placement of the glyph.
  pub placement: Placement,
}

impl ResolvedBitmapGlyph {
  /// `image` stretched over a `width` by `height` box at the glyph's origin, its pixel box
  /// rounded out.
  pub fn stretched(image: Arc<ImageBuffer>, width: f32, height: f32) -> Self {
    let size = Size::new(image.width(), image.height());

    Self {
      source: BitmapSource::Decoded(image),
      size,
      scale_x: width / size.width as f32,
      scale_y: height / size.height as f32,
      placement: Placement {
        left: 0,
        top: 0,
        width: width.ceil() as u32,
        height: height.ceil() as u32,
      },
    }
  }

  /// `picture` of the file `font`, which `font_id` names, drawn at `font_size`.
  fn in_font(
    FontPicture { glyph, size }: &FontPicture<'_>,
    font: &[u8],
    font_id: ContentKey,
    font_size: f32,
  ) -> Option<Self> {
    let (bytes, is_png) = match glyph.data {
      BitmapData::Png(bytes) => (bytes, true),
      BitmapData::Bgra(bytes) => (bytes, false),
      BitmapData::Mask(_) => return None,
    };
    let start = bytes.as_ptr().addr().checked_sub(font.as_ptr().addr())?;
    let scale = |ppem: f32| if ppem > 0.0 { font_size / ppem } else { 1.0 };
    let (scale_x, scale_y) = (scale(glyph.ppem_x), scale(glyph.ppem_y));
    let top = match glyph.placement_origin {
      Origin::TopLeft => glyph.inner_bearing_y,
      Origin::BottomLeft => glyph.inner_bearing_y + glyph.height as f32,
    };

    Some(Self {
      source: BitmapSource::Font {
        bytes: start..start + bytes.len(),
        is_png,
        key: ContentKey::of_value(&(font_id, start, bytes.len(), size.width, size.height, is_png)),
      },
      size: *size,
      scale_x,
      scale_y,
      placement: Placement {
        left: (glyph.inner_bearing_x * scale_x).round() as i32,
        top: (top * scale_y).round() as i32,
        width: (size.width as f32 * scale_x).round().max(1.0) as u32,
        height: (size.height as f32 * scale_y).round().max(1.0) as u32,
      },
    })
  }

  /// Whether the bitmap decodes. It tries the level that a draw at the font size reads, so the draw
  /// finds it in `cache`.
  fn is_sound(&self, font: &[u8], cache: &GlyphCache) -> bool {
    let BitmapSource::Font { key, .. } = self.source else {
      return true;
    };

    cache.is_sound(key, || {
      let level = MipLevel::for_scale(self.size, self.scale_x, self.scale_y);

      self.level(font, level, cache, |_| true).is_some()
    })
  }

  /// The bitmap at `level` of its mipmap, level 0 for the whole of it. `font` is the file the glyph
  /// resolved from. `cache` keeps a level decoded from it, and `spend` is asked for the pixels a
  /// decode reads.
  pub fn level(
    &self,
    font: &[u8],
    level: u32,
    cache: &GlyphCache,
    spend: impl FnOnce(u64) -> bool,
  ) -> Option<Arc<ImageBuffer>> {
    let BitmapSource::Font { key, .. } = self.source else {
      return self.decode(font, level);
    };

    cache.picture(key, level, || {
      if !spend(u64::from(self.size.width) * u64::from(self.size.height)) {
        return None;
      }
      self.decode(font, level).map(Arc::unwrap_or_clone)
    })
  }

  /// [`Self::level`] decoded for this one use.
  pub fn decode(&self, font: &[u8], level: u32) -> Option<Arc<ImageBuffer>> {
    let (bytes, is_png) = match &self.source {
      BitmapSource::Decoded(image) if level == 0 => return Some(Arc::clone(image)),
      BitmapSource::Decoded(image) => {
        return ImageBuffer::clone(image)
          .into_mip_level(level)
          .map(Arc::new);
      }
      BitmapSource::Font { bytes, is_png, .. } => (font.get(bytes.clone())?, *is_png),
    };

    if is_png {
      #[cfg(feature = "png")]
      return decode_png_level(bytes, level).ok().map(Arc::new);
      #[cfg(not(feature = "png"))]
      return None;
    }

    let Size { width, height } = self.size;
    let rgba = bytes
      .get(..rgba_len(width, height)?)?
      .as_chunks::<4>()
      .0
      .iter()
      .flat_map(|&[blue, green, red, alpha]| [red, green, blue, alpha])
      .collect();

    ImageBuffer::from_rgba_bytes(rgba, width, height)?
      .into_mip_level(level)
      .map(Arc::new)
  }

  /// The whole bitmap as a PNG, for a document that embeds it. `cache` keeps the PNG of a picture in
  /// the file `font`, not its pixels.
  #[cfg(feature = "png")]
  pub fn encode_png(&self, font: &[u8], cache: &GlyphCache) -> Option<Arc<[u8]>> {
    let encode = || {
      let pixels = self.decode(font, 0)?;

      Arc::unwrap_or_clone(pixels).into_png().map(Arc::from)
    };

    match self.source {
      BitmapSource::Decoded(_) => encode(),
      BitmapSource::Font { key, .. } => cache.png(key, encode),
    }
  }

  /// Where the bitmap's pixels sit in the glyph's space: at its placement, scaled from source
  /// pixels.
  pub fn image_transform(&self) -> Affine {
    Affine::translation(self.placement.left as f32, -(self.placement.top as f32))
      * Affine::scale(self.scale_x, self.scale_y)
  }

  /// Write the alpha channel of `image`, the whole bitmap, into `mask`, scaling to the placement
  /// size.
  pub fn write_alpha_mask(&self, image: &ImageBuffer, mask: &mut [u8]) {
    let width = self.placement.width as usize;
    let height = self.placement.height as usize;
    if width == 0 || height == 0 {
      return;
    }

    let alpha_len = width.saturating_mul(height);
    let mask_len = mask.len();
    let write_len = alpha_len.min(mask_len);
    let mask = &mut mask[..write_len];
    let source_width = image.width() as usize;
    let source_height = image.height() as usize;
    let source_raw = image.data();

    if source_width == width && source_height == height {
      for (i, alpha) in source_raw.iter().skip(3).step_by(4).copied().enumerate() {
        if i >= mask.len() {
          break;
        }
        mask[i] = alpha;
      }
      return;
    }

    if source_width == 0 || source_height == 0 {
      return;
    }

    for y in 0..height {
      let mapped_y = ((y as f32 + 0.5) / self.scale_y - 0.5).round();
      let source_y = mapped_y.clamp(0.0, (source_height.saturating_sub(1)) as f32) as usize;

      for x in 0..width {
        let mapped_x = ((x as f32 + 0.5) / self.scale_x - 0.5).round();
        let source_x = mapped_x.clamp(0.0, (source_width.saturating_sub(1)) as f32) as usize;
        let source_index = (source_y * source_width + source_x) * 4 + 3;
        let mask_index = y * width + x;
        if mask_index >= mask.len() || source_index >= source_raw.len() {
          continue;
        }
        mask[mask_index] = source_raw[source_index];
      }
    }
  }
}

/// An outline glyph, either single-color or multi-layer color.
#[derive(Clone)]
pub enum ResolvedOutlineGlyph {
  /// Single-color outline.
  Plain {
    /// Outline path commands.
    paths: Vec<Command>,
    /// Synthetic bold amount, if any.
    embolden: Option<f32>,
    /// Hash identifying this outline for caching.
    cache_signature: ContentKey,
    /// The ink box [`outline_ink`] reads from `paths` and `embolden`.
    ink: InkExtents,
  },
  /// Multi-layer color outline (COLR).
  Color {
    /// The commands of every distinct outline among the layers.
    paths: Vec<Command>,
    /// Per-layer colored outlines.
    layers: Vec<ResolvedColorLayer>,
    /// Hash identifying this outline for caching.
    cache_signature: ContentKey,
    /// The ink box [`outline_ink`] reads from `paths`.
    ink: InkExtents,
  },
}

/// One palette-colored layer of a color glyph.
#[derive(Clone)]
pub struct ResolvedColorLayer {
  /// Outline path commands for this layer, shared by the layers that draw the same glyph.
  pub paths: Arc<[Command]>,
  /// Hash of `paths` alone, which keys the layer's mask in the glyph cache.
  pub cache_signature: ContentKey,
  /// Index into the font's color palette.
  pub palette_index: u16,
  /// Layer opacity, 0..=1.
  pub alpha: f32,
}

impl ResolvedColorLayer {
  /// Whether the layer draws in the text's color, the COLR palette index `0xFFFF`.
  pub fn is_foreground(&self) -> bool {
    self.palette_index == u16::MAX
  }

  /// The layer's color: its palette entry, or `foreground` for a foreground layer, faded by the
  /// layer's and the foreground's opacity. None for an entry `palette` lacks.
  pub fn color(&self, palette: Option<&ColorPalette<'_>>, foreground: Color) -> Option<Color> {
    let foreground_opacity = foreground.0[3] as f32 / 255.0;

    if self.is_foreground() {
      let alpha = (foreground_opacity * self.alpha * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;

      return Some(Color([
        foreground.0[0],
        foreground.0[1],
        foreground.0[2],
        alpha,
      ]));
    }

    let record = palette?.colors().get(usize::from(self.palette_index))?;
    let alpha = ((record.alpha() as f32 / 255.0) * self.alpha * foreground_opacity * 255.0)
      .round()
      .clamp(0.0, 255.0) as u8;

    Some(Color([record.red(), record.green(), record.blue(), alpha]))
  }
}

impl ResolvedOutlineGlyph {
  /// Outline path commands for the glyph.
  pub fn paths(&self) -> &[Command] {
    match self {
      Self::Plain { paths, .. } | Self::Color { paths, .. } => paths,
    }
  }

  /// Hash identifying this resolved outline for caching.
  pub fn cache_signature(&self) -> ContentKey {
    match self {
      Self::Plain {
        cache_signature, ..
      }
      | Self::Color {
        cache_signature, ..
      } => *cache_signature,
    }
  }

  /// Synthetic bold amount, if any.
  pub fn embolden(&self) -> Option<f32> {
    match self {
      Self::Plain { embolden, .. } => *embolden,
      Self::Color { .. } => None,
    }
  }

  /// Color layers for a color glyph, else `None`.
  pub fn color_layers(&self) -> Option<&[ResolvedColorLayer]> {
    match self {
      Self::Plain { .. } => None,
      Self::Color { layers, .. } => Some(layers),
    }
  }
}

impl HeapSize for ResolvedGlyph {
  fn heap_bytes(&self) -> usize {
    match self {
      // The font holds the picture, and the cache weighs what it decodes to by itself.
      Self::Bitmap(_) => 0,
      Self::Outline(ResolvedOutlineGlyph::Plain { paths, .. }) => paths.allocated_bytes(),
      Self::Outline(ResolvedOutlineGlyph::Color { paths, layers, .. }) => {
        // `paths` repeats each outline the layers share once.
        2 * paths.allocated_bytes() + layers.allocated_bytes()
      }
    }
  }
}

impl ResolvedGlyph {
  /// Ink extents from the pen origin in device pixels, never smaller than the ink.
  pub(crate) fn ink_extents(&self) -> InkExtents {
    match self {
      Self::Bitmap(bitmap) => {
        let placement = bitmap.placement;
        (placement.width > 0 && placement.height > 0).then(|| {
          (
            placement.left as f32,
            placement.top as f32,
            placement.right() as f32,
            placement.bottom() as f32,
          )
        })
      }
      Self::Outline(
        ResolvedOutlineGlyph::Plain { ink, .. } | ResolvedOutlineGlyph::Color { ink, .. },
      ) => *ink,
    }
  }
}

/// A glyph's ink box as `(min_x, min_y, max_x, max_y)`, `None` for a glyph with no ink.
pub type InkExtents = Option<(f32, f32, f32, f32)>;

/// The ink box of an outline: the bounds of `paths`, outset by half the faux-bold `embolden`.
/// Curve control points count, so it may overestimate but never undercuts.
pub fn outline_ink(paths: &[Command], embolden: Option<f32>) -> InkExtents {
  let mut min = Point {
    x: f32::INFINITY,
    y: f32::INFINITY,
  };
  let mut max = Point {
    x: f32::NEG_INFINITY,
    y: f32::NEG_INFINITY,
  };
  let mut include = |point: &Point<f32>| {
    min.x = min.x.min(point.x);
    min.y = min.y.min(point.y);
    max.x = max.x.max(point.x);
    max.y = max.y.max(point.y);
  };

  for command in paths {
    match command {
      Command::MoveTo(point) | Command::LineTo(point) => include(point),
      Command::QuadTo(control, point) => {
        include(control);
        include(point);
      }
      Command::CubicTo(control1, control2, point) => {
        include(control1);
        include(control2);
        include(point);
      }
      Command::Close => {}
    }
  }

  if !min.x.is_finite() {
    return None;
  }

  let outset = embolden.map_or(0.0, |embolden| embolden / 2.0);

  Some((
    min.x - outset,
    min.y - outset,
    max.x + outset,
    max.y + outset,
  ))
}

/// Skia's fake-bold stroke width per text size, from `SkTextFormatParams.h`.
fn skia_fake_bold_factor(font_size: f32) -> f32 {
  const SMALL_SIZE: f32 = 9.0;
  const LARGE_SIZE: f32 = 36.0;
  const SMALL_FACTOR: f32 = 1.0 / 24.0;
  const LARGE_FACTOR: f32 = 1.0 / 32.0;

  let t = ((font_size - SMALL_SIZE) / (LARGE_SIZE - SMALL_SIZE)).clamp(0.0, 1.0);
  SMALL_FACTOR + t * (LARGE_FACTOR - SMALL_FACTOR)
}

/// Stroke width for synthesized (faux) bold — the emboldened glyph is the filled outline
/// plus a centered stroke of this width, matching Skia's fake bold.
pub(crate) fn synthesis_embolden_strength(font_size: f32) -> f32 {
  font_size * skia_fake_bold_factor(font_size)
}

/// Draws `glyph` through one type-erased pen: skrifa monomorphizes its whole
/// CFF/glyf evaluator per pen type, which costs ~100KB of wasm per concrete pen.
pub fn draw_outline(
  glyph: &OutlineGlyph<'_>,
  settings: DrawSettings<'_>,
  pen: &mut dyn OutlinePen,
) -> Result<AdjustedMetrics, DrawError> {
  glyph.draw(settings, &mut ErasedPen(pen))
}

// Upstream skrifa has no `OutlinePen` impl for `&mut dyn OutlinePen`, and
// `cargo package` builds this crate without the fork patch.
struct ErasedPen<'a>(&'a mut dyn OutlinePen);

impl OutlinePen for ErasedPen<'_> {
  fn move_to(&mut self, x: f32, y: f32) {
    self.0.move_to(x, y);
  }

  fn line_to(&mut self, x: f32, y: f32) {
    self.0.line_to(x, y);
  }

  fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
    self.0.quad_to(cx0, cy0, x, y);
  }

  fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
    self.0.curve_to(cx0, cy0, cx1, cy1, x, y);
  }

  fn close(&mut self) {
    self.0.close();
  }
}

#[derive(Default)]
struct GlyphOutlinePen {
  paths: Vec<Command>,
}

impl OutlinePen for GlyphOutlinePen {
  fn move_to(&mut self, x: f32, y: f32) {
    self.paths.push(Command::MoveTo(Point::new(x, -y)));
  }

  fn line_to(&mut self, x: f32, y: f32) {
    self.paths.push(Command::LineTo(Point::new(x, -y)));
  }

  fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
    self
      .paths
      .push(Command::QuadTo(Point::new(cx0, -cy0), Point::new(x, -y)));
  }

  fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
    self.paths.push(Command::CubicTo(
      Point::new(cx0, -cy0),
      Point::new(cx1, -cy1),
      Point::new(x, -y),
    ));
  }

  fn close(&mut self) {
    self.paths.push(Command::Close);
  }
}

/// The path commands and color stops that color glyphs may still draw, none once they asked for
/// more. takumi's own limit, since a layer or a clip of a few bytes can name an outline of any size.
pub struct ColorBudget(Budget);

impl Default for ColorBudget {
  fn default() -> Self {
    Self(Budget::new(COLOR_COMMANDS))
  }
}

impl ColorBudget {
  pub(crate) fn spend(&self, commands: u64, warnings: &Warnings) -> Option<()> {
    self
      .0
      .spend(commands)
      .inspect_err(|_| Self::warn(warnings, "color glyph commands in a document"))
      .ok()
  }

  pub(crate) fn warn_glyph(warnings: &Warnings) {
    Self::warn(warnings, "path commands in a color glyph");
  }

  fn warn(warnings: &Warnings, subject: &'static str) {
    warnings.push_once(subject, || WarningKind::DroppedValue {
      message: format!("used the text color because the limit on {subject} was exceeded."),
    });
  }

  /// Charges the document for the work done by one glyph.
  pub(crate) fn spend_glyph(&self, glyph: &Budget, warnings: &Warnings) -> Option<()> {
    let left = glyph
      .remaining()
      .inspect_err(|_| Self::warn_glyph(warnings))
      .ok()?;

    self.spend(GLYPH_COMMANDS - left, warnings)
  }
}

/// The outlines a color glyph's layers and clips draw, each read once however many name it.
pub(crate) struct ColorOutlines<'a> {
  glyphs: OutlineGlyphCollection<'a>,
  size: skrifa::instance::Size,
  location: LocationRef<'a>,
  drawn: FxHashMap<GlyphId, Option<Arc<[Command]>>>,
  pub(crate) budget: Budget,
}

impl<'a> ColorOutlines<'a> {
  /// What a layer or a clip costs apart from its commands.
  const LAYER: usize = 16;

  pub(crate) fn new(
    glyphs: OutlineGlyphCollection<'a>,
    size: skrifa::instance::Size,
    location: LocationRef<'a>,
  ) -> Self {
    Self {
      glyphs,
      size,
      location,
      drawn: FxHashMap::default(),
      budget: Budget::new(GLYPH_COMMANDS),
    }
  }

  /// Takes a layer of `commands`. Once one does not fit, nothing after it does.
  pub(crate) fn spend(&self, commands: usize) -> Option<()> {
    self
      .budget
      .spend(commands.saturating_add(Self::LAYER) as u64)
      .ok()
  }

  /// The outline of `glyph` drawn once more, with the y-axis pointing down.
  pub(crate) fn draw(&mut self, glyph: GlyphId) -> Option<Arc<[Command]>> {
    self.budget.remaining().ok()?;

    let paths = self
      .drawn
      .entry(glyph)
      .or_insert_with(|| {
        resolve_outline_commands(&self.glyphs, glyph, self.size, self.location).map(Arc::from)
      })
      .clone()?;

    self.spend(paths.len())?;
    Some(paths)
  }
}

struct ColorLayerCollector<'a> {
  outlines: ColorOutlines<'a>,
  layers: Vec<ResolvedColorLayer>,
}

pub(crate) struct GlyphResolveContext<'a> {
  pub(crate) outline_glyphs: OutlineGlyphCollection<'a>,
  pub(crate) color_glyphs: ColorGlyphCollection<'a>,
  pub(crate) bitmap_strikes: BitmapStrikes<'a>,
  /// The font file, and the id that names it in a cache.
  pub(crate) font: (&'a [u8], ContentKey),
  pub(crate) cache: &'a GlyphCache,
  pub(crate) font_size: f32,
  pub(crate) size: skrifa::instance::Size,
  pub(crate) location: LocationRef<'a>,
  pub(crate) skew: Option<f32>,
  pub(crate) embolden: Option<f32>,
}

impl<'a> GlyphResolveContext<'a> {
  pub(crate) fn resolve_glyph(
    &self,
    glyph_id: u32,
    over_budget: &mut bool,
  ) -> Option<ResolvedGlyph> {
    let glyph_id = GlyphId::new(glyph_id);

    self
      .resolve_bitmap_glyph(glyph_id)
      .map(ResolvedGlyph::Bitmap)
      .or_else(|| {
        self
          .resolve_color_outline_glyph(glyph_id, over_budget)
          .map(ResolvedGlyph::Outline)
      })
      .or_else(|| {
        self
          .resolve_plain_outline_glyph(glyph_id)
          .map(ResolvedGlyph::Outline)
      })
  }

  fn resolve_bitmap_glyph(&self, glyph_id: GlyphId) -> Option<ResolvedBitmapGlyph> {
    let picture = FontPicture::of(&self.bitmap_strikes, self.size, glyph_id)?;
    let (font, font_id) = self.font;

    ResolvedBitmapGlyph::in_font(&picture, font, font_id, self.font_size)
      .filter(|bitmap| bitmap.is_sound(font, self.cache))
  }

  fn resolve_color_outline_glyph(
    &self,
    glyph_id: GlyphId,
    over_budget: &mut bool,
  ) -> Option<ResolvedOutlineGlyph> {
    let color_glyph = self
      .color_glyphs
      .get_with_format(glyph_id, ColorGlyphFormat::ColrV0)?;
    let mut collector = ColorLayerCollector {
      outlines: ColorOutlines::new(self.outline_glyphs.clone(), self.size, self.location),
      layers: Vec::new(),
    };
    let painted = color_glyph.paint(self.location, &mut collector);

    *over_budget = collector.outlines.budget.exhausted();
    if *over_budget {
      return None;
    }
    painted.ok()?;
    let color_layers = collector.layers;
    if color_layers.is_empty() {
      return None;
    }

    let mut seen = FxHashSet::default();
    let outlines: Vec<&[Command]> = color_layers
      .iter()
      .filter(|layer| seen.insert(layer.paths.as_ptr()))
      .map(|layer| &*layer.paths)
      .collect();
    let paths = outlines.concat();
    let cache_signature = Command::digest(&paths);

    Some(ResolvedOutlineGlyph::Color {
      ink: outline_ink(&paths, None),
      paths,
      layers: color_layers,
      cache_signature,
    })
  }

  fn resolve_plain_outline_glyph(&self, glyph_id: GlyphId) -> Option<ResolvedOutlineGlyph> {
    let mut paths =
      resolve_outline_commands(&self.outline_glyphs, glyph_id, self.size, self.location)?;
    if let Some(skew_degrees) = self.skew {
      transform_commands(&mut paths, skew_degrees);
    }
    let cache_signature = Command::digest(&paths);

    Some(ResolvedOutlineGlyph::Plain {
      ink: outline_ink(&paths, self.embolden),
      paths,
      embolden: self.embolden,
      cache_signature,
    })
  }
}

/// Records COLR v0 solid layers, skipping transforms, clips, and non-solid brushes.
impl ColorPainter for ColorLayerCollector<'_> {
  fn push_transform(&mut self, _transform: Transform) {}

  fn pop_transform(&mut self) {}

  fn push_clip_glyph(&mut self, _glyph_id: GlyphId) {}

  fn push_clip_box(&mut self, _clip_box: BoundingBox<f32>) {}

  fn pop_clip(&mut self) {}

  fn fill(&mut self, _brush: Brush<'_>) {}

  fn fill_glyph(
    &mut self,
    glyph_id: GlyphId,
    _brush_transform: Option<Transform>,
    brush: Brush<'_>,
  ) {
    let Brush::Solid {
      palette_index,
      alpha,
    } = brush
    else {
      return;
    };

    let Some(paths) = self.outlines.draw(glyph_id) else {
      return;
    };

    self.layers.push(ResolvedColorLayer {
      cache_signature: Command::digest(&paths),
      paths,
      palette_index,
      alpha,
    });
  }

  fn paint_cached_color_glyph(
    &mut self,
    _glyph: GlyphId,
  ) -> Result<PaintCachedColorGlyph, skrifa::color::PaintError> {
    Ok(PaintCachedColorGlyph::Unimplemented)
  }

  fn push_layer(&mut self, _composite_mode: CompositeMode) {}
}

fn resolve_outline_commands(
  outline_glyphs: &OutlineGlyphCollection<'_>,
  glyph_id: GlyphId,
  size: skrifa::instance::Size,
  location: LocationRef<'_>,
) -> Option<Vec<Command>> {
  let glyph = outline_glyphs.get(glyph_id)?;
  let mut pen = GlyphOutlinePen::default();
  draw_outline(&glyph, DrawSettings::unhinted(size, location), &mut pen).ok()?;
  Some(pen.paths)
}

fn transform_commands(paths: &mut [Command], skew_degrees: f32) {
  let skew_tangent = skew_degrees.to_radians().tan();

  for command in paths {
    *command = command.map_points(|point| Point::new(point.x + point.y * skew_tangent, point.y));
  }
}
