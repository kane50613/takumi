use std::f64::consts::PI;

use super::{Node, SizingContext, Unit};

/// CSS px in an inch, and Blink's other absolute units in CSS px.
const PX_PER_IN: f64 = 96.0;
const PX_PER_CM: f64 = PX_PER_IN / 2.54;
const PX_PER_MM: f64 = PX_PER_CM / 10.0;
const PX_PER_Q: f64 = PX_PER_MM / 4.0;
const PX_PER_PT: f64 = PX_PER_IN / 72.0;
const PX_PER_PC: f64 = PX_PER_IN / 6.0;

/// Blink's `CSSPrimitiveValue::UnitCategory`, which converts only absolute lengths and the
/// dimensions other than length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UnitCategory {
  Number,
  Percent,
  Length,
  Angle,
  Time,
  Frequency,
  Resolution,
  Other,
}

impl Unit {
  /// The category a literal of the unit computes to, Blink's `UnitCategory`.
  pub(super) fn category(self) -> Category {
    match self.unit_category() {
      UnitCategory::Number => Category::Number,
      UnitCategory::Percent => Category::Percent,
      UnitCategory::Angle => Category::Angle,
      UnitCategory::Time => Category::Time,
      UnitCategory::Frequency => Category::Frequency,
      UnitCategory::Resolution => Category::Resolution,
      UnitCategory::Length | UnitCategory::Other => Category::Length,
    }
  }

  /// Blink's `CSSPrimitiveValue::UnitTypeToUnitCategory`.
  pub(super) fn unit_category(self) -> UnitCategory {
    match self {
      Self::Number | Self::Integer => UnitCategory::Number,
      Self::Percent => UnitCategory::Percent,
      Self::Px | Self::Cm | Self::Mm | Self::Q | Self::In | Self::Pt | Self::Pc => {
        UnitCategory::Length
      }
      Self::Deg | Self::Rad | Self::Grad | Self::Turn => UnitCategory::Angle,
      Self::S | Self::Ms => UnitCategory::Time,
      Self::Hz | Self::Khz => UnitCategory::Frequency,
      Self::Dppx | Self::X | Self::Dpi | Self::Dpcm => UnitCategory::Resolution,
      _ => UnitCategory::Other,
    }
  }

  /// Blink's `CSSPrimitiveValue::IsResolution`.
  pub(crate) fn is_resolution(self) -> bool {
    self.unit_category() == UnitCategory::Resolution
  }

  /// Blink's `CSSNumericLiteralValue::IsComputationallyIndependent`, which only a unit of the font
  /// or a query container fails.
  pub(crate) fn is_computationally_independent(self) -> bool {
    !matches!(
      self,
      Self::Em
        | Self::Rem
        | Self::Ex
        | Self::Cap
        | Self::Rcap
        | Self::Ch
        | Self::Lh
        | Self::Rlh
        | Self::Cqw
        | Self::Cqh
        | Self::Cqi
        | Self::Cqb
        | Self::Cqmin
        | Self::Cqmax
    )
  }

  /// Blink's `CSSPrimitiveValue::IsRelativeUnit`.
  pub(super) fn is_relative(self) -> bool {
    self == Self::Percent || (self.category() == Category::Length && !self.is_absolute())
  }

  fn is_absolute(self) -> bool {
    self.unit_category() == UnitCategory::Length
  }

  pub(super) fn is_number(self) -> bool {
    matches!(self, Self::Number | Self::Integer)
  }

  /// Blink's `CSSPrimitiveValue::CanonicalUnit`, `None` for its `kUnknown`.
  pub(super) fn canonical(self) -> Option<Self> {
    Self::canonical_for(self.unit_category())
  }

  /// Blink's `CanonicalUnitTypeForCategory`.
  pub(super) fn canonical_for(category: UnitCategory) -> Option<Self> {
    match category {
      UnitCategory::Number => Some(Self::Number),
      UnitCategory::Length => Some(Self::Px),
      UnitCategory::Angle => Some(Self::Deg),
      UnitCategory::Time => Some(Self::S),
      UnitCategory::Frequency => Some(Self::Hz),
      UnitCategory::Resolution => Some(Self::Dppx),
      UnitCategory::Percent | UnitCategory::Other => None,
    }
  }

