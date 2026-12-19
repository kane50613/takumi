//! The render options read from the JavaScript object a wasm binding receives.

use serde::de::{DeserializeOwned, value::Error as ValueError};
use serde_wasm_bindgen::{Deserializer, from_value};
use takumi_core::html::{FromHtmlOptions, parse_element};
use wasm_bindgen::JsValue;

use super::{
  BandInput, Dimensions, MarginInput, MarginKeyword, PageOverrideInput, PageRangeInput,
  PageRulesInput, PdfRenderOptions, SideInput, SizeInput, UncoveredTextInput, ViewportInput,
  parsed_band,
};
use crate::{
  error_code::{ErrorCode, coded_js_error},
  number,
  pdf::{
    InvalidOption,
    js::{JsFields, expected, number},
    metadata::{AttachmentInput, MetadataInput, PdfaInput, TaggedInput},
  },
};

impl PdfRenderOptions {
  /// The options `value` holds, each field read as its derived deserializer reads it, or the
  /// invalid-input error a wasm binding throws.
  pub fn from_js(value: &JsValue) -> Result<Self, JsValue> {
    Self::read(value).map_err(|error| coded_js_error(ErrorCode::InvalidInput, error.0).into())
  }

  fn read(value: &JsValue) -> Result<Self, InvalidOption> {
    if value.is_undefined() {
      return Ok(Self::default());
    }

    let fields = JsFields::new(value, "options")?;
    let band = |key: &str| {
      fields
        .get(key)?
        .map(|value| BandInput::from_js(&value, &fields.name(key)))
        .transpose()
    };

    Ok(Self {
      viewport: fields
        .get("viewport")?
        .map(|value| ViewportInput::from_js(&value))
        .transpose()?,
      size: fields
        .get("size")?
        .map(|value| SizeInput::from_js(&value))
        .transpose()?,
      landscape: fields.bool("landscape")?,
      margin: fields
        .get("margin")?
        .map(|value| MarginInput::from_js(&value))
        .transpose()?,
      background_color: fields.string("backgroundColor")?,
      header: band("header")?,
      footer: band("footer")?,
      pages: fields
        .get("pages")?
        .map(|value| PageRulesInput::from_js(&value))
        .transpose()?,
      page_ranges: fields.list("pageRanges", PageRangeInput::from_js)?,
      images: deserialized(fields.get("images")?)?,
      css: deserialized(fields.get("css")?)?,
      lang: fields.string("lang")?,
      metadata: fields
        .get("metadata")?
        .map(|value| MetadataInput::from_js(&value))
        .transpose()?,
      outline: fields.bool("outline")?,
      pdfa: fields
        .string("pdfa")?
        .map(|name| PdfaInput::try_from(name).map_err(InvalidOption))
        .transpose()?,
      tagged: fields
        .get("tagged")?
        .map(|value| TaggedInput::from_js(&value))
        .transpose()?,
      attachments: fields.list("attachments", AttachmentInput::from_js)?,
      uncovered_text: fields
        .string("uncoveredText")?
        .map(|name| UncoveredTextInput::try_from(name).map_err(InvalidOption))
        .transpose()?,
    })
  }
}

/// A field the image options also hold, read with the deserializer they read it with.
fn deserialized<T: DeserializeOwned + Default>(value: Option<JsValue>) -> Result<T, InvalidOption> {
  value
    .map(|value| from_value(value).map_err(|error| InvalidOption(error.to_string())))
    .unwrap_or_else(|| Ok(T::default()))
}

/// `value` rounded into the option `name`'s integer type.
fn rounded<T: number::Integer>(name: &str, value: f64) -> Result<T, InvalidOption> {
  number::round::<T, ValueError>(name, value).map_err(|error| InvalidOption(error.to_string()))
}

impl ViewportInput {
  fn from_js(value: &JsValue) -> Result<Self, InvalidOption> {
    let fields = JsFields::new(value, "viewport")?;

    Ok(Self {
      width: rounded(
        "width",
        fields
          .number("width")?
          .ok_or_else(|| expected("viewport.width", "a number"))?,
      )?,
      height: fields
        .number("height")?
        .map(|height| rounded("height", height))
        .transpose()?,
    })
  }
}

