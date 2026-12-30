//! Compact SVG path `d` data, as SVG output and the paint document write it.

use std::{
  f64::consts::{FRAC_PI_2, TAU},
  fmt::{self, Write as _},
};

use crate::{
  geometry::{PathCommand, Point, Rect},
  style::{Affine, values::number},
};

/// Numbers a single path command serializes (a cubic carries three coordinate
/// pairs), used with [`APPROX_CHARS_PER_NUMBER`] to presize the path buffer.
const NUMBERS_PER_COMMAND: usize = 6;

/// Compact SVG path `d` data, eliding repeated commands and separators the grammar does not need.
pub struct PathData {
  out: String,
  prev_was_number: bool,
  prev_had_dot: bool,
  last_command: Option<u8>,
}

impl PathData {
  /// Path commands up to the first error and whether all parsed, normalized as Blink's
  /// `SVGPathNormalizer`.
  pub fn parse(text: &str) -> (Vec<PathCommand>, bool) {
    let mut scanner = Scanner::new(text);
    let mut normalizer = Normalizer::default();

    loop {
      scanner.skip_spaces();
      if scanner.at_end() {
        return (normalizer.commands, true);
      }

      let kept = normalizer.commands.len();

      if normalizer.segment(&mut scanner).is_none() {
        normalizer.commands.truncate(kept);
        return (normalizer.commands, false);
      }
    }
  }

  /// An empty path with room for `capacity` bytes.
  pub fn with_capacity(capacity: usize) -> Self {
    Self {
      out: String::with_capacity(capacity),
      prev_was_number: false,
      prev_had_dot: false,
      last_command: None,
    }
  }

  /// Writes a command letter unless the grammar lets it repeat implicitly. Pairs after a moveto
  /// are linetos, so a second moveto keeps its letter.
  pub fn command(&mut self, letter: u8) {
    let elide = matches!(self.last_command, Some(prev) if (prev == letter && !matches!(letter, b'M' | b'm'))
      || (prev == b'M' && letter == b'L')
      || (prev == b'm' && letter == b'l'));
    if !elide {
      self.out.push(letter as char);
      self.prev_was_number = false;
    }
    self.last_command = Some(letter);
  }

  /// Writes a number.
  pub fn number(&mut self, value: f32) {
    let mut buf = NumBuf::new();
    let text = Num(value).format(&mut buf);
    let first = text.as_bytes()[0];
    if self.prev_was_number && first != b'-' && !(first == b'.' && self.prev_had_dot) {
      self.out.push(' ');
    }
    self.out.push_str(text);
    self.prev_was_number = true;
    self.prev_had_dot = text.contains('.');
  }

  /// Writes a coordinate pair.
  pub fn pair(&mut self, x: f32, y: f32) {
    self.number(x);
    self.number(y);
  }

  /// Closes the subpath.
  pub fn close(&mut self) {
    self.out.push('Z');
    self.prev_was_number = false;
    self.last_command = None;
  }

  /// The path data written so far.
  pub fn into_string(self) -> String {
    self.out
  }
}

/// Path coordinates keep two decimals, one fewer than [`Num`], whose transforms multiply error.
const PATH_COORD_FACTOR: f32 = 100.0;
/// Tolerance (one grid step) for treating a curve's control point as the exact
/// reflection of the previous one, enabling the `s`/`t` shorthands.
const REFLECT_TOLERANCE: f32 = 1.0 / PATH_COORD_FACTOR;

/// Rounds a path coordinate to the grid path data keeps.
pub fn quantize_path(value: f32) -> f32 {
  (value * PATH_COORD_FACTOR).round() / PATH_COORD_FACTOR
}

/// Appends relative path data for `commands` under `transform` directly into `out`, carrying
/// rounding error forward so contours stay closed, as SVGO's `convertPathData` does.
pub fn write_path_data(out: &mut String, commands: &[PathCommand], transform: Affine) {
  let [a, b, c, d, e, f] = transform.to_cols_array();
  out.reserve(commands.len() * NUMBERS_PER_COMMAND * APPROX_CHARS_PER_NUMBER);
  let mut emit = RelEmit {
    path: PathData {
      out: std::mem::take(out),
      prev_was_number: false,
      prev_had_dot: false,
      last_command: None,
    },
    pen: Point::ZERO,
    start: None,
    previous: PreviousControl::None,
  };

  for command in commands {
    emit.push(command.map_points(|p| Point::new(a * p.x + c * p.y + e, b * p.x + d * p.y + f)));
  }
  *out = emit.path.into_string();
}

/// Serializes `commands` under `transform` to relative path data, carrying rounding error forward
/// so contours stay closed, as SVGO's `convertPathData` does.
pub fn path_data(commands: &[PathCommand], transform: Affine) -> String {
  let mut out = String::new();
  write_path_data(&mut out, commands, transform);
  out
}