  /// Blink's `ConversionToCanonicalUnitsScaleFactor`.
  pub(crate) fn canonical_scale(self) -> f64 {
    match self {
      Self::Cm => PX_PER_CM,
      Self::Mm => PX_PER_MM,
      Self::Q => PX_PER_Q,
      Self::In => PX_PER_IN,
      Self::Pt => PX_PER_PT,
      Self::Pc => PX_PER_PC,
      Self::Rad => 180.0 / PI,
      Self::Grad => 0.9,
      Self::Turn => 360.0,
      Self::Ms => 0.001,
      Self::Khz => 1000.0,
      Self::Dpi => 1.0 / PX_PER_IN,
      Self::Dpcm => 1.0 / PX_PER_CM,
      _ => 1.0,
    }
  }

  /// Blink's `ResolvedUnitTypeForSimplification`, which counts an integer as a number.
  pub(super) fn for_simplification(self) -> Self {
    if self == Self::Integer {
      Self::Number
    } else {
      self
    }
  }
}

/// How a tree's lengths resolve, Blink's `CSSLengthResolver`.
#[derive(Clone, Copy)]
pub(super) enum Lengths<'a> {
  /// Absolute lengths alone, in CSS px, as a value without an element resolves them.
  Absolute,
  /// Every length against an element's sizing, in device px.
  Device(&'a SizingContext),
  /// Every length against an element's sizing, in CSS px.
  Css(&'a SizingContext),
}

impl Lengths<'_> {
  /// The lengths in CSS px, Blink's `CSSToLengthConversionData::Unzoomed`.
  pub(super) fn unzoomed(self) -> Self {
    match self {
      Self::Device(sizing) => Self::Css(sizing),
      lengths => lengths,
    }
  }

  /// The factor CSS px scale by, Blink's `CSSLengthResolver::Zoom`.
  pub(super) fn zoom(self) -> f64 {
    match self {
      Self::Device(sizing) => f64::from(sizing.viewport.effective_dpr()),
      Self::Absolute | Self::Css(_) => 1.0,
    }
  }

  /// `value` of the length `unit` in px, Blink's `ZoomedComputedPixels`, or `None` for a relative
  /// unit without an element.
  pub(super) fn px(self, value: f64, unit: Unit) -> Option<f64> {
    if unit.is_absolute() {
      return Some(value * unit.canonical_scale() * self.zoom());
    }

    let sizing = match self {
      Self::Absolute => return None,
      Self::Device(sizing) | Self::Css(sizing) => sizing,
    };
    let basis = |device_px: f32| {
      f64::from(match self {
        Self::Css(_) => sizing.to_css(device_px),
        _ => device_px,
      })
    };
    let viewport_width = || basis(sizing.viewport.unit_width()) / 100.0;
    let viewport_height = || basis(sizing.viewport.unit_height()) / 100.0;
    let container_width = || basis(sizing.query_container_width()) / 100.0;
    let container_height = || basis(sizing.query_container_height()) / 100.0;

    Some(
      value
        * match unit {
          Unit::Em => basis(sizing.font_size),
          Unit::Rem => basis(sizing.rem_basis()),
          Unit::Ex => basis(sizing.ex_basis()),
          Unit::Cap => basis(sizing.cap_basis()),
          Unit::Rcap => basis(sizing.root_cap_basis()),
          Unit::Ch => basis(sizing.ch_basis()),
          Unit::Lh => basis(sizing.lh_basis()),
          Unit::Rlh => basis(sizing.root_line_height_basis()),
          // A render has no retractable UA chrome, so Blink's small, large and dynamic viewports
          // are one size, and horizontal-tb, the only writing mode takumi lays out, puts the
          // inline axis across.
          Unit::Vw
          | Unit::Vi
          | Unit::Svw
          | Unit::Svi
          | Unit::Lvw
          | Unit::Lvi
          | Unit::Dvw
          | Unit::Dvi => viewport_width(),
          Unit::Vh
          | Unit::Vb
          | Unit::Svh
          | Unit::Svb
          | Unit::Lvh
          | Unit::Lvb
          | Unit::Dvh
          | Unit::Dvb => viewport_height(),
          Unit::Vmin | Unit::Svmin | Unit::Lvmin | Unit::Dvmin => {
            viewport_width().min(viewport_height())
          }
          Unit::Vmax | Unit::Svmax | Unit::Lvmax | Unit::Dvmax => {
            viewport_width().max(viewport_height())
          }
          Unit::Cqw | Unit::Cqi => container_width(),
          Unit::Cqh | Unit::Cqb => container_height(),
          Unit::Cqmin => container_width().min(container_height()),
          Unit::Cqmax => container_width().max(container_height()),
          _ => return None,
        },
    )
  }
}

