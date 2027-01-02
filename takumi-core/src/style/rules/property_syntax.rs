//! The `syntax` an `@property` rule registers: the values its custom property takes, what they
//! compute to, and how they interpolate.
//! <https://drafts.css-houdini.org/css-properties-values-api-1/#syntax-strings>

use std::{
  fmt::{self, Display, Formatter},
  str::FromStr,
};

use cssparser::{Parser, Token, match_ignore_ascii_case, serialize_identifier, serialize_string};

use crate::style::{
  AbsoluteColor, Angle, AnimationTime, BackgroundImage, ColorInput, ComputedValue, FromCss, Length,
  MathFunction, SizingContext, ToCss, Transform, Transforms, contains_token,
  contains_var_references, is_reserved_custom_ident, lerp, parse_resolution,
  values::{
    calculation::{CalculationNode, PixelsAndPercent},
    math::interpolate_number,
    math_expression::{Category, Unit, numeric_value, parse_typed, write_calculation},
    math_functions::{clamp_angle, clamp_to_f32},
    number::NumericLiteral,
  },
};

/// The values a registered custom property takes.
#[derive(Debug, Clone, PartialEq)]
pub enum PropertySyntax {
  /// `*`, which takes any value, as an unregistered custom property does.
  Universal,
  /// The `|`-separated components, tried in order.
  Components(Box<[SyntaxComponent]>),
}

/// One component of a syntax: a data type or a keyword, alone or as a list.
#[derive(Debug, Clone, PartialEq)]
pub struct SyntaxComponent {
  name: ComponentName,
  multiplier: Option<Multiplier>,
}

#[derive(Debug, Clone, PartialEq)]
enum ComponentName {
  Type(DataType),
  Keyword(Box<str>),
}

/// The supported syntax component names.
/// <https://drafts.css-houdini.org/css-properties-values-api-1/#supported-names>
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DataType {
  Angle,
  Color,
  CustomIdent,
  Image,
  Integer,
  Length,
  LengthPercentage,
  Number,
  Percentage,
  Resolution,
  String,
  Time,
  TransformFunction,
  TransformList,
  Url,
}

const DATA_TYPES: [(&str, DataType); 15] = [
  ("angle", DataType::Angle),
  ("color", DataType::Color),
  ("custom-ident", DataType::CustomIdent),
  ("image", DataType::Image),
  ("integer", DataType::Integer),
  ("length", DataType::Length),
  ("length-percentage", DataType::LengthPercentage),
  ("number", DataType::Number),
  ("percentage", DataType::Percentage),
  ("resolution", DataType::Resolution),
  ("string", DataType::String),
  ("time", DataType::Time),
  ("transform-function", DataType::TransformFunction),
  ("transform-list", DataType::TransformList),
  ("url", DataType::Url),
];

/// `+` for a space-separated list, `#` for a comma-separated one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Multiplier {
  Space,
  Comma,
}

/// One computed item of a value: a number in its canonical unit, or text kept as specified.
#[derive(Debug, Clone)]
enum Item {
  /// CSS px.
  Length(f32),
  /// CSS px and a percentage, each kept when the value wrote one.
  LengthPercentage(PixelsAndPercent),
  Number(f64),
  /// A number of Blink's `kInteger` unit type, which serializes as an `int`.
  Integer(f64),
  /// A canonical numeric value with its unit suffix (`%`, `deg`, `s`, or `dppx`).
  Unit(f64, &'static str),
  Color(ColorInput),
  Transforms(Transforms),
  Specified(String),
}

impl FromStr for PropertySyntax {
  type Err = ();

  /// Blink's `CSSSyntaxStringParser::Parse`.
  fn from_str(source: &str) -> Result<Self, ()> {
    let source = source.trim_matches(|c: char| c.is_ascii_whitespace());

    if source == "*" {
      return Ok(Self::Universal);
    }

    source
      .split('|')
      .map(SyntaxComponent::parse)
      .collect::<Result<_, _>>()
      .map(Self::Components)
  }
}

impl Display for PropertySyntax {
  fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
    let Self::Components(components) = self else {
      return f.write_str("*");
    };

    for (index, component) in components.iter().enumerate() {
      if index > 0 {
        f.write_str(" | ")?;
      }
      match &component.name {
        ComponentName::Type(data_type) => write!(f, "<{}>", data_type.name())?,
        ComponentName::Keyword(keyword) => f.write_str(keyword)?,
      }
      match component.multiplier {
        Some(Multiplier::Space) => f.write_str("+")?,
        Some(Multiplier::Comma) => f.write_str("#")?,
        None => {}
      }
    }
    Ok(())
  }
}