/// The control point of the previous curve, which a smooth curve reflects.
#[derive(Clone, Copy, Default)]
enum PreviousControl<T> {
  #[default]
  None,
  Cubic(Point<T>),
  Quad(Point<T>),
}

/// Writes relative commands into a [`PathData`] from the quantized pen position.
struct RelEmit {
  path: PathData,
  pen: Point<f32>,
  /// Where the subpath starts, none before the first.
  start: Option<Point<f32>>,
  previous: PreviousControl<f32>,
}

impl RelEmit {
  fn push(&mut self, command: PathCommand) {
    let pen = self.pen;
    let relative = |to: Point<f32>| (to - pen).map(quantize_path);
    let reflects = |first: Point<f32>, control: Point<f32>| {
      let off = first - (pen.scale(2.0) - control);

      off.x.abs() < REFLECT_TOLERANCE && off.y.abs() < REFLECT_TOLERANCE
    };
    let mut previous = PreviousControl::None;

    match command {
      PathCommand::MoveTo(to) => {
        let by = relative(to);

        self
          .path
          .command(if self.start.is_some() { b'm' } else { b'M' });
        self.pair(by);
        self.advance(by);
        self.start = Some(self.pen);
      }
      PathCommand::LineTo(to) => {
        let by = relative(to);

        if by == Point::ZERO {
          return;
        }
        if by.y == 0.0 {
          self.path.command(b'h');
          self.path.number(by.x);
        } else if by.x == 0.0 {
          self.path.command(b'v');
          self.path.number(by.y);
        } else {
          self.path.command(b'l');
          self.pair(by);
        }
        self.advance(by);
      }
      PathCommand::QuadTo(control, to) => {
        let control = match self.previous {
          PreviousControl::Quad(last) if reflects(control, last) => {
            self.path.command(b't');
            pen.scale(2.0) - last
          }
          _ => {
            self.path.command(b'q');
            self.pair(relative(control));
            pen + relative(control)
          }
        };

        self.pair(relative(to));
        self.advance(relative(to));
        previous = PreviousControl::Quad(control);
      }
      PathCommand::CubicTo(first, second, to) => {
        if matches!(self.previous, PreviousControl::Cubic(last) if reflects(first, last)) {
          self.path.command(b's');
        } else {
          self.path.command(b'c');
          self.pair(relative(first));
        }
        self.pair(relative(second));
        self.pair(relative(to));
        self.advance(relative(to));
        previous = PreviousControl::Cubic(pen + relative(second));
      }
      PathCommand::Close => {
        self.path.close();
        self.pen = self.start.unwrap_or(pen);
      }
    }
    self.previous = previous;
  }

  fn pair(&mut self, by: Point<f32>) {
    self.path.pair(by.x, by.y);
  }

  /// Moves the pen by an already quantized distance.
  fn advance(&mut self, by: Point<f32>) {
    self.pen = (self.pen + by).map(quantize_path);
  }
}

/// Builds the `d` data for an axis-aligned rectangle from its edges.
pub fn edges_path_data(edges: Rect<f32>) -> String {
  let mut path = PathData::with_capacity(5 * APPROX_CHARS_PER_NUMBER);
  path.command(b'M');
  path.pair(edges.left, edges.top);
  path.command(b'H');
  path.number(edges.right);
  path.command(b'V');
  path.number(edges.bottom);
  path.command(b'H');
  path.number(edges.left);
  path.close();
  path.into_string()
}

/// Coordinates, dimensions, and opacities keep three decimals.
const COORD_FACTOR: f32 = 1000.0;

/// Rough characters one quantized number serializes to, used to presize buffers.
pub const APPROX_CHARS_PER_NUMBER: usize = 8;

/// A number for SVG output on [`COORD_FACTOR`]'s grid, `0` when not finite.
pub struct Num(pub f32);

/// Stack buffer for one formatted number. 48 bytes holds any `f32` Display.
pub struct NumBuf {
  bytes: [u8; 48],
  len: usize,
}

impl Default for NumBuf {
  fn default() -> Self {
    Self::new()
  }
}

impl NumBuf {
  /// Creates an empty stack buffer for formatting a [`Num`].
  pub const fn new() -> Self {
    Self {
      bytes: [0; 48],
      len: 0,
    }
  }

  fn push(&mut self, byte: u8) {
    self.bytes[self.len] = byte;
    self.len += 1;
  }

  /// Writes `digits` decimal digits of `value`, zero-padded on the left.
  fn push_digits(&mut self, value: u32, digits: usize) {
    for place in (0..digits).rev() {
      self.push(b'0' + (value / 10u32.pow(place as u32) % 10) as u8);
    }
  }