/// The type a node computes to, Blink's `CalculationResultCategory`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Category {
  Number,
  Length,
  Percent,
  /// A length and a percentage of one.
  LengthFunction,
  Angle,
  /// An angle and a percentage of one.
  PercentAngle,
  Time,
  Frequency,
  Resolution,
  /// The `none` of a `clamp()` bound.
  Ident,
  /// A product of types no property takes, such as `1px * 1px`.
  Intermediate,
  Other,
}

/// A base type of [`MathType`], percentages last as Blink's `CSSMathType::BaseType` orders them.
/// Blink's `kFlex` is left out, since no math function takes a flex.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum BaseType {
  Length,
  Angle,
  Time,
  Frequency,
  Resolution,
  Percent,
}

const BASE_TYPES: [BaseType; 6] = [
  BaseType::Length,
  BaseType::Angle,
  BaseType::Time,
  BaseType::Frequency,
  BaseType::Resolution,
  BaseType::Percent,
];

/// The base types a percentage may resolve against, in the order Blink tries them as hints.
const NON_PERCENT_BASE_TYPES: [BaseType; 5] = [
  BaseType::Length,
  BaseType::Angle,
  BaseType::Time,
  BaseType::Frequency,
  BaseType::Resolution,
];

/// The power of each base type a calculation has, and the type its percentages resolve against,
/// Blink's `CSSMathType`.
/// <https://drafts.csswg.org/css-values-4/#determine-the-type-of-a-calculation>
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(super) struct MathType {
  powers: [i8; 6],
  percent_hint: Option<BaseType>,
}

impl MathType {
  /// The type of a node of `category`, `None` for one without a type.
  fn from_category(category: Category) -> Option<Self> {
    let mut ty = Self::default();
    let base = match category {
      Category::Number => return Some(ty),
      Category::Length | Category::LengthFunction => BaseType::Length,
      Category::Percent => BaseType::Percent,
      Category::Angle | Category::PercentAngle => BaseType::Angle,
      Category::Time => BaseType::Time,
      Category::Frequency => BaseType::Frequency,
      Category::Resolution => BaseType::Resolution,
      Category::Ident | Category::Intermediate | Category::Other => return None,
    };

    ty.powers[base as usize] = 1;
    ty.percent_hint = match category {
      Category::LengthFunction => Some(BaseType::Length),
      Category::PercentAngle => Some(BaseType::Angle),
      _ => None,
    };
    Some(ty)
  }

  /// The type of `node`, Blink's `CSSMathType(const CSSMathExpressionNode&)`.
  pub(super) fn of(node: &Node) -> Option<Self> {
    let operation = node.as_operation();

    if let Some(operation) = operation
      && operation.operator.is_arithmetic()
    {
      return Some(operation.ty);
    }

    let mut ty = Self::from_category(node.category())?;
    let Some(operation) = operation else {
      return Some(ty);
    };

    if node.category() != Category::Number {
      return Some(ty);
    }

    // A math function that returns a number keeps the percent hint of its arguments.
    let mut operands = operation.operands.iter().map(Self::of);
    let Some(Some(mut operands_type)) = operands.next() else {
      return Some(ty);
    };

    for operand in operands {
      match operand.and_then(|operand| operands_type.add(operand)) {
        Some(sum) => operands_type = sum,
        None => return Some(ty),
      }
    }
    ty.percent_hint = operands_type.guessed_percent_hint();
    Some(ty)
  }

