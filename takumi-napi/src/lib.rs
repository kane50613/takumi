//! Node.js N-API bindings for Takumi.

#![deny(
  clippy::unwrap_used,
  clippy::expect_used,
  clippy::panic,
  clippy::unreachable,
  clippy::todo,
  clippy::unimplemented
)]
#![cfg_attr(
  test,
  allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
  )
)]
#![deny(missing_docs)]

mod job;
mod load_font_file_task;
mod load_font_task;
mod measure_task;
mod needs_task;
mod pool;
mod render_animation_task;
mod render_job;
mod render_task;
pub(crate) mod renderer;
mod svg_render_task;
mod warning;

use std::{fmt::Display, sync::Arc};

use napi::{De, Env, Error, bindgen_prelude::*};
use napi_derive::napi;
pub use renderer::Renderer;
use renderer::RendererState;
use serde::de::DeserializeOwned;
use takumi_bindings_common::{
  append_css,
  error_code::{Coded, ErrorCode},
  input::{FontOptions, element_from_json},
  source_cache::{ParsedSource, SourceCache, SourceKind},
  stylesheet,
};
use takumi_core::{
  diagnostics::{self, Warning},
  html::{FromHtmlOptions, parse_element, parse_html},
  layout::node::Node,
  resources::font::{FontResource, Fonts},
  style::{CssSource, StyleSheet},
};

/// A font family produced by `registerFont`, with the faces it contains.
#[napi(object)]
pub struct RegisteredFamily {
  /// Family name as stored by the font system (normalized; reflects any override).
  pub name: String,
  /// Faces registered under this family.
  pub faces: Vec<RegisteredFace>,
}

/// A single face within a `RegisteredFamily`.
#[napi(object)]
pub struct RegisteredFace {
  /// Weight class, typically `1`–`1000`.
  pub weight: f64,
  /// CSS `font-style` value (`normal`, `italic`, or `oblique [<angle>deg]`).
  pub style: String,
  /// Width as a percentage of normal (e.g. `100`).
  pub width: f64,
  /// Index of the face within its source collection.
  pub index: u32,
}

impl From<takumi_core::resources::font::RegisteredFamily> for RegisteredFamily {
  fn from(family: takumi_core::resources::font::RegisteredFamily) -> Self {
    Self {
      name: family.name,
      faces: family.faces.into_iter().map(Into::into).collect(),
    }
  }
}

impl From<takumi_core::resources::font::RegisteredFace> for RegisteredFace {
  fn from(face: takumi_core::resources::font::RegisteredFace) -> Self {
    Self {
      weight: face.weight as f64,
      style: face.style,
      width: face.width as f64,
      index: face.index,
    }
  }
}

/// Bytes copied out of a JS buffer, so a worker thread never reads memory JS can rewrite or detach.
#[derive(Default)]
pub(crate) struct JsBytes(Box<[u8]>);

impl AsRef<[u8]> for JsBytes {
  fn as_ref(&self) -> &[u8] {
    &self.0
  }
}

impl JsBytes {
  pub(crate) fn into_vec(self) -> Vec<u8> {
    self.0.into_vec()
  }

  pub(crate) fn from_object(env: Env, value: Object) -> Result<Self> {
    read_bytes(env, value, |bytes| Self(Box::from(bytes)))
  }
}

/// Calls `read` with the bytes of a JS buffer, borrowed for the call alone.
fn read_bytes<R>(env: Env, value: Object, read: impl FnOnce(&[u8]) -> R) -> Result<R> {
  if value.is_buffer()? {
    // SAFETY: `value` is a live Buffer in `env`, and the slice is dropped before this call returns.
    let buffer = unsafe { BufferSlice::from_napi_value(env.raw(), value.raw()) }?;
    return Ok(read(&buffer));
  }

  if value.is_typedarray()? {
    // SAFETY: `value` is a live typed array in `env`, whose element type `from_napi_value` checks,
    // and the slice is dropped before this call returns.
    let array = unsafe { Uint8ArraySlice::from_napi_value(env.raw(), value.raw()) }?;
    return Ok(read(&array));
  }

  if value.is_arraybuffer()? {
    // SAFETY: `value` is a live ArrayBuffer in `env`, and the view is dropped before this call
    // returns.
    let buffer = unsafe { ArrayBuffer::from_napi_value(env.raw(), value.raw()) }?;
    return Ok(read(&buffer));
  }

  Err(Error::from_reason(
    "Expected Buffer, ArrayBuffer, or Uint8Array".to_owned(),
  ))
}

/// The font a `Font` input describes, copied unless [`Fonts::resolved`] finds its bytes.
pub(crate) fn read_font(env: Env, font: Object, fonts: &Fonts) -> Result<FontResource<'static>> {
  let resolve = |info: FontOptions, data: Object| {
    read_bytes(env, data, |bytes| {
      let resource = info.resource(bytes).map_err(map_error)?;

      Ok(
        fonts
          .resolved(&resource)
          .unwrap_or_else(|| resource.into_owned()),
      )
    })?
  };

  if font.is_buffer()? || font.is_typedarray()? || font.is_arraybuffer()? {
    return resolve(FontOptions::default(), font);
  }

  resolve(
    deserialize_with_tracing(font)?,
    font.get_named_property("data")?,
  )
}

