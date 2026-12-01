use std::{cell::Cell, rc::Rc};

use typed_builder::TypedBuilder;

use crate::{
  font_style::ExpandedFontFamily,
  fonts::{font_description::FontFallbackKey, font_fallback_list::FontFallbackList},
  geometry::Size,
  resources::font::{Fonts, PrimaryFontMetrics},
  style::{ComputedStyle, MediaValues},
  viewport::{ColorScheme, Viewport},
};

/// The sizing context used for length value resolving.
#[derive(Clone, TypedBuilder)]
pub struct SizingContext {
  /// The viewport for the image renderer.
  pub viewport: Viewport,
  /// The render's default font metrics, which media queries and a tree without a document root
  /// read. A render that starts without them resolves them from its fonts.
  #[builder(default, setter(skip))]
  pub(crate) default_font: Option<DefaultFont>,
  /// The nearest query container size (content box) in device pixels.
  #[builder(default, setter(skip))]
  pub(crate) container_size: Size<Option<f32>>,
  /// Set when a length resolves against the query container, so a caller can
  /// tell whether its result depends on one.
  #[builder(default, setter(skip))]
  pub(crate) container_read: Cell<bool>,
  /// Set, for the layout that shares it, when a length resolves against the font metrics: `ch`,
  /// `ex`, `lh`, or `rlh`.
  #[builder(default, setter(skip))]
  pub(crate) font_read: Option<Rc<Cell<bool>>>,
  /// Set, for the layout that shares it, when a `color` that is a colour function of
  /// `currentColor` resolves against the parent's colour.
  #[builder(default, setter(skip))]
  pub(crate) current_color_read: Option<Rc<Cell<bool>>>,
  /// The font size in pixels.
  #[builder(default = viewport.to_device(viewport.font_size))]
  pub font_size: f32,
  /// Computed `font-size` of the document root in device pixels, set only when
  /// the tree is a parsed document whose outermost node is an `<html>` element.
  /// A tree built in code is content rather than a document, so it leaves this
  /// `None` and `rem` resolves against the viewport.
  /// <https://www.w3.org/TR/css-values-4/#rem>
  #[builder(default)]
  pub root_font_size: Option<f32>,
  /// Pixel basis for the `lh` unit. A render started from this context replaces it with the
  /// `normal` line height of its default font, which the root inherits, as it does `ch`, `ex`, and
  /// `cap`.
  #[builder(default = viewport.to_device(DefaultFont::unresolved(viewport.font_size).line_height))]
  pub line_height: f32,
  /// Pixel basis for the `rlh` unit, set alongside [`Self::root_font_size`].
  #[builder(default)]
  pub root_line_height: Option<f32>,
  /// Pixel basis for the `ch` unit: the advance of the `0` glyph, as Blink's
  /// `FontSizes::Ch` reads it from `PrimaryFontWithDigitZero`.
  #[builder(default = viewport.to_device(DefaultFont::unresolved(viewport.font_size).units.ch))]
  pub(crate) ch: f32,
  /// Pixel basis for the `ex` unit: the x-height of the primary font, or half the font size when
  /// it has none, as Blink's `FontSizes::Ex`.
  #[builder(default = viewport.to_device(DefaultFont::unresolved(viewport.font_size).units.ex))]
  pub(crate) ex: f32,
  /// Pixel basis for the `cap` unit: the cap height of the primary font, as Blink's
  /// `FontSizes::Cap`.
  #[builder(default = viewport.to_device(DefaultFont::unresolved(viewport.font_size).units.cap))]
  pub(crate) cap: f32,
  /// Pixel basis for the `rcap` unit, set alongside [`Self::root_font_size`].
  #[builder(default)]
  pub(crate) root_cap: Option<f32>,
  /// The used color scheme of the element, which `light-dark()` picks a colour by.
  #[builder(default, setter(skip))]
  pub(crate) color_scheme: ColorScheme,
}