  /// Blink's `CSSMathType::Category`.
  pub(super) fn category(self) -> Category {
    let mut base = None;
    let mut sum: i16 = 0;

    for (index, &power) in self.powers.iter().enumerate() {
      if power == 0 {
        continue;
      }
      if sum != 0 {
        if BASE_TYPES[index] != BaseType::Percent {
          return Category::Intermediate;
        }

        // Percentages combined with exactly one other base type resolve against it.
        sum += i16::from(power);
        break;
      }
      base = Some(BASE_TYPES[index]);
      sum += i16::from(power);
    }

    if sum == 0 {
      return Category::Number;
    }
    if sum != 1 {
      return Category::Intermediate;
    }
    if self.percent_hint.is_some() {
      return if self.power(BaseType::Length) != 0 {
        Category::LengthFunction
      } else if self.power(BaseType::Angle) != 0 {
        Category::PercentAngle
      } else {
        Category::Other
      };
    }

    match base {
      Some(BaseType::Length) => Category::Length,
      Some(BaseType::Angle) => Category::Angle,
      Some(BaseType::Time) => Category::Time,
      Some(BaseType::Frequency) => Category::Frequency,
      Some(BaseType::Resolution) => Category::Resolution,
      Some(BaseType::Percent) => Category::Percent,
      None => Category::Number,
    }
  }

  pub(super) fn is_intermediate(self) -> bool {
    self.category() == Category::Intermediate
  }

  fn power(self, base: BaseType) -> i8 {
    self.powers[base as usize]
  }

  /// Blink's `GuessedPercentHint`.
  fn guessed_percent_hint(self) -> Option<BaseType> {
    if self.percent_hint.is_some() {
      return self.percent_hint;
    }
    if self.power(BaseType::Percent) == 0 {
      return None;
    }

    let mut hint = None;

    for base in NON_PERCENT_BASE_TYPES {
      if self.power(base) == 0 {
        continue;
      }
      if hint.is_some() {
        return None;
      }
      hint = Some(base);
    }
    hint
  }

  /// Blink's `ApplyHint`.
  fn apply_hint(&mut self, hint: BaseType) {
    if self.percent_hint.is_some() {
      return;
    }

    self.percent_hint = Some(hint);
    if hint != BaseType::Percent {
      self.powers[hint as usize] =
        self.powers[hint as usize].wrapping_add(self.power(BaseType::Percent));
      self.powers[BaseType::Percent as usize] = 0;
    }
  }

  /// Both types with each other's percent hint, or `None` when their hints differ.
  fn with_shared_hint(mut self, mut other: Self) -> Option<(Self, Self)> {
    match (self.percent_hint, other.percent_hint) {
      (Some(hint), Some(other_hint)) if hint != other_hint => return None,
      (Some(hint), None) => other.apply_hint(hint),
      (None, Some(hint)) => self.apply_hint(hint),
      _ => {}
    }
    Some((self, other))
  }

  /// The type of a sum, Blink's `operator+`.
  /// <https://drafts.csswg.org/css-typed-om-1/#cssnumericvalue-add-two-types>
  pub(super) fn add(self, other: Self) -> Option<Self> {
    let (first, second) = self.with_shared_hint(other)?;

    if first == second {
      return Some(first);
    }

    let has_percent = |ty: Self| ty.power(BaseType::Percent) != 0;
    let has_other = |ty: Self| {
      NON_PERCENT_BASE_TYPES
        .iter()
        .any(|&base| ty.power(base) != 0)
    };

    if !((has_percent(first) || has_percent(second)) && (has_other(first) || has_other(second))) {
      return None;
    }

    NON_PERCENT_BASE_TYPES.into_iter().find_map(|hint| {
      let (mut first, mut second) = (first, second);

      first.apply_hint(hint);
      second.apply_hint(hint);
      (first == second).then_some(first)
    })
  }

  /// The type of a product, Blink's `operator*`.
  pub(super) fn multiply(self, other: Self) -> Option<Self> {
    let (mut first, second) = self.with_shared_hint(other)?;

    for (power, other) in first.powers.iter_mut().zip(second.powers) {
      *power = power.wrapping_add(other);
    }
    Some(first)
  }

  pub(super) fn invert(mut self) -> Self {
    for power in &mut self.powers {
      *power = power.wrapping_neg();
    }
    self
  }
}