impl PropertySyntax {
  /// `value` computed against `sizing`, or normalized as specified without one. `None` when the
  /// syntax does not take it.
  pub(crate) fn compute(&self, value: &str, sizing: Option<&SizingContext>) -> Option<String> {
    let Self::Components(components) = self else {
      return Some(value.to_owned());
    };
    let (component, items) = components
      .iter()
      .find_map(|component| Some((component, component.parse_value(value, sizing)?)))?;

    Some(component.serialize(&items))
  }

  /// Whether `value` still depends on [`SizingContext`] when computed.
  pub(crate) fn value_depends_on_sizing(&self, value: &str) -> bool {
    let Self::Components(components) = self else {
      return false;
    };

    components
      .iter()
      .find_map(|component| {
        let items = component.parse_value(value, None)?;
        let ComponentName::Type(data_type) = component.name else {
          return Some(false);
        };
        Some(items.iter().any(|item| match (data_type, item) {
          (DataType::Image | DataType::Url | DataType::CustomIdent | DataType::String, _) => false,
          (DataType::Color, Item::Color(color)) => !matches!(color, ColorInput::Value(_)),
          (_, Item::Specified(_) | Item::Transforms(_)) => true,
          _ => false,
        }))
      })
      .unwrap_or(false)
  }

  /// Whether `value` computes without the element: no `var()`, and no length in a unit relative to
  /// its font or a query container, as Blink's `CSSValue::IsComputationallyIndependent` tells
  /// literal by literal, so such units count even where a `calc()` cancels them. An image counts
  /// whatever it holds, since it computes as specified and Blink takes any image.
  /// <https://drafts.css-houdini.org/css-properties-values-api-1/#computationally-independent>
  pub(crate) fn is_computationally_independent(&self, value: &str) -> bool {
    let Self::Components(components) = self else {
      return true;
    };

    if contains_var_references(value) {
      return false;
    }

    let Some(component) = components
      .iter()
      .find(|component| component.parse_value(value, None).is_some())
    else {
      return false;
    };

    component.name == ComponentName::Type(DataType::Image)
      || !contains_token(value, |token| {
        matches!(
          token,
          Token::Dimension { unit, .. }
            if Unit::from_dimension(unit).is_some_and(|unit| !unit.is_computationally_independent())
        )
      })
  }

  /// `progress` of the way from `from` to `to`, item by item, when both take the same component
  /// and every item interpolates. `None` leaves the value to switch half way.
  pub(crate) fn interpolate(
    &self,
    from: &str,
    to: &str,
    progress: f32,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) -> Option<String> {
    let Self::Components(components) = self else {
      return None;
    };
    let matched = |value: &str| {
      components
        .iter()
        .enumerate()
        .find_map(|(index, component)| Some((index, component.parse_value(value, Some(sizing))?)))
    };
    let ((from_index, from_items), (to_index, to_items)) = (matched(from)?, matched(to)?);

    if from_index != to_index || from_items.len() != to_items.len() {
      return None;
    }

    let round_to_integer = components[from_index].name == ComponentName::Type(DataType::Integer);
    let items = from_items
      .iter()
      .zip(&to_items)
      .map(|(from, to)| from.interpolate(to, progress, round_to_integer, sizing, current_color))
      .collect::<Option<Vec<_>>>()?;

    Some(components[from_index].serialize(&items))
  }
}

/// `value` rounded to the nearest integer, a half up toward positive infinity, as CSS rounds an
/// `<integer>`.
/// <https://drafts.csswg.org/css-values-4/#combine-integers>
fn round_integer(value: f64) -> f64 {
  (value + 0.5).floor()
}

impl SyntaxComponent {
  fn parse(source: &str) -> Result<Self, ()> {
    let source = source.trim_matches(|c: char| c.is_ascii_whitespace());
    let (body, multiplier) = match source.as_bytes().last() {
      Some(b'+') => (&source[..source.len() - 1], Some(Multiplier::Space)),
      Some(b'#') => (&source[..source.len() - 1], Some(Multiplier::Comma)),
      _ => (source, None),
    };
    let name = match body
      .strip_prefix('<')
      .and_then(|body| body.strip_suffix('>'))
    {
      Some(name) => ComponentName::Type(DataType::named(name).ok_or(())?),
      None if is_keyword(body) => ComponentName::Keyword(body.into()),
      None => return Err(()),
    };

    // A transform list is a list already.
    if name == ComponentName::Type(DataType::TransformList) && multiplier.is_some() {
      return Err(());
    }

    Ok(Self { name, multiplier })
  }

