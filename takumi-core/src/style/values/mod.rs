//! The value types and math that several properties share.

mod absolute_color;
pub(crate) mod calc;
pub(crate) mod calculation;
mod color;
mod color_function;
mod color_space;
mod functions;
pub(crate) mod grammar;
pub(crate) use functions::css_functions;
pub(crate) mod conic_gradient;
pub(crate) mod gradient_utils;
mod interner;
mod intrinsic_sizing;
mod length;
mod linear_easing;
pub(crate) mod linear_gradient;
pub mod math;
pub(crate) mod math_expression;
pub(crate) mod math_functions;
pub mod number;
pub(crate) mod parse;
mod percentage_number;
pub(crate) mod radial_gradient;
mod sides;
mod sizing;
mod space_pair;
pub(crate) mod traits;

pub use absolute_color::*;
pub(crate) use calc::{
  parse_calc_number_expression, parse_integer_value, parse_number_value, parse_percentage_value,
};
pub use calculation::CalculationValue;
pub use color::*;
pub use color_function::RelativeColorValue;
pub use color_space::{ColorSpace, HueDirection};
pub use conic_gradient::ConicGradient;
pub use intrinsic_sizing::*;
pub use length::*;
pub use linear_easing::LinearEasing;
pub use linear_gradient::{
  Angle, GradientKeywordDirection, GradientStop, HorizontalKeyword, LinearGradient,
  LinearGradientDirection, ResolvedGradientItem, StopPosition, VerticalKeyword,
};
pub(crate) use math::lerp;
pub use math_expression::MathExpr;
pub(crate) use math_expression::{
  MathFunction, parse_angle, parse_length, parse_number, parse_percentage, parse_resolution,
  parse_time,
};
pub(crate) use parse::*;
pub use percentage_number::*;
pub use radial_gradient::{RadialGradient, RadialShape, RadialSize};
pub use sides::*;
pub use sizing::SizingContext;
pub(crate) use sizing::{FontUnits, HostReads, UnitBasis};
pub use space_pair::*;
pub use traits::*;
pub(crate) use traits::{
  declare_box_alignment_enum_impl, impl_comma_list_from_css, impl_computed_fields, impl_css_enum,
};
