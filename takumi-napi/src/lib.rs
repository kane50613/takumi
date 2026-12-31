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

macro_rules! work_task {
  (
    $name:ident($inner:ty) -> $output:ty => $js:ty;
    compute($this:ident) $compute:block
    resolve($env:ident, $out:ident) $resolve:block
  ) => {
    pub struct $name(pub(crate) $inner);

    impl crate::warning::Work for $name {
      type Output = $output;
      type JsValue = $js;

      fn compute(&mut self) -> napi::Result<Self::Output> {
        let $this = self;
        $compute
      }

      fn resolve(&mut self, $env: napi::Env, $out: Self::Output) -> napi::Result<Self::JsValue> {
        $resolve
      }
    }
  };
  (
    needs $name:ident { $field:ident: $inner:ty }
    compute($this:ident) $compute:block
  ) => {
    pub struct $name {
      $field: $inner,
      listed: Option<takumi_bindings_common::input::ListedFonts>,
    }

    impl crate::warning::Work for $name {
      type Output = takumi_raster::RenderNeeds;
      type JsValue = napi::bindgen_prelude::Unknown<'static>;

      fn compute(&mut self) -> napi::Result<Self::Output> {
        let $this = self;
        $compute
      }

      fn resolve(&mut self, env: napi::Env, output: Self::Output) -> napi::Result<Self::JsValue> {
        env.to_js_value(&takumi_bindings_common::listed_needs(
          output,
          self.listed.as_ref(),
        ))
      }
    }
  };
}

mod needs_task;
mod pdf_task;
mod pool;
mod render_animation_task;
mod render_job;
pub(crate) mod renderer;
mod tasks;
mod warning;

use std::fmt::Display;

use napi::{De, Env, Error, bindgen_prelude::*};
use napi_derive::napi;
pub use renderer::Renderer;

use serde::de::DeserializeOwned;
use takumi_bindings_common::{
  input::{FontOptions, node_from_json},
  renderer::set_default_glyph_mode,
  source_cache::{ParsedSource, Pass, SourceCache, SourceKind},
};
use takumi_core::{
  diagnostics::Warnings,
  html::{FromHtmlOptions, parse_html},
  layout::node::Node,
  resources::font::{FontResource, Fonts},
};

/// Keeps no glyphs in each `Renderer` created after this call when `bytes` is `0`, and glyphs again
/// otherwise. Glyphs share the renderer's `cache.maxBytes` with every other kind of data.
///
/// @deprecated Use `new Renderer({ cache: { glyphs: "none" } })`.
#[napi(catch_unwind, js_name = "setGlyphCacheMaxBytes")]
pub fn set_glyph_cache_max_bytes(bytes: f64) {
  set_default_glyph_mode(bytes);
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
  T::deserialize(&mut de).map_err(|e| Error::from_reason(e.to_string()))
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

/// A node tree from JS: JSON text from a `{ json }` object or HTML from a string, both parsed on
/// the worker thread, or a tree read from an object.
pub(crate) enum NodeSource {
  Json(String),
  Tree(Box<Node>),
  Html(String),
}

impl NodeSource {
  /// Reads `source`, leaving JSON text and HTML for [`NodeSource::into_parts`] to parse.
  pub(crate) fn from_js(source: Either<String, Object>, warnings: &Warnings) -> Result<Self> {
    let object = match source {
      Either::A(html) => return Ok(Self::Html(html)),
      Either::B(object) => object,
    };

    if let Some(json) = object.get::<String>("json")? {
      return Ok(Self::Json(json));
    }

    Node::deserialize_with_warnings(&mut De::new(&object), warnings)
      .map(|node| Self::Tree(Box::new(node)))
      .map_err(map_error)
  }

  /// The node tree and the CSS of an HTML source's `<style>` elements. JSON fails with the
  /// message the object path reports for the same input.
  /// A render takes the tree its needs pass left in `sources`.
  pub(crate) fn into_parts(
    self,
    sources: &SourceCache,
    pass: Pass,
    output: &Warnings,
  ) -> Result<ParsedSource> {
    match self {
      Self::Tree(node) => Ok((*node, Vec::new())),
      Self::Html(html) => sources.parse(SourceKind::Html, html, pass, output, |html, warnings| {
        let parsed = parse_html(html, FromHtmlOptions::default(), warnings).map_err(map_error)?;

        Ok((parsed.node, parsed.css))
      }),
      Self::Json(json) => sources.parse(SourceKind::Json, json, pass, output, |json, warnings| {
        let node = node_from_json(json, warnings)
          .map_err(|message| Error::from_reason(format!("{}, {message}", Status::InvalidArg)))?;

        Ok((node, Vec::new()))
      }),
    }
  }
}

pub(crate) fn map_error<E: Display>(err: E) -> napi::Error {
  napi::Error::from_reason(err.to_string())
}