  fn as_str(&self) -> &str {
    str::from_utf8(&self.bytes[..self.len]).unwrap_or("0")
  }
}

impl fmt::Write for NumBuf {
  fn write_str(&mut self, s: &str) -> fmt::Result {
    let end = self.len + s.len();
    if end > self.bytes.len() {
      return Err(fmt::Error);
    }
    self.bytes[self.len..end].copy_from_slice(s.as_bytes());
    self.len = end;
    Ok(())
  }
}

impl Num {
  /// Formats the number into `buf` and returns its text.
  pub fn format<'b>(&self, buf: &'b mut NumBuf) -> &'b str {
    buf.len = 0;

    if !self.0.is_finite() {
      return "0";
    }
    let units = (self.0 * COORD_FACTOR).round();
    if units == 0.0 {
      return "0";
    }
    // An `f32` round-trips every decimal of up to six significant digits, so the shortest
    // representation of `units / COORD_FACTOR` is that decimal as written.
    if units.abs() < 1_000_000.0 {
      let units = units as i32;
      let magnitude = units.unsigned_abs();
      let (whole, mut fraction) = (magnitude / 1000, magnitude % 1000);

      if units < 0 {
        buf.push(b'-');
      }
      if whole > 0 {
        buf.push_digits(whole, whole.ilog10() as usize + 1);
      }
      if fraction > 0 {
        let mut digits = 3;

        while fraction % 10 == 0 {
          fraction /= 10;
          digits -= 1;
        }
        buf.push(b'.');
        buf.push_digits(fraction, digits);
      }
      return buf.as_str();
    }
    let _ = write!(buf, "{}", units / COORD_FACTOR);
    buf.as_str()
  }
}

impl fmt::Display for Num {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(self.format(&mut NumBuf::new()))
  }
}

impl PathData {
  /// The points of a `points` attribute: pairs of numbers, up to the first thing that is not one.
  #[cfg(feature = "svg")]
  pub(crate) fn parse_points(text: &str) -> Vec<Point<f32>> {
    let mut scanner = Scanner::new(text);
    let mut points = Vec::new();

    while let Some(point) = scanner.pair() {
      points.push(single(point));
    }
    points
  }
}

/// Reads the numbers of an SVG attribute byte by byte, after svgtypes' `Stream`.
struct Scanner<'a> {
  bytes: &'a [u8],
  position: usize,
}

struct Arc {
  radii: Point<f64>,
  rotation: f64,
  large_arc: bool,
  sweep: bool,
}

impl<'a> Scanner<'a> {
  fn new(text: &'a str) -> Self {
    Self {
      bytes: text.as_bytes(),
      position: 0,
    }
  }

  fn at_end(&self) -> bool {
    self.position >= self.bytes.len()
  }

  fn peek(&self) -> Option<u8> {
    self.bytes.get(self.position).copied()
  }