/// The cap height, as a fraction of the font size, that `cap` reads where takumi resolves no font.
pub(crate) const UNRESOLVED_CAP_HEIGHT: f32 = 0.7;

/// The pixel bases the `ch`, `ex`, and `cap` units read from the primary font.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FontUnits {
  pub(crate) ch: f32,
  pub(crate) ex: f32,
  pub(crate) cap: f32,
}

impl FontUnits {
  /// The bases of `fonts` at `font_size`, as Blink's `FontSizes` reads them: `ch` from
  /// `PrimaryFontWithDigitZero`, or 0 without one, `ex` from the primary font's x-height, or half
  /// an em without one, and `cap` from its cap height, or 0 without a primary font.
  pub(crate) fn of(fonts: &FontFallbackList, font_size: f32) -> Self {
    let metrics = fonts
      .primary_simple_font_data()
      .and_then(|font| font.font_metrics());

    Self {
      ch: fonts
        .primary_simple_font_data_with_digit_zero()
        .and_then(|font| font.font_metrics())
        .map_or(0.0, |metrics| metrics.zero_width),
      ex: metrics
        .and_then(|metrics| metrics.x_height)
        .unwrap_or(font_size / 2.0),
      cap: metrics.map_or(0.0, |metrics| metrics.cap_height),
    }
  }

  /// The bases where takumi resolves no font, at `font_size`: half an em for `ch` and `ex`, as CSS
  /// Values assumes where the font cannot tell, and [`UNRESOLVED_CAP_HEIGHT`] of it for `cap`.
  pub(crate) fn unresolved(font_size: f32) -> Self {
    Self {
      ch: font_size / 2.0,
      ex: font_size / 2.0,
      cap: font_size * UNRESOLVED_CAP_HEIGHT,
    }
  }
}

/// The font units and `normal` line height of the style a render's root inherits, its default
/// font at the viewport's font size, in CSS pixels, as Blink's `MediaValues` reads them from the
/// `LayoutView`'s style.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DefaultFont {
  pub(crate) units: FontUnits,
  pub(crate) line_height: f32,
}

impl DefaultFont {
  /// The metrics of `style`, the style a render's root inherits, in `fonts` at the font size of
  /// `sizing`'s viewport.
  pub(crate) fn in_fonts(fonts: &Fonts, style: &ComputedStyle, sizing: &SizingContext) -> Self {
    let font_size = sizing.to_device(sizing.viewport.font_size);
    let list = FontFallbackList::new(
      fonts,
      &FontFallbackKey {
        family: Rc::new(ExpandedFontFamily::expand(
          &style.inherited_data.font_family,
        )),
        selection: style.font_selection_description(sizing),
        computed_size: font_size,
        specified_size: font_size,
      },
    );

    // Blink reads the metrics of the zoomed font and unzooms them, as `FontSizes` does.
    Self {
      units: FontUnits::of(&list, font_size),
      line_height: list
        .primary_simple_font_data()
        .and_then(|font| font.font_metrics())
        .map_or(font_size, PrimaryFontMetrics::line_spacing),
    }
    .map(|length| sizing.to_css(length))
  }

  /// These metrics with each length mapped by `map`.
  pub(crate) fn map(self, map: impl Fn(f32) -> f32) -> Self {
    Self {
      units: FontUnits {
        ch: map(self.units.ch),
        ex: map(self.units.ex),
        cap: map(self.units.cap),
      },
      line_height: map(self.line_height),
    }
  }

  /// The metrics where takumi resolves no font, at `font_size`.
  pub(crate) fn unresolved(font_size: f32) -> Self {
    Self {
      units: FontUnits::unresolved(font_size),
      line_height: font_size,
    }
  }
}

impl SizingContext {
  /// Converts an author-space CSS-pixel value into device pixels via
  /// [`crate::viewport::Viewport::to_device`], the single dpr boundary.
  #[inline]
  pub fn to_device(&self, css_px: f32) -> f32 {
    self.viewport.to_device(css_px)
  }

