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
use takumi_bindings_common::{
  input::ListedFont,
  pdf::{Band, Document, MeasuredSize, PdfRenderOptions, RenderedPdf},
  source_cache::Pass,
};
use takumi_core::{
  Fonts,
  diagnostics::{Warning, Warnings},
  layout::node::Node,
};

use crate::{
  NodeSource, map_error,
  needs_task::with_listed,
  renderer::{PdfMeasuredSize, PdfOutput, RendererState},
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
  warnings: Warnings,
}

impl PdfJob {
  pub(crate) fn new(
    source: NodeSource,
    options: PdfRenderOptions<BandInput>,
    state: Arc<RendererState>,
    warnings: &Warnings,
  ) -> Self {
    Self {
      fonts: state.fonts.for_render(&options.font_scope),
      input: Some((source, options)),
      state,
      warnings: warnings.clone(),
    }
  }

  /// The document with its main tree and bands parsed.
  fn document(&mut self, pass: Pass) -> Result<Document<BandInput>> {
    let Some((source, options)) = self.input.take() else {
      return Err(Error::from_reason("this PDF job already used its input"));
    };

    let warnings = &self.warnings;

    Document::read(
      source.into_parts(&self.state.sources, pass, warnings)?,
      options,
      warnings,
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

work_task! {
  PdfRenderTask(PdfJob) -> Vec<u8> => Uint8Array;
  compute(this) { this.0.document(Pass::Render)?.render(&this.0.fonts, &this.0.state.cache).map_err(map_error) }
  resolve(_env, output) { Ok(output.into()) }
}

work_task! {
  PdfLayoutTask(PdfJob) -> RenderedPdf => PdfOutput;
  compute(this) { this.0.document(Pass::Render)?.render_document(&this.0.fonts, &this.0.state.cache).map_err(map_error) }
  resolve(env, output) {
    Ok(PdfOutput {
      data: output.bytes.into(),
      page_count: output.page_count as u32,
      rects: env.to_js_value(&output.rects)?,
    })
  }
}

work_task! {
  PdfMeasureTask(PdfJob) -> MeasuredSize => PdfMeasuredSize;
  compute(this) { this.0.document(Pass::Render)?.measure(&this.0.fonts, &this.0.state.cache).map_err(map_error) }
  resolve(_env, output) {
    Ok(PdfMeasuredSize {
      width: f64::from(output.width),
      height: f64::from(output.height),
    })
  }
}

work_task! {
  needs PdfNeedsTask { job: PdfJob }
  compute(this) { this.job.document(Pass::Needs)?.needs(&this.job.fonts, &this.job.state.cache).map_err(map_error) }
}

impl PdfNeedsTask {
  pub(crate) fn new(
    source: NodeSource,
    mut options: PdfRenderOptions<BandInput>,
    fonts: Option<Vec<ListedFont>>,
    state: Arc<RendererState>,
    warnings: &Warnings,
  ) -> Self {
    let listed = state.listed(&mut options.font_families, fonts);
    let mut job = PdfJob::new(source, options, state, warnings);

    job.fonts = with_listed(job.fonts, listed.as_ref());

    Self { job, listed }
  }
}