  /// The items `value` computes to under this component, or `None` when it does not match.
  fn parse_value(&self, value: &str, sizing: Option<&SizingContext>) -> Option<Vec<Item>> {
    let mut input = Parser::new(value);
    let mut items = Vec::new();

    match self.multiplier {
      None => items.push(self.parse_item(&mut input, sizing)?),
      Some(Multiplier::Space) => loop {
        items.push(self.parse_item(&mut input, sizing)?);
        if input.is_exhausted() {
          break;
        }
      },
      Some(Multiplier::Comma) => loop {
        items.push(self.parse_item(&mut input, sizing)?);
        if input.is_exhausted() {
          break;
        }
        input.expect_comma().ok()?;
      },
    }

    input.is_exhausted().then_some(items)
  }

  fn parse_item(&self, input: &mut Parser<'_>, sizing: Option<&SizingContext>) -> Option<Item> {
    match &self.name {
      ComponentName::Keyword(keyword) => {
        let ident = input.expect_ident().ok()?;

        (**ident == **keyword).then(|| Item::Specified(keyword.to_string()))
      }
      ComponentName::Type(data_type) => input
        .try_parse(|input| data_type.parse_item(input, sizing).ok_or(()))
        .ok(),
    }
  }

  fn serialize(&self, items: &[Item]) -> String {
    let separator = match self.multiplier {
      Some(Multiplier::Comma) => ", ",
      _ => " ",
    };

    items
      .iter()
      .map(ToCss::to_css_string)
      .collect::<Vec<_>>()
      .join(separator)
  }
}

/// Whether `source` is an identifier a syntax may name as a keyword.
fn is_keyword(source: &str) -> bool {
  let mut input = Parser::new(source);

  input
    .expect_ident()
    .is_ok_and(|ident| !is_reserved_custom_ident(ident))
    && input.is_exhausted()
}

impl DataType {
  fn named(name: &str) -> Option<Self> {
    DATA_TYPES
      .iter()
      .find(|(known, _)| *known == name)
      .map(|&(_, data_type)| data_type)
  }