  /// Converts a device-pixel value back into author-space CSS pixels.
  #[inline]
  pub(crate) fn to_css(&self, device_px: f32) -> f32 {
    self.viewport.to_css(device_px)
  }

  /// A copy that resolves lengths in CSS pixels, at a device pixel ratio of one.
  #[cfg(feature = "svg")]
  pub(crate) fn in_css_pixels(&self) -> Self {
    let css_size =
      |device: Option<u32>| device.map(|device| self.to_css(device as f32).round() as u32);

    Self {
      viewport: Viewport {
        size: (
          css_size(self.viewport.size.width),
          css_size(self.viewport.size.height),
        )
          .into(),
        device_pixel_ratio: 1.0,
        unit_reference: Some(Size {
          width: self.to_css(self.viewport.unit_width()),
          height: self.to_css(self.viewport.unit_height()),
        }),
        ..self.viewport
      },
      container_size: self
        .container_size
        .map(|size| size.map(|size| self.to_css(size))),
      default_font: self.default_font,
      container_read: Cell::new(false),
      font_read: self.font_read.clone(),
      current_color_read: self.current_color_read.clone(),
      font_size: self.to_css(self.font_size),
      root_font_size: self.root_font_size.map(|size| self.to_css(size)),
      line_height: self.to_css(self.line_height),
      root_line_height: self.root_line_height.map(|size| self.to_css(size)),
      ch: self.to_css(self.ch),
      ex: self.to_css(self.ex),
      cap: self.to_css(self.cap),
      root_cap: self.root_cap.map(|size| self.to_css(size)),
      color_scheme: self.color_scheme,
    }
  }

  /// Whether lengths and `light-dark()` resolve the same against both, whatever either read of a query container.
  pub(crate) fn resolves_like(&self, other: &Self) -> bool {
    self.viewport == other.viewport
      && self.default_font == other.default_font
      && self.container_size == other.container_size
      && self.font_size == other.font_size
      && self.root_font_size == other.root_font_size
      && self.line_height == other.line_height
      && self.root_line_height == other.root_line_height
      && self.ch == other.ch
      && self.ex == other.ex
      && self.cap == other.cap
      && self.root_cap == other.root_cap
      && self.color_scheme == other.color_scheme
  }

  /// A copy with its font and line-height metrics replaced, keeping its viewport and container but
  /// none of its container reads.
  pub(crate) fn with_font_metrics(
    &self,
    font_size: f32,
    root_font_size: Option<f32>,
    line_height: f32,
    root_line_height: Option<f32>,
    units: FontUnits,
  ) -> Self {
    Self {
      font_size,
      root_font_size,
      line_height,
      root_line_height,
      ch: units.ch,
      ex: units.ex,
      cap: units.cap,
      container_read: Cell::new(false),
      ..self.clone()
    }
  }

  /// A copy whose default font, and the root's parent that has it, has the metrics `font`.
  pub(crate) fn with_default_font(self, font: DefaultFont) -> Self {
    Self {
      default_font: Some(font),
      line_height: self.to_device(font.line_height),
      ch: self.to_device(font.units.ch),
      ex: self.to_device(font.units.ex),
      cap: self.to_device(font.units.cap),
      ..self
    }
  }

  /// The render's default font, or the one where takumi resolves no font before a render sets it.
  pub(crate) fn default_font(&self) -> DefaultFont {
    self
      .default_font
      .unwrap_or_else(|| DefaultFont::unresolved(self.viewport.font_size))
  }

  /// What a media query reads under this context.
  pub(crate) fn media_values(&self) -> MediaValues {
    MediaValues {
      viewport: self.viewport,
      font: self.default_font(),
    }
  }