  fn skip_spaces(&mut self) {
    while self
      .peek()
      .is_some_and(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r'))
    {
      self.position += 1;
    }
  }

  /// A number, where `e` not followed by `m` or `x` starts an exponent.
  fn number(&mut self) -> Option<f64> {
    self.skip_spaces();

    let (number, length) = number::read(self.bytes.get(self.position..)?)?;

    self.position += length;

    // An exponent without digits, unless it is the unit `em` or `ex`.
    if matches!(self.peek(), Some(b'e' | b'E'))
      && !matches!(self.bytes.get(self.position + 1), Some(b'm' | b'x'))
    {
      return None;
    }

    (number as f32).is_finite().then_some(number)
  }

  /// A number followed by its optional comma separator.
  fn list_number(&mut self) -> Option<f64> {
    if self.at_end() {
      return None;
    }

    let number = self.number()?;

    self.skip_spaces();
    self.skip_comma();

    Some(number)
  }

  fn skip_comma(&mut self) {
    if self.peek() == Some(b',') {
      self.position += 1;
    }
  }

  /// An arc flag, which may sit directly against the next one without a separator.
  fn flag(&mut self) -> Option<bool> {
    self.skip_spaces();

    let flag = match self.peek()? {
      b'0' => false,
      b'1' => true,
      _ => return None,
    };

    self.position += 1;
    self.skip_spaces();
    self.skip_comma();
    self.skip_spaces();

    Some(flag)
  }

  fn pair(&mut self) -> Option<Point<f64>> {
    Some(Point::new(self.list_number()?, self.list_number()?))
  }
}

/// Reads segments, makes them absolute and appends them as [`PathCommand`]s, after svgtypes'
/// `SimplifyingPathParser`.
#[derive(Default)]
struct Normalizer {
  commands: Vec<PathCommand>,
  /// The last command letter, which a number with no letter repeats.
  letter: Option<u8>,
  current: Point<f64>,
  subpath_start: Point<f64>,
  previous: PreviousControl<f64>,
  closed: bool,
}

impl Normalizer {
  /// Appends the next segment, none where it does not parse or a coordinate overflows `f32`. What
  /// a failed one appended is for the caller to drop.
  fn segment(&mut self, scanner: &mut Scanner) -> Option<()> {
    let first = scanner.peek()?;
    let letter = match (first, self.letter) {
      (b'M' | b'm', _) => first,
      (_, None) => return None,
      _ if b"zlhvcsqtaZLHVCSQTA".contains(&first) => first,
      // A moveto repeats as a lineto.
      (b'0'..=b'9' | b'.' | b'-' | b'+', Some(b'M' | b'L')) => b'L',
      (b'0'..=b'9' | b'.' | b'-' | b'+', Some(b'm' | b'l')) => b'l',
      (b'0'..=b'9' | b'.' | b'-' | b'+', Some(last)) if !matches!(last, b'Z' | b'z') => last,
      _ => return None,
    };

    if first.is_ascii_alphabetic() {
      scanner.position += 1;
    }
    self.letter = Some(letter);

    let origin = if letter.is_ascii_uppercase() {
      Point::new(0.0, 0.0)
    } else {
      self.current
    };
    let current = self.current;
    let mut pair = || Some(origin + scanner.pair()?);
    let mut previous = PreviousControl::None;

    match letter.to_ascii_lowercase() {
      b'm' => {
        let to = pair()?;

        self.move_to(to)?;
      }
      b'l' => {
        let to = pair()?;

        self.draw(PathCommand::LineTo(single(to)), to)?;
      }
      b'h' => {
        let to = Point::new(origin.x + scanner.list_number()?, current.y);

        self.draw(PathCommand::LineTo(single(to)), to)?;
      }
      b'v' => {
        let to = Point::new(current.x, origin.y + scanner.list_number()?);

        self.draw(PathCommand::LineTo(single(to)), to)?;
      }
      smooth @ (b'c' | b's') => {
        let first = match self.previous {
          _ if smooth == b'c' => pair()?,
          PreviousControl::Cubic(control) => reflected(control, current),
          _ => current,
        };
        let (second, to) = (pair()?, pair()?);

        self.draw(
          PathCommand::CubicTo(single(first), single(second), single(to)),
          to,
        )?;
        previous = PreviousControl::Cubic(second);
      }
      smooth @ (b'q' | b't') => {
        let control = match self.previous {
          _ if smooth == b'q' => pair()?,
          PreviousControl::Quad(control) => reflected(control, current),
          _ => current,
        };
        let to = pair()?;

        self.draw(PathCommand::QuadTo(single(control), single(to)), to)?;
        previous = PreviousControl::Quad(control);
      }
      b'a' => {
        let arc = Arc {
          radii: scanner.pair()?,
          rotation: scanner.list_number()?,
          large_arc: scanner.flag()?,
          sweep: scanner.flag()?,
        };
        let to = origin + scanner.pair()?;

        for command in arc.commands(current, to) {
          self.draw(command, to)?;
        }
      }
      _ => {
        if !self.closed {
          self.commands.push(PathCommand::Close);
        }
        self.current = self.subpath_start;
        self.closed = true;
      }
    }
    self.previous = previous;
    Some(())
  }

  /// A moveto right after a moveto replaces it, as [`crate::path::PathBuilder::move_to`] does.
  fn move_to(&mut self, point: Point<f64>) -> Option<()> {
    let command = finite(PathCommand::MoveTo(single(point)))?;

    if let Some(last @ PathCommand::MoveTo(_)) = self.commands.last_mut() {
      *last = command;
    } else {
      self.commands.push(command);
    }
    self.current = point;
    self.subpath_start = point;
    self.closed = false;
    Some(())
  }

  /// Appends `command`, which ends at `to`, in a new subpath after a close.
  fn draw(&mut self, command: PathCommand, to: Point<f64>) -> Option<()> {
    if self.closed {
      self.move_to(self.subpath_start)?;
    }
    self.commands.push(finite(command)?);
    self.current = to;
    Some(())
  }
}

/// `command`, none where a coordinate is not finite.
fn finite(command: PathCommand) -> Option<PathCommand> {
  let mut finite = true;

  command.map_points(|point| {
    finite &= point.is_finite();
    point
  });
  finite.then_some(command)
}

/// `control` on the other side of `center`.
fn reflected(control: Point<f64>, center: Point<f64>) -> Point<f64> {
  Point::new(center.x * 2.0 - control.x, center.y * 2.0 - control.y)
}

impl Arc {
  /// The arc from `from` to `to` as at most four cubics, or a line where it is straight. Blink's
  /// `SVGPathNormalizer::DecomposeArcToCubic` (core/svg/svg_path_parser.cc).
  fn commands(&self, from: Point<f64>, to: Point<f64>) -> Vec<PathCommand> {
    self
      .cubics(from, to)
      .unwrap_or_else(|| vec![PathCommand::LineTo(single(to))])
  }