  fn name(self) -> &'static str {
    DATA_TYPES
      .iter()
      .find(|&&(_, data_type)| data_type == self)
      .map_or("", |&(name, _)| name)
  }

  fn parse_item(self, input: &mut Parser<'_>, sizing: Option<&SizingContext>) -> Option<Item> {
    let start = input.position();
    let specified = |input: &Parser<'_>| Item::Specified(input.slice_from(start).trim().to_owned());

    match self {
      Self::Length | Self::LengthPercentage => {
        let percentage = self == Self::LengthPercentage;
        let length = Length::from_css(input).ok()?;

        if !is_length(&length, percentage) {
          return None;
        }

        Some(length_item(&length, percentage, sizing).unwrap_or_else(|| specified(input)))
      }
      Self::Number | Self::Integer | Self::Percentage | Self::Angle => {
        input.skip_whitespace();

        let literal_start = input.position();
        let token = input.next().ok()?;
        let literal = |input: &Parser<'_>| numeric_value(input.slice_from(literal_start));

        match (self, token) {
          (_, Token::Function(name)) if let Some(function) = MathFunction::from_name(name) => {
            let category = match self {
              Self::Percentage => Category::Percent,
              Self::Angle => Category::Angle,
              _ => Category::Number,
            };
            let expr = parse_typed(function, input, category).ok()?;

            // Blink's `ComputeRegisteredPropertyValue`. Without an element, a function that reads
            // its lengths stays as specified.
            Some(expr.compute_canonical(sizing).map_or_else(
              || specified(input),
              |value| match self {
                // `ConvertToLength`, whose percentage is a float.
                Self::Percentage => Item::Unit(f64::from(clamp_to_f32(value)), "%"),
                Self::Angle => Item::Unit(clamp_angle(value), "deg"),
                Self::Integer => Item::Number(round_integer(value)),
                _ => Item::Number(value),
              },
            ))
          }
          (Self::Number, Token::Number { .. }) => Some(Item::Number(literal(input))),
          (
            Self::Integer,
            Token::Number {
              int_value: Some(_), ..
            },
          ) => Some(Item::Integer(literal(input))),
          (Self::Percentage, Token::Percentage { .. }) => Some(Item::Unit(literal(input), "%")),
          // Not `Angle`, which wraps to a turn and takes a unitless number.
          (Self::Angle, Token::Dimension { unit, .. }) => {
            let to_deg = Angle::unit_to_degrees(unit)?;

            Some(Item::Unit(clamp_angle(to_deg(literal(input))), "deg"))
          }
          _ => None,
        }
      }
      Self::Time => match AnimationTime::from_css(input).ok()? {
        AnimationTime::Milliseconds(milliseconds) => {
          Some(Item::Unit(f64::from(milliseconds) / 1000.0, "s"))
        }
        AnimationTime::Seconds(seconds) => Some(Item::Unit(f64::from(seconds), "s")),
        // Without an element, a function that reads its lengths stays as specified.
        AnimationTime::Math(expr) => Some(
          expr
            .compute_canonical(sizing)
            .map_or_else(|| specified(input), |seconds| Item::Unit(seconds, "s")),
        ),
      },
      Self::Resolution => match input.next().ok()? {
        Token::Dimension { value, unit, .. } if *value >= 0.0 => {
          let dppx = match_ignore_ascii_case! { unit,
            "dppx" | "x" => *value,
            "dpi" => value / 96.0,
            "dpcm" => value * 2.54 / 96.0,
            _ => return None,
          };

          Some(Item::Unit(f64::from(dppx), "dppx"))
        }
        Token::Function(name) if let Some(function) = MathFunction::from_name(name) => {
          let expr = parse_resolution(function, input).ok()?;

          Some(
            expr
              .compute_canonical(sizing)
              .map_or_else(|| specified(input), |dppx| Item::Unit(dppx, "dppx")),
          )
        }
        _ => None,
      },
      Self::Color => ColorInput::from_css(input).ok().map(|color| {
        Item::Color(match sizing {
          Some(sizing) => color.resolve_color_value(sizing.color_scheme),
          None => color,
        })
      }),
      Self::Image => {
        if input
          .try_parse(|input| input.expect_ident_matching("none"))
          .is_ok()
        {
          return None;
        }

        // Blink's `ComputeRegisteredPropertyValue` keeps an image as specified.
        match BackgroundImage::from_css(input).ok()? {
          BackgroundImage::Url(url) => Some(Item::Specified(format!("url({})", quoted(&url)))),
          _ => Some(specified(input)),
        }
      }
      Self::Url => {
        let url = match input.next().ok()? {
          Token::UnquotedUrl(url) => quoted(url),
          Token::Function(name) if name.eq_ignore_ascii_case("url") => input
            .parse_nested_block(|input| {
              Ok::<_, cssparser::ParseError<()>>(quoted(input.expect_string()?))
            })
            .ok()?,
          _ => return None,
        };

        Some(Item::Specified(format!("url({url})")))
      }
      Self::TransformFunction | Self::TransformList => {
        if input
          .try_parse(|input| input.expect_ident_matching("none"))
          .is_ok()
        {
          return None;
        }

        let mut transforms = if self == Self::TransformFunction {
          Transforms(Box::new([Transform::from_css(input).ok()?]))
        } else {
          Transforms::from_css(input).ok()?
        };

        if let Some(sizing) = sizing {
          transforms.make_computed(sizing);
        }
        Some(Item::Transforms(transforms))
      }
      Self::CustomIdent => {
        let ident = input.expect_ident().ok()?;
        let mut serialized = String::new();

        if is_reserved_custom_ident(ident) {
          return None;
        }
        serialize_identifier(ident, &mut serialized).ok()?;
        Some(Item::Specified(serialized))
      }
      Self::String => Some(Item::Specified(quoted(input.expect_string().ok()?))),
    }
  }
}

/// `text` as a CSS string, double-quoted as Blink serializes one.
fn quoted(text: &str) -> String {
  let mut quoted = String::new();
  let _ = serialize_string(text, &mut quoted);

  quoted
}

/// Whether `length` is a length, or a length or a percentage when `percentage` allows one.
fn is_length(length: &Length, percentage: bool) -> bool {
  match length {
    Length::Auto => false,
    Length::Percentage(_) => percentage,
    Length::Math(expr) => percentage || expr.is_length(),
    Length::Calculated(value) => percentage || !value.has_percent(),
    _ => true,
  }
}

/// `length` in CSS px, with any percentage kept beside it, or `None` without a `sizing` it
/// resolves against.
fn length_item(length: &Length, percentage: bool, sizing: Option<&SizingContext>) -> Option<Item> {
  let mut owned;
  let computed = match sizing {
    Some(sizing) => {
      // Blink's `ConvertToLength` against unzoomed sizes.
      owned = length.clone();
      owned.make_computed(sizing);
      &owned
    }
    None => length,
  };

  match computed {
    Length::Px(px) if percentage => Some(Item::LengthPercentage(PixelsAndPercent::pixels(*px))),
    Length::Px(px) => Some(Item::Length(*px)),
    Length::Percentage(percent) if percentage => Some(Item::LengthPercentage(PixelsAndPercent {
      pixels: 0.0,
      percent: *percent,
      has_explicit_pixels: false,
      has_explicit_percent: true,
    })),
    Length::Calculated(value) if percentage => match value.pixels_and_percent() {
      Some(value) => Some(Item::LengthPercentage(value)),
      None if sizing.is_some() => Some(Item::Specified(computed.to_css_string())),
      None => None,
    },
    _ => None,
  }
}