  /// The sizing a media or container query resolves its lengths in: the default font, in
  /// CSS pixels, as Blink's `MediaValues` reads it.
  pub(crate) fn for_media(media: MediaValues) -> Self {
    let MediaValues { viewport, font } = media;

    Self {
      viewport,
      default_font: Some(font),
      container_size: Size::NONE,
      container_read: Default::default(),
      font_read: None,
      current_color_read: None,
      font_size: viewport.font_size,
      root_font_size: None,
      line_height: font.line_height,
      root_line_height: Some(font.line_height),
      ch: font.units.ch,
      ex: font.units.ex,
      cap: font.units.cap,
      root_cap: Some(font.units.cap),
      color_scheme: viewport.color_scheme,
    }
  }

  /// A copy whose `light-dark()` colours resolve in `color_scheme`.
  pub(crate) fn with_color_scheme(self, color_scheme: ColorScheme) -> Self {
    Self {
      color_scheme,
      ..self
    }
  }

  /// Device-pixel basis for the `rem` unit.
  pub(crate) fn rem_basis(&self) -> f32 {
    self
      .root_font_size
      .unwrap_or(self.to_device(self.viewport.font_size))
  }

  /// A copy whose lengths, and those of every context made from it, set `read` when they resolve
  /// against the font metrics.
  #[cfg(feature = "svg")]
  pub(crate) fn noting_font_reads(&self, read: Rc<Cell<bool>>) -> Self {
    Self {
      font_read: Some(read),
      ..self.clone()
    }
  }

  /// A copy whose `color`, and that of every context made from it, sets `read` when a colour
  /// function in it resolves against the parent's colour.
  #[cfg(feature = "svg")]
  pub(crate) fn noting_current_color_reads(&self, read: Rc<Cell<bool>>) -> Self {
    Self {
      current_color_read: Some(read),
      ..self.clone()
    }
  }

  /// Notes that a `color` resolved against the parent's colour.
  pub(crate) fn note_current_color_read(&self) {
    if let Some(read) = &self.current_color_read {
      read.set(true);
    }
  }

  fn note_font_read(&self) {
    if let Some(read) = &self.font_read {
      read.set(true);
    }
  }

  /// Device-pixel basis for the `lh` unit.
  pub(crate) fn lh_basis(&self) -> f32 {
    self.note_font_read();
    self.line_height
  }

  /// Device-pixel basis for the `rlh` unit.
  pub(crate) fn root_line_height_basis(&self) -> f32 {
    self.note_font_read();
    self
      .root_line_height
      .unwrap_or_else(|| self.to_device(self.default_font().line_height))
  }

  /// Device-pixel basis for the `ch` unit.
  pub(crate) fn ch_basis(&self) -> f32 {
    self.note_font_read();
    self.ch
  }

  /// Device-pixel basis for the `ex` unit.
  pub(crate) fn ex_basis(&self) -> f32 {
    self.note_font_read();
    self.ex
  }

  /// Device-pixel basis for the `cap` unit.
  pub(crate) fn cap_basis(&self) -> f32 {
    self.note_font_read();
    self.cap
  }

  /// Device-pixel basis for the `rcap` unit.
  pub(crate) fn root_cap_basis(&self) -> f32 {
    self.note_font_read();
    self
      .root_cap
      .unwrap_or_else(|| self.to_device(self.default_font().units.cap))
  }

  /// Sets the nearest query container size (content box), in device pixels.
  pub fn set_container_size(&mut self, width: Option<f32>, height: Option<f32>) {
    self.container_size = Size { width, height };
  }

  /// Query container width in device pixels, falling back to the viewport.
  pub(crate) fn query_container_width(&self) -> f32 {
    self.container_read.set(true);
    self
      .container_size
      .width
      .unwrap_or(self.viewport.size.width.unwrap_or_default() as f32)
  }

  /// Query container height in device pixels, falling back to the viewport.
  pub(crate) fn query_container_height(&self) -> f32 {
    self.container_read.set(true);
    self
      .container_size
      .height
      .unwrap_or(self.viewport.size.height.unwrap_or_default() as f32)
  }
}