  fn cubics(&self, from: Point<f64>, to: Point<f64>) -> Option<Vec<PathCommand>> {
    let angle = self.rotation.to_radians();
    let Point { x: rx, y: ry } = self.radii.map(f64::abs);

    if rx == 0.0 || ry == 0.0 || from == to {
      return None;
    }

    let middle = rotated(
      Point::new((from.x - to.x) * 0.5, (from.y - to.y) * 0.5),
      -angle,
    );
    // Radii too small to reach both ends grow until they do.
    let growth = ((middle.x / rx).powi(2) + (middle.y / ry).powi(2))
      .max(1.0)
      .sqrt();
    let (rx, ry) = (rx * growth, ry * growth);
    let [start, end] = [from, to].map(|point| {
      let Point { x, y } = rotated(point, -angle);

      Point::new(x / rx, y / ry)
    });
    let delta = end - start;
    let mut scale_factor = (1.0 / (delta.x * delta.x + delta.y * delta.y) - 0.25)
      .max(0.0)
      .sqrt()
      .min(f64::from(f32::MAX));

    if self.sweep == self.large_arc {
      scale_factor = -scale_factor;
    }

    let center = Point::new(
      (start.x + end.x) * 0.5 - delta.y * scale_factor,
      (start.y + end.y) * 0.5 + delta.x * scale_factor,
    );
    let theta = (start.y - center.y).atan2(start.x - center.x);
    let mut sweep = (end.y - center.y).atan2(end.x - center.x) - theta;

    if sweep < 0.0 && self.sweep {
      sweep += TAU;
    } else if sweep > 0.0 && !self.sweep {
      sweep -= TAU;
    }

    if !sweep.is_finite() {
      return None;
    }

    // The extra 0.001 keeps a quarter turn that atan2 rounds a little over from becoming two cubics.
    let segments = (sweep / (FRAC_PI_2 + 0.001)).abs().ceil();
    let step = sweep / segments;
    let tangent = (8.0 / 6.0) * (0.25 * step).tan();

    if !tangent.is_finite() {
      return None;
    }

    // The point at `angle` on the unit circle, `along` its tangent there.
    let point = |index: f64, along: f64| {
      let (sin, cos) = (theta + index * step).sin_cos();
      let (x, y) = (cos - along * sin + center.x, sin + along * cos + center.y);

      single(rotated(Point::new(x * rx, y * ry), angle))
    };

    Some(
      (0..segments as usize)
        .map(|index| {
          let index = index as f64;

          PathCommand::CubicTo(
            point(index, tangent),
            point(index + 1.0, -tangent),
            point(index + 1.0, 0.0),
          )
        })
        .collect(),
    )
  }
}

impl PathData {
  /// The commands of the clockwise arc of less than half a turn from `from` to `to` on an ellipse
  /// with radii `rx` and `ry`, as the corners of a `rect` and the sides of an `ellipse` take.
  #[cfg(feature = "svg")]
  pub(crate) fn corner_arc(from: (f32, f32), to: (f32, f32), rx: f32, ry: f32) -> Vec<PathCommand> {
    let point = |(x, y): (f32, f32)| Point::new(f64::from(x), f64::from(y));

    Arc {
      radii: point((rx, ry)),
      rotation: 0.0,
      large_arc: false,
      sweep: true,
    }
    .commands(point(from), point(to))
  }
}

/// `point` turned by `angle` radians.
fn rotated(point: Point<f64>, angle: f64) -> Point<f64> {
  let (sin, cos) = angle.sin_cos();

  Point::new(point.x * cos - point.y * sin, point.x * sin + point.y * cos)
}

fn single(point: Point<f64>) -> Point<f32> {
  point.map(|value| value as f32)
}

#[cfg(test)]
mod tests {
  use super::*;

  /// A reused buffer holds only the latest number, however many it has formatted.
  #[test]
  fn a_reused_buffer_formats_each_number_alone() {
    let mut buf = NumBuf::new();

    for _ in 0..100 {
      assert_eq!(Num(1.0).format(&mut buf), "1");
    }
    assert_eq!(Num(2.5).format(&mut buf), "2.5");
  }