impl SizeInput {
  fn from_js(value: &JsValue) -> Result<Self, InvalidOption> {
    if let Some(name) = value.as_string() {
      return Ok(Self::Named(name));
    }

    let fields = JsFields::new(value, "size")
      .map_err(|_| expected("size", "a page size name or { width, height }"))?;
    let side = |key| {
      fields
        .number(key)?
        .map(|value| value as f32)
        .ok_or_else(|| expected(&fields.name(key), "a number"))
    };

    Ok(Self::Dimensions(Dimensions {
      width: side("width")?,
      height: side("height")?,
    }))
  }
}

impl MarginInput {
  fn from_js(value: &JsValue) -> Result<Self, InvalidOption> {
    if !value.is_object() {
      return SideInput::from_js(value, "margin").map(Self::Uniform);
    }

    let fields = JsFields::new(value, "margin")?;
    let side = |key: &str| {
      fields
        .get(key)?
        .map(|value| SideInput::from_js(&value, &fields.name(key)))
        .transpose()
    };

    Ok(Self::Sides {
      top: side("top")?,
      right: side("right")?,
      bottom: side("bottom")?,
      left: side("left")?,
    })
  }
}

impl SideInput {
  fn from_js(value: &JsValue, name: &str) -> Result<Self, InvalidOption> {
    if let Some(px) = value.as_f64() {
      return Ok(Self::Px(px as f32));
    }

    value
      .as_string()
      .and_then(|keyword| MarginKeyword::try_from(keyword).ok())
      .map(Self::Keyword)
      .ok_or_else(|| expected(name, "a number or \"auto\""))
  }
}

impl BandInput {
  fn from_js(value: &JsValue, name: &str) -> Result<Self, InvalidOption> {
    if let Some(on) = value.as_bool() {
      return if on {
        Err(InvalidOption(String::from(
          "a band is an element tree, HTML, or false; true names nothing",
        )))
      } else {
        Ok(Self::Off)
      };
    }

    if let Some(html) = value.as_string() {
      return Ok(Self::Html(html));
    }

    if let Some(number) = value.as_f64() {
      return Ok(Self::Html(number_text(number)));
    }

    if !value.is_object() {
      return Err(expected(name, "an element tree, HTML, or false"));
    }

    parse_element(
      Deserializer::from(value.clone()),
      FromHtmlOptions::default(),
    )
    .map(parsed_band)
    .map_err(|error| InvalidOption(error.to_string()))
  }
}

/// A number as a band's text, as `serde_wasm_bindgen` hands a whole number over as an integer.
fn number_text(number: f64) -> String {
  const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

  if number.fract() == 0.0 && number.abs() <= MAX_SAFE_INTEGER {
    (number as i64).to_string()
  } else {
    number.to_string()
  }
}

impl PageRulesInput {
  fn from_js(value: &JsValue) -> Result<Self, InvalidOption> {
    let fields = JsFields::new(value, "pages")?;
    let rule = |key: &str| {
      fields
        .get(key)?
        .map(|value| PageOverrideInput::from_js(&value, &fields.name(key)))
        .transpose()
    };

    Ok(Self {
      first: rule("first")?,
      last: rule("last")?,
      odd: rule("odd")?,
      even: rule("even")?,
    })
  }
}

impl PageOverrideInput {
  fn from_js(value: &JsValue, name: &str) -> Result<Self, InvalidOption> {
    let fields = JsFields::new(value, name)?;
    let band = |key: &str| {
      fields
        .get(key)?
        .map(|value| BandInput::from_js(&value, &fields.name(key)))
        .transpose()
    };

    Ok(Self {
      header: band("header")?,
      footer: band("footer")?,
    })
  }
}

impl PageRangeInput {
  fn from_js(value: &JsValue, name: &str) -> Result<Self, InvalidOption> {
    let page = |value: &JsValue, name: &str| {
      let page = number(value, name)?;

      if page.fract() == 0.0 && page >= 0.0 {
        Ok(page as usize)
      } else {
        Err(expected(name, "a whole page number"))
      }
    };

    if !value.is_object() {
      return page(value, name).map(Self::Single);
    }

    let fields = JsFields::new(value, name)?;
    let end = |key: &str| {
      fields
        .get(key)?
        .map(|value| page(&value, &fields.name(key)))
        .transpose()
    };

    Ok(Self::Span {
      from: end("from")?,
      to: end("to")?,
    })
  }
}