impl Item {
  /// `round_to_integer` as Blink's `CSSNumberInterpolationType` takes it for an `<integer>`.
  fn interpolate(
    &self,
    to: &Self,
    progress: f32,
    round_to_integer: bool,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) -> Option<Self> {
    let mix = |from: f32, to: f32| lerp(from, to, progress);
    let number = |from: f64, to: f64| interpolate_number(from, to, f64::from(progress));

    Some(match (self, to) {
      (Self::Length(from), Self::Length(to)) => Self::Length(mix(*from, *to)),
      // Blink's `CalculationValue::Blend` of px and a percentage.
      (Self::LengthPercentage(from), Self::LengthPercentage(to)) => {
        Self::LengthPercentage(PixelsAndPercent {
          pixels: mix(from.pixels, to.pixels),
          percent: mix(from.percent, to.percent),
          has_explicit_pixels: from.has_explicit_pixels | to.has_explicit_pixels,
          has_explicit_percent: from.has_explicit_percent | to.has_explicit_percent,
        })
      }
      // Blink's `CSSNumberInterpolationType::CreateCSSValue`, which rounds a half away from zero.
      (Self::Number(from) | Self::Integer(from), Self::Number(to) | Self::Integer(to)) => {
        let value = number(*from, *to);

        if round_to_integer {
          Self::Integer(value.round())
        } else {
          Self::Number(value)
        }
      }
      (Self::Unit(from, from_unit), Self::Unit(to, to_unit)) if from_unit == to_unit => {
        Self::Unit(number(*from, *to), from_unit)
      }
      (Self::Color(from), Self::Color(to)) => Self::Color(ColorInput::interpolated(
        from,
        to,
        progress,
        sizing,
        current_color,
      )),
      (Self::Transforms(from), Self::Transforms(to)) => Self::Transforms(Transforms::interpolated(
        from,
        to,
        progress,
        sizing,
        current_color,
      )),
      _ => return None,
    })
  }
}

impl ToCss for Item {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    // Blink's `CSSPrimitiveValue::CreateFromLength`.
    let length = |dest: &mut W, value: f32, unit: &str| {
      write!(dest, "{}", NumericLiteral::new(f64::from(value), unit))
    };

