//! The parts Blink's theme draws inside a form control: `NativeThemeBase`
//! (`ui/native_theme/native_theme_base.cc`) for a checkbox, radio button, and progress bar, and
//! `html.css` for a meter. They are vector shapes, in Chromium's light theme.

use super::{BoxPainter, FillShape, PaintDevice, StrokeStyle};
use crate::{
  form_control::{Control, ControlPart, GaugeRegion},
  geometry::{ComputedLayout, PathCommand, Point, Size},
  layout::border::BorderProperties,
  style::{AccentColor, Affine, Appearance, Color, Direction, FillRule, Sides, SpacePair},
};

const ACCENT: Color = Color([0, 117, 255, 255]);
const BORDER: Color = Color([118, 118, 118, 255]);
const BACKGROUND: Color = Color([255, 255, 255, 255]);
/// The background a light accent color switches the control to, for contrast.
const DARK_BACKGROUND: Color = Color([59, 59, 59, 255]);
const DISABLED_PART: Color = Color([118, 118, 118, 77]);
const DISABLED_BACKGROUND: Color = Color([248, 248, 248, 255]);
const TRACK: Color = Color([239, 239, 239, 255]);
const TRACK_BORDER: Color = Color([118, 118, 118, 128]);

/// The colors an enabled or disabled control paints its parts in.
struct Palette {
  accent: Color,
  border: Color,
  background: Color,
  track: Color,
}