  /// `Num` as float `Display` prints it, the integer-part zero dropped.
  fn displayed(value: f32) -> String {
    if !value.is_finite() {
      return "0".into();
    }
    let value = (value * COORD_FACTOR).round() / COORD_FACTOR;
    if value == 0.0 {
      return "0".into();
    }
    let text = value.to_string();
    if let Some(rest) = text.strip_prefix("0.") {
      format!(".{rest}")
    } else if let Some(rest) = text.strip_prefix("-0.") {
      format!("-.{rest}")
    } else {
      text
    }
  }

  #[test]
  fn num_matches_float_display() {
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    // `TAKUMI_FUZZ_ITERS` runs the differential longer, as the fuzz host does.
    let iterations = std::env::var("TAKUMI_FUZZ_ITERS")
      .ok()
      .and_then(|iterations| iterations.parse().ok())
      .unwrap_or(200_000_u64);

    for index in 0..iterations {
      state ^= state << 13;
      state ^= state >> 7;
      state ^= state << 17;

      let value = match index % 4 {
        0 => f32::from_bits(state as u32),
        1 => ((state % 2_000_000) as f32 - 1_000_000.0) / 1000.0,
        2 => ((state % 200_000_000) as f32 - 100_000_000.0) / 7919.0,
        _ => (state as u32 as f32 / u32::MAX as f32 - 0.5) * 4.0,
      };

      assert_formats_as_displayed(value);
    }
    for value in [
      f32::NAN,
      -f32::NAN,
      f32::INFINITY,
      f32::NEG_INFINITY,
      -0.0,
      f32::MIN_POSITIVE,
      f32::from_bits(1),
      -f32::from_bits(1),
      999_999.94,
      -999_999.94,
      1_000_000.0,
      16_777_217.0,
      f32::MAX,
      f32::MIN,
      999.9995,
      -999.9995,
      1000.0,
      0.0005,
      -0.0004,
    ] {
      assert_formats_as_displayed(value);
    }
  }

  /// `value` formats as [`displayed`] prints it, within the stack buffer.
  fn assert_formats_as_displayed(value: f32) {
    let mut buf = NumBuf::new();
    let text = Num(value).format(&mut buf);

    assert_eq!(text, displayed(value), "{value:?}");
    assert!(text.len() < NumBuf::new().bytes.len(), "{value:?}");
  }

  /// Path data under any finite or non-finite coordinates and transform holds only the grammar's
  /// letters, digits, signs, dots, and spaces.
  #[test]
  fn hostile_coordinates_keep_path_data_in_its_grammar() {
    let values = [
      f32::NAN,
      f32::INFINITY,
      f32::NEG_INFINITY,
      f32::MAX,
      f32::MIN,
      f32::from_bits(1),
      -0.0,
      1e30,
    ];

    for &x in &values {
      for &y in &values {
        let commands = [
          PathCommand::MoveTo(Point { x, y }),
          PathCommand::LineTo(Point { x: y, y: x }),
          PathCommand::QuadTo(Point { x, y }, Point { x: 1.0, y }),
          PathCommand::CubicTo(Point { x, y }, Point { x: y, y: x }, Point { x, y: 2.0 }),
          PathCommand::Close,
        ];

        for transform in [
          Affine::IDENTITY,
          Affine::scale(x, y),
          Affine::translation(x, y),
        ] {
          let data = path_data(&commands, transform);

          assert!(
            data
              .bytes()
              .all(|byte| byte.is_ascii_alphanumeric() || b"-. ".contains(&byte)),
            "{x:?} {y:?} {transform:?}: {data}"
          );
        }
      }
    }
  }

  fn build(f: impl FnOnce(&mut PathData)) -> String {
    let mut path = PathData::with_capacity(0);
    f(&mut path);
    path.into_string()
  }

  #[test]
  fn drops_separator_only_when_grammar_allows() {
    // digit-led number needs a separator; minus and `.`-after-`.` do not.
    assert_eq!(
      build(|p| {
        p.command(b'L');
        p.pair(10.0, 10.0);
      }),
      "L10 10"
    );
    assert_eq!(
      build(|p| {
        p.command(b'L');
        p.pair(10.0, -5.0);
      }),
      "L10-5"
    );
    assert_eq!(
      build(|p| {
        p.command(b'L');
        p.pair(0.5, 0.5);
      }),
      "L.5.5"
    );
    // `.`-led after an integer must keep the separator or it would merge.
    assert_eq!(
      build(|p| {
        p.command(b'L');
        p.pair(1.0, 0.5);
      }),
      "L1 .5"
    );
    assert_eq!(
      build(|p| {
        p.command(b'L');
        p.pair(1.5, 0.5);
      }),
      "L1.5.5"
    );
  }

  #[test]
  fn elides_repeated_and_moveto_implicit_line() {
    let path = build(|p| {
      p.command(b'M');
      p.pair(0.0, 0.0);
      p.command(b'L');
      p.pair(1.0, 1.0);
      p.command(b'L');
      p.pair(2.0, 2.0);
    });
    assert_eq!(path, "M0 0 1 1 2 2");
  }