    match self {
      Self::Length(px) => length(dest, *px, "px"),
      Self::LengthPercentage(value) if !value.has_explicit_percent => {
        length(dest, value.pixels, "px")
      }
      // A calculation without px writes its percentage alone.
      Self::LengthPercentage(value) if !value.has_explicit_pixels || value.pixels == 0.0 => {
        length(dest, value.percent, "%")
      }
      Self::LengthPercentage(value) => {
        write_calculation(&CalculationNode::PixelsAndPercent(*value), dest)
      }
      Self::Number(value) => write!(dest, "{}", NumericLiteral::new(*value, "")),
      // Blink's `ClampTo<int>`, which the cast saturates as.
      Self::Integer(value) => write!(dest, "{}", *value as i32),
      Self::Unit(value, unit) => write!(dest, "{}", NumericLiteral::new(*value, unit)),
      Self::Color(color) => color.to_css(dest),
      Self::Transforms(transforms) => transforms.to_css(dest),
      Self::Specified(text) => dest.write_str(text),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::PropertySyntax;
  use crate::{
    style::{Color, SizingContext},
    viewport::Viewport,
  };

  /// Each value computed as `getComputedStyle` reads it in Chromium, at a font size of 20px in a
  /// viewport 1000px wide.
  #[test]
  fn computes_as_chromium() {
    let mut sizing = SizingContext::builder()
      .viewport(Viewport::new((1000, 800)))
      .build();

    sizing.font_size = 20.0;

    let cases = [
      ("<length>", "2em", "40px"),
      ("<length>", "calc(1in + 2px)", "98px"),
      ("<length>", "10vw", "100px"),
      ("<length-percentage>", "calc(10px + 5%)", "calc(5% + 10px)"),
      ("<length-percentage>", "50%", "50%"),
      ("<length-percentage>", "1em", "20px"),
      ("<number>", "calc(1 + 0.5)", "1.5"),
      ("<integer>", "calc(2.6)", "3"),
      ("<integer>", "3", "3"),
      ("<percentage>", "50%", "50%"),
      ("<angle>", "0.25turn", "90deg"),
      ("<angle>", "100grad", "90deg"),
      ("<time>", "150ms", "0.15s"),
      ("<resolution>", "192dpi", "2dppx"),
      ("<color>", "blue", "rgb(0, 0, 255)"),
      ("<color>", "#00ff0080", "rgba(0, 255, 0, 0.5)"),
      ("<color>", "currentcolor", "currentcolor"),
      (
        "<transform-function>",
        "translate(1em, 20px)",
        "translate(20px, 20px)",
      ),
      // Takumi keeps `scale(2)` as the `scale(2, 2)` it parses to.
      (
        "<transform-list>",
        "rotate(0.5turn) scale(2)",
        "rotate(180deg) scale(2, 2)",
      ),
      ("<custom-ident>", "foo", "foo"),
      ("<string>", "'hi'", "\"hi\""),
      // Chromium resolves the URL against the document, which a render has none of.
      ("<url>", "url(b.png)", "url(\"b.png\")"),
      ("<length>+", "1px 2em", "1px 40px"),
      ("<length>#", "1px, 2em", "1px, 40px"),
      ("auto | <length>", "auto", "auto"),
      ("auto | <length>", "3em", "60px"),
      (
        "<image>",
        "linear-gradient(red, blue)",
        "linear-gradient(red, blue)",
      ),
    ];
    let mismatches: Vec<_> = cases
      .iter()
      .filter_map(|&(syntax, value, chromium)| {
        let syntax: PropertySyntax = syntax.parse().expect("the syntax parses");
        let computed = syntax.compute(value, Some(&sizing));

        (computed.as_deref() != Some(chromium))
          .then(|| format!("{syntax} {value}: {computed:?}, Chromium {chromium}"))
      })
      .collect();

    assert!(mismatches.is_empty(), "{mismatches:#?}");
  }

  /// The edge cases of each type: CSS rounding, math that reduces to a percentage, a negative
  /// resolution, an escaped identifier, and the reserved keywords.
  #[test]
  fn computes_the_edge_cases() {
    let compute = |syntax: &str, value: &str| {
      syntax
        .parse::<PropertySyntax>()
        .expect("the syntax parses")
        .compute(value, None)
    };

    assert_eq!(compute("<integer>", "calc(-1.5)").as_deref(), Some("-1"));
    assert_eq!(compute("<integer>", "calc(2.5)").as_deref(), Some("3"));
    assert_eq!(
      compute("<percentage>", "calc(25% + 25%)").as_deref(),
      Some("50%")
    );
    assert_eq!(compute("<percentage>", "calc(10px + 5%)"), None);
    assert_eq!(compute("<percentage>", "calc(1em - 10px)"), None);
    assert_eq!(compute("<percentage>", "calc(1em - 1em + 5%)"), None);
    assert_eq!(compute("<resolution>", "-1dppx"), None);
    assert_eq!(
      compute("<custom-ident>", r"\31 foo").as_deref(),
      Some(r"\31 foo")
    );
    assert_eq!(compute("<custom-ident>", "revert-layer"), None);
    assert_eq!(compute("<custom-ident>", "revert-rule"), None);
    assert!("revert".parse::<PropertySyntax>().is_err());
    assert!("REVERT-LAYER | <length>".parse::<PropertySyntax>().is_err());
    assert!(r"\69 nherit | <length>".parse::<PropertySyntax>().is_err());
  }

  /// Math with absolute or viewport lengths computes without the element, and so does any image,
  /// which Blink keeps as specified. Font units that cancel do not.
  #[test]
  fn tells_which_values_compute_without_the_element() {
    let independent = |syntax: &str, value: &str| {
      syntax
        .parse::<PropertySyntax>()
        .expect("the syntax parses")
        .is_computationally_independent(value)
    };

    assert!(independent("<length>", "calc(1px + 1px)"));
    assert!(independent("<image>", "linear-gradient(red 10px, blue)"));
    assert!(independent("<image>", "linear-gradient(red 1em, blue)"));
    assert!(!independent("<length>", "10cqw"));
    assert!(independent("<length>", "100vw"));
    assert!(independent("<length-percentage>", "calc(10% + 1vmin)"));
    assert!(!independent("<length>", "calc(1ex - 1em + 1px)"));
    assert!(!independent("<length>", "calc(1cqw - 1cqw)"));
  }

  /// A registered value takes the math functions, computed as Chromium computes them.
  #[test]
  fn computes_math_as_chromium() {
    let compute = |syntax: &str, value: &str, font_size: f32| {
      let mut sizing = SizingContext::builder()
        .viewport(Viewport::new((1000, 800)))
        .build();

      sizing.font_size = font_size;
      syntax
        .parse::<PropertySyntax>()
        .expect("the syntax parses")
        .compute(value, Some(&sizing))
    };

    assert_eq!(
      compute("<angle>", "calc(1turn / 4)", 20.0).as_deref(),
      Some("90deg")
    );
    assert_eq!(
      compute("<angle>", "atan2(1, 1)", 16.0).as_deref(),
      Some("45deg")
    );
    assert_eq!(
      compute("<length>", "min(10px, 2em)", 20.0).as_deref(),
      Some("10px")
    );
    assert_eq!(compute("<length>", "min(10px, 20%)", 16.0), None);
    assert_eq!(
      compute("<length-percentage>", "min(10px, 20%)", 20.0).as_deref(),
      Some("min(10px, 20%)")
    );
    assert_eq!(
      compute("<length-percentage>", "clamp(1em, 5%, 30px)", 16.0).as_deref(),
      Some("clamp(16px, 5%, 30px)")
    );
    assert_eq!(
      compute("<integer>", "round(7.5)", 16.0).as_deref(),
      Some("8")
    );
    assert_eq!(
      compute("<integer>", "max(2, 3)", 16.0).as_deref(),
      Some("3")
    );
    for (syntax, value, chromium) in [
      ("<time>", "calc(1s + 500ms)", "1.5s"),
      ("<time>", "calc(1.5ms)", "0.0015s"),
      ("<time>", "clamp(100ms, 2s, 1s)", "1s"),
      ("<time>", "calc(1s - 2s)", "-1s"),
      ("<time>", "calc(1s * 1em / 1px)", "20s"),
      ("<time>", "calc(1ms * 1e40)", "3.40282e+35s"),
      ("<time>", "calc(infinity * 1s)", "1.79769e+308s"),
      ("<time>", "calc(nan * 1s)", "0s"),
      ("<time>#", "calc(1s + 1ms), 2s", "1.001s, 2s"),
      ("<resolution>", "calc(1dppx + 1x)", "2dppx"),
      ("<resolution>", "calc(96dpi)", "1dppx"),
      ("<resolution>", "calc(1dpcm)", "0.0264583dppx"),
      ("<resolution>", "calc(1dpi + 1dpcm)", "0.036875dppx"),
      ("<resolution>", "calc(2dpcm * 3)", "0.15875dppx"),
      ("<resolution>", "min(2x, 1dppx)", "1dppx"),
      ("<resolution>", "clamp(1x, 3dppx, 2x)", "2dppx"),
      ("<resolution>", "calc(-1x)", "0dppx"),
      ("<resolution>", "calc(1x - 2x)", "0dppx"),
      ("<resolution>", "calc(1DPPX)", "1dppx"),
      ("<resolution>", "calc(1dppx * 1em / 1px)", "20dppx"),
    ] {
      assert_eq!(
        compute(syntax, value, 20.0).as_deref(),
        Some(chromium),
        "{syntax} {value}"
      );
    }

    for (syntax, value) in [
      ("<time>", "calc(1s + 1hz)"),
      ("<time>", "calc(1s + 0)"),
      ("<time>", "calc(1s + 10%)"),
      ("<resolution>", "calc(1dppx + 0)"),
      ("<resolution>", "calc(1s)"),
    ] {
      assert_eq!(compute(syntax, value, 20.0), None, "{syntax} {value}");
    }
  }

  /// A time between the extremes of a double interpolates without overflowing, as Chromium 158
  /// animates `calc(-infinity * 1s)` to `calc(infinity * 1s)`.
  #[test]
  fn a_time_interpolates_between_extremes() {
    let syntax: PropertySyntax = "<time>".parse().expect("the syntax parses");
    let sizing = SizingContext::builder()
      .viewport(Viewport::new((100, 100)))
      .build();
    let at = |progress| {
      syntax.interpolate(
        "calc(-infinity * 1s)",
        "calc(infinity * 1s)",
        progress,
        &sizing,
        Color::black().into(),
      )
    };

    assert_eq!(at(0.0).as_deref(), Some("-1.79769e+308s"));
    assert_eq!(at(0.5).as_deref(), Some("0s"));
  }

  /// A turn and more interpolates through every angle on the way, as Chromium animates it.
  #[test]
  fn an_angle_interpolates_past_a_turn() {
    let syntax: PropertySyntax = "<angle>".parse().expect("the syntax parses");
    let sizing = SizingContext::builder()
      .viewport(Viewport::new((100, 100)))
      .build();
    let at =
      |progress| syntax.interpolate("0deg", "720deg", progress, &sizing, Color::black().into());

    assert_eq!(at(0.25).as_deref(), Some("180deg"));
    assert_eq!(at(0.75).as_deref(), Some("540deg"));
    assert_eq!(
      "<integer>"
        .parse::<PropertySyntax>()
        .expect("the syntax parses")
        .interpolate("-2", "-1", 0.5, &sizing, Color::black().into())
        .as_deref(),
      Some("-2")
    );
    assert_eq!(syntax.compute("0", None), None);
    assert_eq!(syntax.compute("none", None), None);
  }

  /// Blink's `InterpolableNumber::Interpolate` weighs each endpoint whole, and an `<integer>`
  /// rounds a half away from zero, as Chrome animates each halfway between these endpoints.
  #[test]
  fn numbers_interpolate_as_chrome_does() {
    let sizing = SizingContext::builder()
      .viewport(Viewport::new((100, 100)))
      .build();

    for (syntax, from, to, halfway) in [
      ("<number>", "-3e38", "3e38", "0"),
      ("<percentage>", "-3e38%", "3e38%", "0%"),
      ("<angle>", "-3e38deg", "3e38deg", "0deg"),
      ("<integer>", "-5", "0", "-3"),
      ("<integer>", "-2", "-1", "-2"),
    ] {
      assert_eq!(
        syntax
          .parse::<PropertySyntax>()
          .expect("the syntax parses")
          .interpolate(from, to, 0.5, &sizing, Color::black().into())
          .as_deref(),
        Some(halfway),
        "{syntax} {from} {to}"
      );
    }
  }

  /// A registered number, integer, percentage or angle keeps a double, as Blink's
  /// `CSSNumericLiteralValue` and `InterpolableNumber` do, so an easing past 0 or 1 does not
  /// saturate at the float range. Each value is what headless Chrome computes.
  #[test]
  fn numbers_keep_double_precision_as_chrome_does() {
    let mut sizing = SizingContext::builder()
      .viewport(Viewport::new((100, 100)))
      .build();

    sizing.font_size = 20.0;

    let syntax = |syntax: &str| syntax.parse::<PropertySyntax>().expect("the syntax parses");

    for (name, value, computed) in [
      ("<number>", "1e20", "1e+20"),
      ("<number>", "1e39", "3.40282e+38"),
      ("<number>", "calc(1e39)", "3.40282e+38"),
      ("<number>", "123456.5001", "123457"),
      ("<number>", "calc(123456.5001)", "123457"),
      ("<number>", "16777217", "1.67772e+07"),
      ("<angle>", "3e38deg", "2.86708e+15deg"),
      ("<angle>", "1rad", "57.2958deg"),
      ("<angle>", "0.1grad", "0.09deg"),
      ("<percentage>", "1e39%", "3.40282e+38%"),
      ("<percentage>", "calc(100% / 3)", "33.3333%"),
      ("<integer>", "calc(2.5)", "3"),
      ("<integer>", "calc(-2.5)", "-2"),
      ("<integer>", "2147483648", "2147483647"),
      ("<integer>", "calc(1e20)", "1e+20"),
      ("<integer>", "3000000", "3000000"),
      ("<integer>", "calc(3000000)", "3e+06"),
      ("<number>", "calc(infinity)", "1.79769e+308"),
      ("<number>", "calc(NaN)", "0"),
      ("<number>", "-0", "0"),
      ("<angle>", "calc(infinity * 1deg)", "2.86708e+15deg"),
      ("<percentage>", "calc(infinity * 1%)", "3.40282e+38%"),
      ("<number>", "calc(1em / 1px)", "20"),
      ("<integer>", "calc(1em / 1px)", "20"),
      ("<angle>", "calc(1deg * 1em / 1px)", "20deg"),
      ("<percentage>", "calc(1% * 1em / 1px)", "20%"),
    ] {
      assert_eq!(
        syntax(name).compute(value, Some(&sizing)).as_deref(),
        Some(computed),
        "{name} {value}"
      );
    }

    for (name, from, to, progress, interpolated) in [
      ("<number>", "0", "3e38", 2.0, "6e+38"),
      ("<number>", "-3e38", "3e38", -1.0, "-9e+38"),
      ("<number>", "3e38", "3.4e38", 2.0, "3.8e+38"),
      ("<number>", "0.1", "0.2", -1.0, "0"),
      ("<percentage>", "3e38%", "3.4e38%", 2.0, "3.8e+38%"),
      ("<angle>", "3e38deg", "3.4e38deg", 2.0, "2.86708e+15deg"),
      ("<integer>", "0", "10", 2.0, "20"),
      ("<integer>", "0", "3", 0.5, "2"),
      ("<integer>", "2147483648", "2147483648", 0.5, "2147483647"),
      ("<integer>", "0", "3000000", 0.999_999, "2999997"),
      ("<integer>", "calc(0)", "calc(3000000)", 1.0, "3000000"),
      ("<integer>", "calc(0)", "calc(3000000)", 0.5, "1500000"),
      ("<number>", "0", "3000000", 0.5, "1.5e+06"),
    ] {
      assert_eq!(
        syntax(name)
          .interpolate(from, to, progress, &sizing, Color::black().into())
          .as_deref(),
        Some(interpolated),
        "{name} {from} {to} at {progress}"
      );
    }
  }
}