impl BoxPainter<'_> {
  /// Whether the theme paints `control`, its CSS border included. A `<progress>` or `<meter>`
  /// with a border or background of its own goes without the theme, as Blink's
  /// `LayoutTheme::IsControlStyled` has it.
  pub(super) fn is_themed(&self, control: Control) -> bool {
    let style = &self.context.style;
    let background = &style.background_data;

    style.misc3_data.appearance != Appearance::None
      && (control.is_checkable()
        || (self.layout().border == Default::default()
          && background.background_image.is_none()
          && background
            .background_color
            .resolve(self.context.current_color)
            .is_fully_transparent()))
  }

  /// Paints the themed `control` over the box's background.
  pub(super) fn paint_themed_control(
    &self,
    control: Control,
    origin: Point<f32>,
    device: &mut dyn PaintDevice,
  ) {
    let size = self.snapped.size();
    let origin = origin + self.snapped.offset();
    let at = Affine::translation(origin.x, origin.y);
    let palette = self.palette(control);

    match control.part {
      ControlPart::Checkbox { checked } => self.checkbox(checked, size, &palette, at, device),
      ControlPart::Radio { checked } => self.radio(checked, size, &palette, at, device),
      ControlPart::Progress { position } => {
        self.progress_bar(position, size, &palette, at, device);
      }
      ControlPart::Meter { ratio, region } => self.gauge(ratio, region, size, at, device),
    }
  }

  /// Paints what `html.css` leaves a `<progress>` or `<meter>` the theme does not paint: a square
  /// track and value in its content box. A checkbox or radio button is then its CSS box alone.
  pub(super) fn paint_plain_control(
    &self,
    control: Control,
    origin: Point<f32>,
    device: &mut dyn PaintDevice,
  ) {
    let layout = ComputedLayout {
      size: self.snapped.size(),
      ..self.layout()
    };
    let content = layout.content_box_size();
    let origin = origin + self.snapped.offset() + layout.content_box_offset();
    let (track, bar, ratio, color) = match control.part {
      ControlPart::Progress { position } => (
        Color([128, 128, 128, 255]),
        content,
        position.unwrap_or(0.0),
        Color([0, 128, 0, 255]),
      ),
      ControlPart::Meter { ratio, region } => (
        Color([221, 221, 221, 255]),
        Size {
          height: content.height / 2.0,
          ..content
        },
        ratio,
        match region {
          GaugeRegion::Optimum => Color([119, 170, 51, 255]),
          GaugeRegion::Suboptimum => Color([221, 187, 51, 255]),
          GaugeRegion::EvenLessGood => Color([221, 68, 68, 255]),
        },
      ),
      ControlPart::Checkbox { .. } | ControlPart::Radio { .. } => return,
    };

    if bar.width <= 0.0 || bar.height <= 0.0 {
      return;
    }

    let origin = origin
      + Point {
        x: 0.0,
        y: (content.height - bar.height) / 2.0,
      };
    let value = bar.width * ratio;

    device.fill_shape(
      &FillShape::Rect(bar),
      track,
      Affine::translation(origin.x, origin.y),
    );
    if value > 0.0 {
      device.fill_shape(
        &FillShape::Rect(Size {
          width: value,
          ..bar
        }),
        color,
        Affine::translation(origin.x + self.value_start(bar.width, value), origin.y),
      );
    }
  }

  /// Where a value bar of `value` begins along a track of `width`.
  fn value_start(&self, width: f32, value: f32) -> f32 {
    match self.context.style.inherited_data.direction {
      Direction::Ltr => 0.0,
      Direction::Rtl => width - value,
    }
  }

  /// The parts' colors, which `accent-color` and Blink's `GetColorSchemeForAccentColor` decide.
  fn palette(&self, control: Control) -> Palette {
    if control.disabled {
      return Palette {
        accent: DISABLED_PART,
        border: DISABLED_PART,
        background: DISABLED_BACKGROUND,
        track: TRACK,
      };
    }

    let accent = match &self.context.style.misc_inherited_data.accent_color {
      AccentColor::Auto => ACCENT,
      AccentColor::Color(color) => {
        over_canvas(color.resolve(self.context.current_color).to_rgba8())
      }
    };
    // Blink picks the color scheme by the accent color only where the control paints it.
    let unchecked = matches!(
      control.part,
      ControlPart::Checkbox { checked: false } | ControlPart::Radio { checked: false }
    );
    let is_light = !unchecked && contrast_with_white(accent) < 3.0;
    let (background, track) = if is_light {
      (DARK_BACKGROUND, DARK_BACKGROUND)
    } else {
      (BACKGROUND, TRACK)
    };

    Palette {
      accent,
      border: BORDER,
      background,
      track,
    }
  }

  /// Blink's `PaintCheckboxRadioCommon`: a box of 2px or less is one square of its border color.
  fn paint_tiny_box(
    &self,
    checked: bool,
    side: f32,
    palette: &Palette,
    at: Affine,
    device: &mut dyn PaintDevice,
  ) -> bool {
    let tiny = side <= self.context.sizing.to_device(2.0);

    if tiny {
      let color = if checked {
        palette.accent
      } else {
        palette.border
      };

      device.fill_shape(
        &FillShape::Rect(Size {
          width: side,
          height: side,
        }),
        color,
        at,
      );
    }

    tiny
  }

  fn checkbox(
    &self,
    checked: bool,
    size: Size<f32>,
    palette: &Palette,
    at: Affine,
    device: &mut dyn PaintDevice,
  ) {
    let side = size.width.min(size.height);
    let at = at * Affine::translation((size.width - side) / 2.0, (size.height - side) / 2.0);
    let radius = self.context.sizing.to_device(2.0);

    if self.paint_tiny_box(checked, side, palette, at, device) {
      return;
    }

    if !checked {
      let line = self.context.sizing.to_device(1.0);

      device.fill_shape(
        &rounded(0.0, 0.0, side, side, radius),
        palette.background,
        at,
      );
      device.stroke_shape(
        &rounded(line / 2.0, line / 2.0, side - line, side - line, radius),
        &solid(palette.border, line),
        at,
      );
      return;
    }

    let mark = [(0.2, 0.5), (0.4, 0.7), (0.8, 0.2)].map(|(x, y)| Point {
      x: side * x,
      y: side * y,
    });

    device.fill_shape(&rounded(0.0, 0.0, side, side, radius), palette.accent, at);
    device.stroke_shape(
      &FillShape::Path {
        commands: vec![
          PathCommand::MoveTo(mark[0]),
          PathCommand::LineTo(mark[1]),
          PathCommand::LineTo(mark[2]),
        ],
        rule: FillRule::NonZero,
      },
      &solid(palette.background, side * 0.16),
      at,
    );
  }

  fn radio(
    &self,
    checked: bool,
    size: Size<f32>,
    palette: &Palette,
    at: Affine,
    device: &mut dyn PaintDevice,
  ) {
    let side = size.width.min(size.height);
    let at = at * Affine::translation((size.width - side) / 2.0, (size.height - side) / 2.0);

    if self.paint_tiny_box(checked, side, palette, at, device) {
      return;
    }

    let line = self.context.sizing.to_device(1.0);
    let circle = |radius: f32| FillShape::Ellipse {
      center: Point {
        x: side / 2.0,
        y: side / 2.0,
      },
      radius: SpacePair {
        x: radius,
        y: radius,
      },
    };
    let border = if checked {
      palette.accent
    } else {
      palette.border
    };

    device.fill_shape(&circle(side / 2.0), palette.background, at);
    device.stroke_shape(&circle((side - line) / 2.0), &solid(border, line), at);
    if checked {
      device.fill_shape(&circle(side * 0.3), palette.accent, at);
    }
  }

  /// A pill half the box's height, centered in it.
  fn progress_bar(
    &self,
    position: Option<f32>,
    size: Size<f32>,
    palette: &Palette,
    at: Affine,
    device: &mut dyn PaintDevice,
  ) {
    let thickness = size.height / 2.0;
    let top = (size.height - thickness) / 2.0;
    let radius = thickness / 2.0;
    let line = self.context.sizing.to_device(1.0);
    let track = rounded(0.0, top, size.width, thickness, radius);

    device.fill_shape(&track, palette.track, at);
    match position {
      Some(position) => {
        let value = (size.width * position).floor();
        let value = if value > 0.0 { value.max(2.0) } else { 0.0 };
        let start = self.value_start(size.width, value);

        if value > 0.0 {
          device.push_clip(&track, at);
          device.fill_shape(
            &FillShape::Rect(Size {
              width: value,
              height: thickness,
            }),
            palette.accent,
            at * Affine::translation(start, top),
          );
          device.pop_clip();
        }
      }
      // An indeterminate bar's block slides to and fro, and a still frame shows where it starts.
      None => {
        let value = size.width / 5.0;
        let start = self.value_start(size.width, value);

        device.fill_shape(
          &rounded(start, top, value, thickness, radius),
          palette.accent,
          at,
        );
      }
    }
    device.stroke_shape(
      &rounded(
        line / 2.0,
        top + line / 2.0,
        size.width - line,
        thickness - line,
        radius,
      ),
      &solid(TRACK_BORDER, line),
      at,
    );
  }

  fn gauge(
    &self,
    ratio: f32,
    region: GaugeRegion,
    size: Size<f32>,
    at: Affine,
    device: &mut dyn PaintDevice,
  ) {
    let thickness = size.height / 2.0;
    let top = (size.height - thickness) / 2.0;
    let line = self.context.sizing.to_device(1.0);
    let inner = Size {
      width: size.width - 2.0 * line,
      height: thickness - 2.0 * line,
    };
    let track = rounded(0.0, top, size.width, thickness, thickness / 2.0);
    let color = match region {
      GaugeRegion::Optimum => Color([16, 124, 16, 255]),
      GaugeRegion::Suboptimum => Color([255, 185, 0, 255]),
      GaugeRegion::EvenLessGood => Color([216, 59, 1, 255]),
    };
    let value = inner.width * ratio;

    device.fill_shape(&track, TRACK, at);
    if value > 0.0 && inner.height > 0.0 {
      let start = line + self.value_start(inner.width, value);

      device.push_clip(
        &rounded(
          line,
          top + line,
          inner.width,
          inner.height,
          inner.height / 2.0,
        ),
        at,
      );
      device.fill_shape(
        &FillShape::Rect(Size {
          width: value,
          height: inner.height,
        }),
        color,
        at * Affine::translation(start, top + line),
      );
      device.pop_clip();
    }
    device.stroke_shape(
      &rounded(
        line / 2.0,
        top + line / 2.0,
        size.width - line,
        thickness - line,
        thickness / 2.0,
      ),
      &solid(DISABLED_PART, line),
      at,
    );
  }
}