  fn pt(x: f32, y: f32) -> Point<f32> {
    Point::new(x, y)
  }

  #[test]
  fn path_data_is_relative_with_hv_shorthands() {
    let commands = [
      PathCommand::MoveTo(pt(10.0, 10.0)),
      PathCommand::LineTo(pt(20.0, 10.0)),
      PathCommand::LineTo(pt(20.0, 20.0)),
      PathCommand::Close,
    ];
    assert_eq!(path_data(&commands, Affine::IDENTITY), "M10 10h10v10Z");
  }

  #[test]
  fn path_data_uses_smooth_cubic_shorthand() {
    // The second cubic's first control is the reflection of the first cubic's
    // second control about the join, so it collapses to `s`.
    let commands = [
      PathCommand::MoveTo(pt(0.0, 0.0)),
      PathCommand::CubicTo(pt(0.0, 5.0), pt(5.0, 5.0), pt(5.0, 0.0)),
      PathCommand::CubicTo(pt(5.0, -5.0), pt(10.0, -5.0), pt(10.0, 0.0)),
    ];
    assert_eq!(
      path_data(&commands, Affine::IDENTITY),
      "M0 0c0 5 5 5 5 0s5-5 5 0"
    );
  }

  #[test]
  fn path_data_quantizes_to_two_decimals() {
    let commands = [
      PathCommand::MoveTo(pt(0.0, 0.0)),
      PathCommand::LineTo(pt(1.2345, 6.789)),
    ];
    assert_eq!(path_data(&commands, Affine::IDENTITY), "M0 0l1.23 6.79");
  }

  #[test]
  fn consecutive_moves_keep_their_letter() {
    let commands = [
      PathCommand::MoveTo(pt(0.0, 0.0)),
      PathCommand::LineTo(pt(10.0, 0.0)),
      PathCommand::MoveTo(pt(20.0, 0.0)),
      PathCommand::MoveTo(pt(30.0, 5.0)),
      PathCommand::LineTo(pt(40.0, 5.0)),
    ];
    assert_eq!(
      path_data(&commands, Affine::IDENTITY),
      "M0 0h10m10 0m10 5h10"
    );
  }

  #[test]
  fn close_forces_next_command_letter() {
    let path = build(|p| {
      p.command(b'M');
      p.pair(0.0, 0.0);
      p.close();
      p.command(b'M');
      p.pair(1.0, 1.0);
    });
    assert_eq!(path, "M0 0ZM1 1");
  }

  fn p(x: f32, y: f32) -> Point<f32> {
    Point::new(x, y)
  }

  fn parsed(text: &str) -> Vec<PathCommand> {
    PathData::parse(text).0
  }

  #[test]
  fn a_moveto_followed_by_pairs_continues_as_linetos() {
    assert_eq!(
      parsed("m 30 40 110 120 -20 -130"),
      [
        PathCommand::MoveTo(p(30.0, 40.0)),
        PathCommand::LineTo(p(140.0, 160.0)),
        PathCommand::LineTo(p(120.0, 30.0)),
      ]
    );
  }

  #[test]
  fn a_command_after_close_starts_at_the_subpath_start() {
    assert_eq!(
      parsed("M 10 20 L 30 40 Z L 50 60"),
      [
        PathCommand::MoveTo(p(10.0, 20.0)),
        PathCommand::LineTo(p(30.0, 40.0)),
        PathCommand::Close,
        PathCommand::MoveTo(p(10.0, 20.0)),
        PathCommand::LineTo(p(50.0, 60.0)),
      ]
    );
  }

  #[test]
  fn a_relative_moveto_after_close_is_relative_to_the_subpath_start() {
    assert_eq!(
      parsed("M 10 10 L 20 20 z m 5 5"),
      [
        PathCommand::MoveTo(p(10.0, 10.0)),
        PathCommand::LineTo(p(20.0, 20.0)),
        PathCommand::Close,
        PathCommand::MoveTo(p(15.0, 15.0)),
      ]
    );
  }

  #[test]
  fn repeated_closes_collapse() {
    assert_eq!(
      parsed("M 10 20 L 30 40 Z Z Z"),
      [
        PathCommand::MoveTo(p(10.0, 20.0)),
        PathCommand::LineTo(p(30.0, 40.0)),
        PathCommand::Close,
      ]
    );
  }

  #[test]
  fn consecutive_movetos_collapse() {
    assert_eq!(
      parsed("M 10 10 M 20 20 L 30 30"),
      [
        PathCommand::MoveTo(p(20.0, 20.0)),
        PathCommand::LineTo(p(30.0, 30.0)),
      ]
    );
  }

