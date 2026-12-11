//! Integer options read from JavaScript numbers, which round to the nearest integer and name the
//! option when they fall outside its range.

use serde::{Deserialize, Deserializer, de::Error};

/// An integer type a JavaScript number option rounds into.
pub trait Integer: Sized {
  /// The smallest value the type holds.
  const MIN: f64;
  /// The largest value the type holds.
  const MAX: f64;

  /// The type's value for `rounded`, which lies between `MIN` and `MAX`.
  fn from_rounded(rounded: f64) -> Self;
}

macro_rules! integer {
  ($($ty:ty),*) => {
    $(
      impl Integer for $ty {
        const MIN: f64 = <$ty>::MIN as f64;
        const MAX: f64 = <$ty>::MAX as f64;

        fn from_rounded(rounded: f64) -> Self {
          rounded as $ty
        }
      }
    )*
  };
}

integer!(u8, u32, i64);

/// `value` rounded into `T`, or an error naming the JavaScript option `name`.
pub fn round<T: Integer, E: Error>(name: &str, value: f64) -> Result<T, E> {
  round_within(name, value, T::MIN, T::MAX)
}

/// `value` rounded into `T` within `min..=max`, or an error naming the JavaScript option `name`.
fn round_within<T: Integer, E: Error>(name: &str, value: f64, min: f64, max: f64) -> Result<T, E> {
  let rounded = value.round();

  // `max + 1.0` bounds an integer exclusively, since `i64::MAX as f64` rounds up to 2^63.
  if rounded.is_finite() && rounded >= min && rounded < max + 1.0 {
    return Ok(T::from_rounded(rounded));
  }

  Err(E::custom(format!(
    "`{name}` must be a number from {min} to {max}, got {value}"
  )))
}

/// Deserializes the required option `name` as a rounded `T`.
pub fn required<'de, T: Integer, D: Deserializer<'de>>(
  name: &str,
  deserializer: D,
) -> Result<T, D::Error> {
  round(name, f64::deserialize(deserializer)?)
}

/// Deserializes the optional option `name` as a rounded `T`.
pub fn optional<'de, T: Integer, D: Deserializer<'de>>(
  name: &str,
  deserializer: D,
) -> Result<Option<T>, D::Error> {
  Option::<f64>::deserialize(deserializer)?
    .map(|value| round(name, value))
    .transpose()
}

/// Defines a `deserialize_with` function per option, which knows the option's JavaScript name.
macro_rules! options {
  ($($function:ident: $kind:ident $ty:ty = $name:literal;)*) => {
    $(
      #[doc = concat!("Deserializes `", $name, "`.")]
      pub fn $function<'de, D: Deserializer<'de>>(deserializer: D) -> Result<options!(@ty $kind $ty), D::Error> {
        $kind($name, deserializer)
      }
    )*
  };
  (@ty required $ty:ty) => { $ty };
  (@ty optional $ty:ty) => { Option<$ty> };
}

options! {
  width: required u32 = "width";
  height: required u32 = "height";
  optional_width: optional u32 = "width";
  optional_height: optional u32 = "height";
  fps: required u32 = "fps";
  time_ms: optional i64 = "timeMs";
  duration_ms: required u32 = "durationMs";
}

/// Deserializes `quality`, which saturates above 100 as `Quality::new` clamps it.
pub fn quality<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u8>, D::Error> {
  Option::<f64>::deserialize(deserializer)?
    .map(clamp_quality)
    .transpose()
}

/// `value` as a quality from 0 to 100, saturating a finite value above 100.
fn clamp_quality<E: Error>(value: f64) -> Result<u8, E> {
  let saturated = if value.is_finite() && value > 100.0 {
    100.0
  } else {
    value
  };

  round_within("quality", saturated, 0.0, 100.0)
}

#[cfg(test)]
mod tests {
  use serde::Deserialize;
  use serde::de::value::Error as ValueError;
  use serde_json::{Error, from_str};

  #[derive(Deserialize)]
  struct Options {
    #[serde(default, deserialize_with = "super::optional_width")]
    width: Option<u32>,
    #[serde(default, deserialize_with = "super::quality")]
    quality: Option<u8>,
  }

  fn read(json: &str) -> Result<Options, Error> {
    from_str(json)
  }

  #[test]
  fn rounds_a_fractional_number() {
    let options = read(r#"{ "width": 333.5, "quality": 74.4 }"#).unwrap();

    assert_eq!(options.width, Some(334));
    assert_eq!(options.quality, Some(74));
  }

  #[test]
  fn leaves_an_absent_option_unset() {
    let options = read("{}").unwrap();

    assert_eq!(options.width, None);
    assert_eq!(options.quality, None);
  }

  #[test]
  fn clamps_a_quality_above_100() {
    assert_eq!(read(r#"{ "quality": 500 }"#).unwrap().quality, Some(100));
  }

  #[test]
  fn names_an_option_out_of_range() {
    let error = read(r#"{ "quality": -5 }"#).err().unwrap().to_string();

    assert!(
      error.contains("`quality` must be a number from 0 to 100, got -5"),
      "{error}"
    );
  }

  #[test]
  fn rejects_a_time_past_i64() {
    assert!(super::round::<i64, ValueError>("timeMs", 9.3e18).is_err());
    assert!(super::round::<i64, ValueError>("timeMs", i64::MAX as f64).is_err());
  }

  #[test]
  fn rejects_a_non_finite_quality() {
    assert!(super::clamp_quality::<ValueError>(f64::NAN).is_err());
    assert!(super::clamp_quality::<ValueError>(f64::INFINITY).is_err());
  }

  #[test]
  fn rejects_a_negative_size() {
    let error = read(r#"{ "width": -1 }"#).err().unwrap().to_string();

    assert!(
      error.contains("`width` must be a number from 0 to 4294967295, got -1"),
      "{error}"
    );
  }
}
