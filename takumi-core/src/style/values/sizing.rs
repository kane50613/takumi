use std::{cell::Cell, rc::Rc};

use typed_builder::TypedBuilder;

use crate::{
  geometry::Size,
  style::values::length::Unit,
  viewport::{ColorScheme, Viewport},
};

/// What a layout read from the box an SVG image draws in, which a drawing reused in another box
/// must match.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct HostReads {
  /// The box's `color`, which `currentColor` resolves to.
  pub(crate) color: bool,
  /// The registered fonts, which text draws with and `ch`, `ex`, `lh`, and `rlh` measure.
  pub(crate) fonts: bool,
  /// The files the host loaded for `@font-face` rules, which the rules of the image read.
  pub(crate) font_files: bool,
}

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
  /// What the SVG layout whose contexts share it has read from its host so far.
  #[builder(default, setter(skip))]
  pub(crate) host_reads: Option<Rc<Cell<HostReads>>>,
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
  /// Pixel basis for the `cap` unit: the cap height of the primary font, as Blink's
  /// `FontSizes::Cap`, or half the font size where no font is read, as `ex` takes it.
  #[builder(default = viewport.to_device(viewport.font_size) / 2.0)]
  pub(crate) cap: f32,
  /// The root element's `cap` basis, once the root resolved it.
  #[builder(default)]
  pub(crate) root_cap: Option<f32>,
  /// The used color scheme of the element, which `light-dark()` picks a colour by.
  #[builder(default, setter(skip))]
  pub(crate) color_scheme: ColorScheme,
}

/// The pixel bases the `ch`, `ex`, and `cap` units read from the primary font.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FontUnits {
  pub(crate) ch: f32,
  pub(crate) ex: f32,
  pub(crate) cap: f32,
}

/// What a relative length unit is measured by, in device px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum UnitBasis {
  /// One unit is this long.
  Whole(f32),
  /// One unit is a hundredth of this.
  Hundredth(f32),
}

impl SizingContext {
  /// What the relative `unit` is measured by, `None` for any other unit.
  pub(crate) fn unit_basis(&self, unit: Unit) -> Option<UnitBasis> {
    use UnitBasis::{Hundredth, Whole};

    let viewport_width = || self.viewport.unit_width();
    let viewport_height = || self.viewport.unit_height();

    // A render has no retractable UA chrome, so Blink's small, large and dynamic viewports are one
    // size, and horizontal-tb, the only writing mode takumi lays out, puts the inline axis across.
    Some(match unit {
      Unit::Em => Whole(self.font_size),
      Unit::Rem => Whole(self.rem_basis()),
      Unit::Ex => Whole(self.ex_basis()),
      Unit::Cap => Whole(self.cap_basis()),
      Unit::Rcap => Whole(self.root_cap_basis()),
      Unit::Ch => Whole(self.ch_basis()),
      Unit::Lh => Whole(self.lh_basis()),
      Unit::Rlh => Whole(self.root_line_height_basis()),
      Unit::Vw
      | Unit::Vi
      | Unit::Svw
      | Unit::Svi
      | Unit::Lvw
      | Unit::Lvi
      | Unit::Dvw
      | Unit::Dvi => Hundredth(viewport_width()),
      Unit::Vh
      | Unit::Vb
      | Unit::Svh
      | Unit::Svb
      | Unit::Lvh
      | Unit::Lvb
      | Unit::Dvh
      | Unit::Dvb => Hundredth(viewport_height()),
      Unit::Vmin | Unit::Svmin | Unit::Lvmin | Unit::Dvmin => {
        Hundredth(viewport_width().min(viewport_height()))
      }
      Unit::Vmax | Unit::Svmax | Unit::Lvmax | Unit::Dvmax => {
        Hundredth(viewport_width().max(viewport_height()))
      }
      Unit::Cqw | Unit::Cqi => Hundredth(self.query_container_width()),
      Unit::Cqh | Unit::Cqb => Hundredth(self.query_container_height()),
      Unit::Cqmin => Hundredth(
        self
          .query_container_width()
          .min(self.query_container_height()),
      ),
      Unit::Cqmax => Hundredth(
        self
          .query_container_width()
          .max(self.query_container_height()),
      ),
      _ => return None,
    })
  }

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
      host_reads: self.host_reads.clone(),
      font_size: self.to_css(self.font_size),
      root_font_size: self.root_font_size.map(|size| self.to_css(size)),
      line_height: self.to_css(self.line_height),
      root_line_height: self.root_line_height.map(|size| self.to_css(size)),
      ch: self.to_css(self.ch),
      ex: self.to_css(self.ex),
      cap: self.to_css(self.cap),
      root_cap: self.root_cap.map(|cap| self.to_css(cap)),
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

  /// The sizing a media or container query resolves its lengths in: the viewport's font.
  /// Approximate: Blink's `MediaValues` read the initial font's metrics, where takumi reads no font
  /// here, so `ch`, `ex`, and `cap` take half an em, Blink's `ex` without an x-height.
  pub(crate) fn for_media(viewport: Viewport) -> Self {
    let font_size = viewport.to_device(viewport.font_size);

    Self {
      viewport,
      container_size: Size::NONE,
      container_read: Default::default(),
      host_reads: None,
      font_size,
      root_font_size: None,
      line_height: font_size,
      root_line_height: Some(font_size),
      ch: font_size / 2.0,
      ex: font_size / 2.0,
      cap: font_size / 2.0,
      root_cap: None,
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

  /// This context noting what it, and every context made from it, reads from an SVG's host.
  #[cfg(feature = "svg")]
  pub(crate) fn noting_host_reads(self) -> Self {
    Self {
      host_reads: Some(Rc::default()),
      ..self
    }
  }

  /// Notes that something resolved against the host, in a context that notes it.
  pub(crate) fn note_host_reads(&self, reads: HostReads) {
    if let Some(host_reads) = &self.host_reads {
      let all = host_reads.get();

      host_reads.set(HostReads {
        color: all.color || reads.color,
        fonts: all.fonts || reads.fonts,
        font_files: all.font_files || reads.font_files,
      });
    }
  }

  fn note_font_read(&self) {
    self.note_host_reads(HostReads {
      fonts: true,
      ..HostReads::default()
    });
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

  /// Device-pixel basis for the `cap` unit.
  pub(crate) fn cap_basis(&self) -> f32 {
    self.note_font_read();
    self.cap
  }

  /// Device-pixel basis for the `rcap` unit, the element's own before the root resolved its.
  pub(crate) fn root_cap_basis(&self) -> f32 {
    self.note_font_read();
    self.root_cap.unwrap_or(self.cap)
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