  #[test]
  fn smooth_curves_reflect_the_previous_control_point() {
    assert_eq!(
      parsed("M 30 40 C 16 137 171 45 100 90 S 171 45 180 155"),
      [
        PathCommand::MoveTo(p(30.0, 40.0)),
        PathCommand::CubicTo(p(16.0, 137.0), p(171.0, 45.0), p(100.0, 90.0)),
        PathCommand::CubicTo(p(29.0, 135.0), p(171.0, 45.0), p(180.0, 155.0)),
      ]
    );
    assert_eq!(
      parsed("M 30 40 q 171 45 50 40 t 60 80"),
      [
        PathCommand::MoveTo(p(30.0, 40.0)),
        PathCommand::QuadTo(p(201.0, 85.0), p(80.0, 80.0)),
        PathCommand::QuadTo(p(-41.0, 75.0), p(140.0, 160.0)),
      ]
    );
    assert_eq!(
      parsed("M 30 40 S 171 45 180 155"),
      [
        PathCommand::MoveTo(p(30.0, 40.0)),
        PathCommand::CubicTo(p(30.0, 40.0), p(171.0, 45.0), p(180.0, 155.0)),
      ]
    );
  }

  #[test]
  fn arc_flags_need_no_separators() {
    let (commands, complete) = PathData::parse("M10-20A5.5.3-4 010-.1");

    assert!(complete);
    assert!(matches!(commands.first(), Some(PathCommand::MoveTo(_))));
    assert!(matches!(commands.last(), Some(PathCommand::CubicTo(..))));
    assert_eq!(parsed("M0 0 a1 1 0 00 10 10").len(), 3);
  }

  #[test]
  fn an_arc_with_zero_radii_is_a_line() {
    assert_eq!(
      parsed("M 0 0 A 0 0 0 0 0 10 10"),
      [
        PathCommand::MoveTo(p(0.0, 0.0)),
        PathCommand::LineTo(p(10.0, 10.0)),
      ]
    );
  }

  #[test]
  fn numbers_follow_the_svg_grammar() {
    assert_eq!(
      parsed("M 1e2 .5.5-.5 +1.5e-1 2"),
      [
        PathCommand::MoveTo(p(100.0, 0.5)),
        PathCommand::LineTo(p(0.5, -0.5)),
        PathCommand::LineTo(p(0.15, 2.0)),
      ]
    );
  }

  #[test]
  fn the_commands_before_an_error_are_kept() {
    let (commands, complete) = PathData::parse("M 10 10 L 20 20 X 30 30");

    assert!(!complete);
    assert_eq!(
      commands,
      [
        PathCommand::MoveTo(p(10.0, 10.0)),
        PathCommand::LineTo(p(20.0, 20.0)),
      ]
    );
  }

  #[test]
  fn path_data_must_start_with_a_moveto() {
    assert_eq!(PathData::parse("L 10 10"), (Vec::new(), false));
    assert_eq!(
      PathData::parse("M 0 0 Z 2"),
      (
        vec![PathCommand::MoveTo(p(0.0, 0.0)), PathCommand::Close],
        false
      )
    );
    assert_eq!(PathData::parse(""), (Vec::new(), true));
  }

  #[test]
  fn an_incomplete_number_stops_parsing() {
    assert!(!PathData::parse("M 0 0 L 10").1);
    assert!(!PathData::parse("M 0 0 L 10 1e").1);
  }

  #[test]
  fn an_arc_is_at_most_four_cubics_whatever_its_radius() {
    for radius in ["1", "1e30", "3.4e38"] {
      let (commands, complete) = PathData::parse(&format!("M 0 0 A {radius} {radius} 0 1 1 10 10"));

      assert!(complete, "{radius}");
      assert!(commands.len() <= 5, "{radius}: {}", commands.len());
    }

    assert_eq!(parsed("M 0 0 A 5 5 0 1 1 0 0.0001").len(), 5);
  }

  #[test]
  fn a_value_that_overflows_f32_is_invalid() {
    assert_eq!(
      PathData::parse("M 0 0 A 1e39 1 0 0 0 10 10"),
      (parsed("M 0 0"), false)
    );
    assert!(!PathData::parse("M 0 0 L 1e39 0").1);
    assert!(!PathData::parse("M 3e38 0 l 3e38 0").1);
    assert!(!PathData::parse("M 3e38 0 m 3e38 0").1);
  }

  #[test]
  fn an_arc_flag_takes_spaces_before_its_comma() {
    assert!(PathData::parse("M 0 0 A 5 5 0 1 ,0 10 10").1);
    assert!(PathData::parse("M 0 0 A 5 5 0 1 , 0 10 10").1);
  }
}
