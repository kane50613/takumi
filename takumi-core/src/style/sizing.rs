use std::{cell::Cell, rc::Rc};

use typed_builder::TypedBuilder;

use crate::{
  geometry::Size,
  viewport::{ColorScheme, Viewport},
};

/// The sizing context used for length value resolving.
#[derive(Clone, TypedBuilder)]
pub struct SizingContext {
  /// The viewport for the image renderer.
  pub viewport: Viewport,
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
  /// Pixel basis for the `lh` unit.
  #[builder(default = viewport.to_device(viewport.font_size))]
  pub line_height: f32,
  /// Pixel basis for the `rlh` unit, set alongside [`Self::root_font_size`].
  #[builder(default)]
  pub root_line_height: Option<f32>,
  /// Pixel basis for the `ch` unit: the advance of the `0` glyph, as Blink's
  /// `FontSizes::Ch` reads it from `PrimaryFontWithDigitZero`.
  #[builder(default = viewport.to_device(viewport.font_size) / 2.0)]
  pub(crate) ch: f32,
  /// Pixel basis for the `ex` unit: the x-height of the primary font, or half the font size when
  /// it has none, as Blink's `FontSizes::Ex`.
  #[builder(default = viewport.to_device(viewport.font_size) / 2.0)]
  pub(crate) ex: f32,
  /// Pixel basis for the `ic` unit: the advance of `水` in `PrimaryFontWithCjkWater`, or the font
  /// size when it has none, as Blink's `FontSizes::Ic`.
  #[builder(default = viewport.to_device(viewport.font_size))]
  pub(crate) ic: f32,
  /// Pixel basis for the `cap` unit: the cap height of the primary font, or 0 without one, as
  /// Blink's `FontSizes::Cap`.
  #[builder(default)]
  pub(crate) cap: f32,
  /// The bases of the `rex`, `rch`, `ric` and `rcap` units: the root element's, set alongside
  /// [`Self::root_font_size`], or this context's own without a root, as Blink's `FontSizes`
  /// reads the element's font when there is no root style.
  #[builder(default, setter(skip))]
  pub(crate) root_units: Option<FontUnits>,
  /// The used color scheme of the element, which `light-dark()` picks a colour by.
  #[builder(default, setter(skip))]
  pub(crate) color_scheme: ColorScheme,
}

/// The pixel bases the `ch`, `ex`, `ic` and `cap` units read from the primary font.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FontUnits {
  pub(crate) ch: f32,
  pub(crate) ex: f32,
  pub(crate) ic: f32,
  pub(crate) cap: f32,
}

impl FontUnits {
  /// The bases a font of `font_size` gives without its metrics, as Blink's `FontSizes` falls back.
  pub(crate) fn without_metrics(font_size: f32) -> Self {
    Self {
      ch: font_size / 2.0,
      ex: font_size / 2.0,
      ic: font_size,
      cap: 0.0,
    }
  }

  #[cfg(feature = "svg")]
  fn map(self, f: impl Fn(f32) -> f32) -> Self {
    Self {
      ch: f(self.ch),
      ex: f(self.ex),
      ic: f(self.ic),
      cap: f(self.cap),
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
      container_read: Cell::new(false),
      font_read: self.font_read.clone(),
      current_color_read: self.current_color_read.clone(),
      font_size: self.to_css(self.font_size),
      root_font_size: self.root_font_size.map(|size| self.to_css(size)),
      line_height: self.to_css(self.line_height),
      root_line_height: self.root_line_height.map(|size| self.to_css(size)),
      ch: self.to_css(self.ch),
      ex: self.to_css(self.ex),
      ic: self.to_css(self.ic),
      cap: self.to_css(self.cap),
      root_units: self
        .root_units
        .map(|units| units.map(|size| self.to_css(size))),
      color_scheme: self.color_scheme,
    }
  }

  /// Whether lengths and `light-dark()` resolve the same against both, whatever either read of a query container.
  pub(crate) fn resolves_like(&self, other: &Self) -> bool {
    self.viewport == other.viewport
      && self.container_size == other.container_size
      && self.font_size == other.font_size
      && self.root_font_size == other.root_font_size
      && self.line_height == other.line_height
      && self.root_line_height == other.root_line_height
      && self.ch == other.ch
      && self.ex == other.ex
      && self.ic == other.ic
      && self.cap == other.cap
      && self.root_units == other.root_units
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
    root_units: Option<FontUnits>,
  ) -> Self {
    Self {
      font_size,
      root_font_size,
      line_height,
      root_line_height,
      ch: units.ch,
      ex: units.ex,
      ic: units.ic,
      cap: units.cap,
      root_units,
      container_read: Cell::new(false),
      ..self.clone()
    }
  }

  /// The sizing a media or container query resolves its lengths in: the viewport's font.
  pub(crate) fn for_media(viewport: Viewport) -> Self {
    let font_size = viewport.to_device(viewport.font_size);
    let units = FontUnits::without_metrics(font_size);

    Self {
      viewport,
      container_size: Size::NONE,
      container_read: Default::default(),
      font_read: None,
      current_color_read: None,
      font_size,
      root_font_size: None,
      line_height: font_size,
      root_line_height: Some(font_size),
      ch: units.ch,
      ex: units.ex,
      ic: units.ic,
      cap: units.cap,
      root_units: None,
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
      .unwrap_or(self.to_device(self.viewport.font_size))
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

  /// Device-pixel basis for the `ic` unit.
  pub(crate) fn ic_basis(&self) -> f32 {
    self.note_font_read();
    self.ic
  }

  /// Device-pixel basis for the `cap` unit.
  pub(crate) fn cap_basis(&self) -> f32 {
    self.note_font_read();
    self.cap
  }

  /// The bases this context's own font gives the units.
  pub(crate) fn units(&self) -> FontUnits {
    FontUnits {
      ch: self.ch,
      ex: self.ex,
      ic: self.ic,
      cap: self.cap,
    }
  }

  /// The bases of the root-relative units, Blink's `FontSizes` of the root style.
  pub(crate) fn root_units_basis(&self) -> FontUnits {
    self.note_font_read();
    self.root_units.unwrap_or_else(|| self.units())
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