/// A rectangle with circular corners of `radius`, at (`x`, `y`) in the box.
fn rounded(x: f32, y: f32, width: f32, height: f32, radius: f32) -> FillShape {
  let radius = radius.min(width / 2.0).min(height / 2.0).max(0.0);

  FillShape::RoundedRect {
    border: BorderProperties {
      radius: Sides(
        [SpacePair {
          x: radius,
          y: radius,
        }; 4],
      ),
      ..Default::default()
    },
    size: Size { width, height },
    offset: Point { x, y },
  }
}

fn solid(color: Color, width: f32) -> StrokeStyle {
  StrokeStyle {
    color,
    width,
    dash: None,
    round_cap: false,
  }
}

/// Blink's `GetAccentColor`: a translucent accent color composited over `Canvas`, white.
fn over_canvas(Color([red, green, blue, alpha]): Color) -> Color {
  let blend = |channel: u8| {
    let covered = u16::from(channel) * u16::from(alpha) + 255 * u16::from(255 - alpha);

    ((covered + 127) / 255) as u8
  };

  Color([blend(red), blend(green), blend(blue), 255])
}

/// The WCAG contrast ratio of `color` against white.
fn contrast_with_white(Color([red, green, blue, _]): Color) -> f32 {
  let linear = |channel: u8| {
    let channel = f32::from(channel) / 255.0;

    if channel <= 0.040_45 {
      channel / 12.92
    } else {
      ((channel + 0.055) / 1.055).powf(2.4)
    }
  };

  1.05 / (0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue) + 0.05)
}
