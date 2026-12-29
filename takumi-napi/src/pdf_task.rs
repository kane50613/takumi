//! PDF renders, measures and needs reads, read on the JS thread and run on a worker.

use std::{
  fmt::{self, Formatter},
  sync::Arc,
};

use napi::bindgen_prelude::*;
use serde::{
  Deserialize, Deserializer,
  de::{self, MapAccess, Unexpected, Visitor, value::MapAccessDeserializer},
};
use takumi_bindings_common::source_cache::Pass;
use takumi_bindings_common::{
  input::{ListedFont, ListedFonts},
  pdf::{Band, Document, MeasuredSize, PdfRenderOptions, RenderedPdf},
};
use takumi_core::{
  Fonts,
  diagnostics::{Warning, Warnings},
  layout::node::Node,
};

use crate::{
  NodeSource, map_error,
  needs_task::with_listed,
  renderer::{PdfMeasuredSize, PdfOutput, PdfRect, RenderNeeds, RendererState},
  warning::Work,
};

/// A band as the caller writes it, its HTML left for the worker to parse.
#[derive(Default)]
pub(crate) enum BandInput {
  #[default]
  Off,
  Html(String),
  Tree(Box<Node>, Vec<Warning>),
}

impl<'de> Deserialize<'de> for BandInput {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
    struct BandVisitor;

    impl<'de> Visitor<'de> for BandVisitor {
      type Value = BandInput;

      fn expecting(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("a node, HTML, or `false`")
      }

      fn visit_bool<E: de::Error>(self, on: bool) -> std::result::Result<BandInput, E> {
        if on {
          return Err(E::invalid_value(Unexpected::Bool(on), &self));
        }

        Ok(BandInput::Off)
      }

      fn visit_str<E: de::Error>(self, html: &str) -> std::result::Result<BandInput, E> {
        Ok(BandInput::Html(html.to_owned()))
      }

      fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<BandInput, A::Error> {
        let (node, diagnostics) = Warnings::collect(|warnings| {
          Node::deserialize_with_warnings(MapAccessDeserializer::new(map), warnings)
        });
        node.map(|node| BandInput::Tree(Box::new(node), diagnostics))
      }
    }

    deserializer.deserialize_any(BandVisitor)
  }
}

/// A document and its options, with the fonts of the renderer when the call was made.
pub(crate) struct PdfJob {
  input: Option<(NodeSource, PdfRenderOptions<BandInput>)>,
  fonts: Arc<Fonts>,
  state: Arc<RendererState>,
}

impl PdfJob {
  pub(crate) fn new(
    source: NodeSource,
    options: PdfRenderOptions<BandInput>,
    state: Arc<RendererState>,
  ) -> Self {
    Self {
      fonts: state.fonts.for_render(&options.font_scope),
      input: Some((source, options)),
      state,
    }
  }

  /// The document with its main tree and bands parsed.
  fn document(&mut self, pass: Pass, warnings: &Warnings) -> Result<Document<BandInput>> {
    let Some((source, options)) = self.input.take() else {
      return Err(Error::from_reason("this PDF job already used its input"));
    };

    Document::read(
      source.into_parts(&self.state.sources, pass, warnings)?,
      options,
      |band| {
        Ok(match band {
          BandInput::Off => (Band::Off, Vec::new()),
          BandInput::Tree(node, diagnostics) => {
            warnings.replay(diagnostics);
            (Band::Node(node.clone()), Vec::new())
          }
          BandInput::Html(html) => {
            let (node, css) =
              NodeSource::Html(html.clone()).into_parts(&self.state.bands, pass, warnings)?;

            (node.into(), css)
          }
        })
      },
    )
  }
}

pub struct PdfRenderTask(pub(crate) PdfJob);

impl Work for PdfRenderTask {
  type Output = Vec<u8>;
  type JsValue = Uint8Array;

  fn compute(&mut self, warnings: &Warnings) -> Result<Self::Output> {
    let document = self.0.document(Pass::Render, warnings)?;

    document
      .render(&self.0.fonts, &self.0.state.cache, warnings)
      .map_err(map_error)
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(output.into())
  }
}

pub struct PdfLayoutTask(pub(crate) PdfJob);

impl Work for PdfLayoutTask {
  type Output = RenderedPdf;
  type JsValue = PdfOutput;

  fn compute(&mut self, warnings: &Warnings) -> Result<Self::Output> {
    let document = self.0.document(Pass::Render, warnings)?;

    document
      .render_document(&self.0.fonts, &self.0.state.cache, warnings)
      .map_err(map_error)
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(PdfOutput {
      data: output.bytes.into(),
      page_count: output.page_count as u32,
      rects: output
        .rects
        .into_iter()
        .map(|rect| PdfRect {
          id: rect.id,
          page: rect.page as u32,
          x: rect.x.into(),
          y: rect.y.into(),
          width: rect.width.into(),
          height: rect.height.into(),
        })
        .collect(),
    })
  }
}

pub struct PdfMeasureTask(pub(crate) PdfJob);

impl Work for PdfMeasureTask {
  type Output = MeasuredSize;
  type JsValue = PdfMeasuredSize;

  fn compute(&mut self, warnings: &Warnings) -> Result<Self::Output> {
    let document = self.0.document(Pass::Render, warnings)?;

    document
      .measure(&self.0.fonts, &self.0.state.cache, warnings)
      .map_err(map_error)
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(PdfMeasuredSize {
      width: f64::from(output.width),
      height: f64::from(output.height),
    })
  }
}

pub struct PdfNeedsTask {
  job: PdfJob,
  listed: Option<ListedFonts>,
}

impl PdfNeedsTask {
  pub(crate) fn new(
    source: NodeSource,
    mut options: PdfRenderOptions<BandInput>,
    fonts: Option<Vec<ListedFont>>,
    state: Arc<RendererState>,
  ) -> Self {
    let listed = state.listed(&mut options.font_families, fonts);
    let mut job = PdfJob::new(source, options, state);

    job.fonts = with_listed(job.fonts, listed.as_ref());

    Self { job, listed }
  }
}

impl Work for PdfNeedsTask {
  type Output = takumi_raster::RenderNeeds;
  type JsValue = RenderNeeds;

  fn compute(&mut self, warnings: &Warnings) -> Result<Self::Output> {
    let document = self.job.document(Pass::Needs, warnings)?;

    document
      .needs(&self.job.fonts, &self.job.state.cache, warnings)
      .map_err(map_error)
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(RenderNeeds::new(output, self.listed.as_ref()))
  }
}