pub(crate) fn deserialize_with_tracing<T: DeserializeOwned>(value: Object) -> Result<T> {
  let mut de = De::new(&value);
  T::deserialize(&mut de).map_err(|error| tagged(ErrorCode::InvalidInput, error))
}

/// Options read from `options`, their defaults when it is absent.
pub(crate) fn read_options<T: DeserializeOwned + Default>(options: Option<Object>) -> Result<T> {
  Ok(
    options
      .map(deserialize_with_tracing)
      .transpose()?
      .unwrap_or_default(),
  )
}

/// A document from JS: an element tree's JSON text from a `{ json }` object or HTML from a
/// string, both parsed on the worker thread, or an element tree read from any other object, with
/// the CSS of its `<style>` elements and the warnings reading it gave.
pub(crate) enum NodeSource {
  Json(String),
  Tree(Box<ParsedSource>, Vec<Warning>),
  Html(String),
}

impl NodeSource {
  /// Reads `source`, leaving JSON text and HTML for [`NodeSource::into_parts`] to parse.
  pub(crate) fn from_js(source: Either<String, Object>) -> Result<Self> {
    let object = match source {
      Either::A(html) => return Ok(Self::Html(html)),
      Either::B(object) => object,
    };

    if let Some(json) = object.get::<String>("json")? {
      return Ok(Self::Json(json));
    }

    // The tree is read on the JS thread, so its warnings wait for the render that collects them.
    let (parsed, warnings) = diagnostics::collect(|| {
      parse_element(&mut De::new(&object), FromHtmlOptions::default())
        .map(|parsed| (parsed.node, parsed.css))
        .map_err(|error| tagged(ErrorCode::InvalidInput, error.reason))
    });

    parsed.map(|parsed| Self::Tree(Box::new(parsed), warnings))
  }

  /// The node tree and the CSS of an HTML source's `<style>` elements. JSON fails with the
  /// message the object path reports for the same input.
  /// HTML and JSON come from `sources` when they are the text it parsed last.
  pub(crate) fn into_parts(self, sources: &SourceCache) -> Result<ParsedSource> {
    match self {
      Self::Tree(parsed, warnings) => {
        warnings.into_iter().for_each(diagnostics::warn);

        Ok(*parsed)
      }
      Self::Html(html) => sources.parse(SourceKind::Html, &html, |html| {
        let parsed = parse_html(html, FromHtmlOptions::default()).map_err(map_error)?;

        Ok((parsed.node, parsed.css))
      }),
      Self::Json(json) => sources.parse(SourceKind::Json, &json, |json| {
        element_from_json(json).map_err(|message| tagged(ErrorCode::InvalidInput, message))
      }),
    }
  }
}

/// A render's source and the CSS that styles it, read on the main thread and parsed on the worker.
pub(crate) struct RenderInput {
  source: NodeSource,
  css: Option<Vec<CssSource>>,
}

impl RenderInput {
  pub(crate) fn new(source: NodeSource, css: Option<Vec<CssSource>>) -> Self {
    Self { source, css }
  }

  /// The node tree and the stylesheet the render uses, `<style>` elements of HTML included.
  pub(crate) fn resolve(self, state: &RendererState) -> Result<(Node, Arc<StyleSheet>)> {
    let (node, document_css) = self.source.into_parts(&state.sources)?;
    let stylesheet =
      stylesheet(&state.cache, append_css(self.css, document_css)).map_err(map_error)?;

    Ok((node, stylesheet))
  }
}

/// Separates the code a reason is tagged with from its message, until [`throwing`] makes it the
/// thrown error's `code`. A task's result crosses threads as a Rust error, which has no room for it.
const CODE_SEPARATOR: char = '\u{1f}';

/// An error with `message`, tagged with `code` for [`throwing`].
pub(crate) fn tagged(code: ErrorCode, message: impl Display) -> napi::Error {
  napi::Error::from_reason(format!("{}{CODE_SEPARATOR}{message}", code.as_str()))
}

pub(crate) fn map_error<E: Display + Coded>(error: E) -> napi::Error {
  tagged(error.code(), error)
}

/// `result` with its error made the JavaScript error to throw, whose `code` is the code it was
/// tagged with.
pub(crate) fn throwing<T>(env: &Env, result: Result<T>) -> Result<T> {
  result.map_err(|error| {
    let Some((code, message)) = error.reason.split_once(CODE_SEPARATOR) else {
      return error;
    };

    let thrown = env
      .create_error(napi::Error::from_reason(message))
      .and_then(|mut object| {
        object.set_named_property("code", code)?;

        Ok(object)
      });

    match thrown {
      Ok(object) => napi::Error::from(object.to_unknown()),
      Err(error) => error,
    }
  })
}
