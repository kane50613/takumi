//! A raster or SVG document a job renders, parsed once for every read and the render.

use std::{mem::replace, sync::Arc};

use serde::de::IgnoredAny;
use takumi_core::{
  Result as CoreResult,
  layout::{needs::RenderNeeds, node::Node, tree::RenderNode},
  resources::{deflate::Deflating, image::to_data_url},
  style::StyleSheet,
};
use takumi_raster::{
  MeasuredNode, SequentialScene, measure_tree, needs, render_tree, write_animation_deflating,
  write_image_deflating,
};

use crate::{
  append_css,
  document::{Context, Document, Rendering, nothing_held},
  error_code::ErrorCode,
  input::{ImageSource, decode_images},
  job::Inputs,
  options::{Draw, RenderAnimationOptions, RenderOptions},
  stylesheet,
};

/// What an image document outputs.
#[derive(Clone, Copy)]
pub enum Output {
  Image,
  /// The image as a `data:` URL.
  DataUrl,
  #[cfg(feature = "svg-output")]
  Svg,
  Measure,
}

impl Output {
  /// The output a binding names `name`.
  pub fn from_name(name: &str) -> Option<Self> {
    match name {
      "image" => Some(Self::Image),
      "dataUrl" => Some(Self::DataUrl),
      #[cfg(feature = "svg-output")]
      "svg" => Some(Self::Svg),
      "measure" => Some(Self::Measure),
      _ => None,
    }
  }
}

/// What an image document rendered.
pub enum Rendered {
  Bytes(Vec<u8>),
  /// SVG markup or a `data:` URL.
  Text(String),
  Measured(MeasuredNode),
}

/// A source parsed the first time a read or the render needs it.
enum Lazy<S, T> {
  Pending(S),
  Ready(T),
  Taken,
}

/// A tree and the stylesheet it renders with.
type ParsedTree = (Node, Arc<StyleSheet>);

/// An animation's scenes, each with how long it shows, and the stylesheet they render with.
type ParsedScenes = (Vec<(Node, u32)>, Arc<StyleSheet>);

impl<S, T: Clone> Lazy<S, T> {
  /// A copy of the parsed value, parsing the source with `parse` the first time.
  fn get<E>(
    &mut self,
    parse: impl FnOnce(S) -> Result<T, E>,
    gone: impl FnOnce() -> E,
  ) -> Result<T, E> {
    if let Self::Pending(_) = self {
      let Self::Pending(source) = replace(self, Self::Taken) else {
        return Err(gone());
      };

      *self = Self::Ready(parse(source)?);
    }

    match self {
      Self::Ready(parsed) => Ok(parsed.clone()),
      _ => Err(gone()),
    }
  }
}

/// The tree the last read built, or `node` styled under `options`.
fn styled_tree(
  read: Option<RenderNode>,
  options: &RenderOptions,
  node: Node,
  draw: Draw<'_>,
) -> CoreResult<RenderNode> {
  match read {
    Some(tree) => Ok(tree),
    None => Ok(options.raster(node, draw)?.into_tree()),
  }
}

/// A raster or SVG document: one tree, or an animation's scenes, and the output it holds while
/// its host deflates the PNG data in it.
pub struct ImageDocument<S> {
  kind: Kind<S>,
  held: Option<Deflating<CoreResult<Rendered>>>,
}

enum Kind<S> {
  Single {
    output: Output,
    tree: Lazy<S, ParsedTree>,
    options: RenderOptions,
  },
  Animation {
    scenes: Lazy<Vec<(S, u32)>, ParsedScenes>,
    options: RenderAnimationOptions<IgnoredAny>,
  },
}

impl<S> ImageDocument<S> {
  /// `source` rendered as `output` under `options`.
  pub fn single(source: S, options: RenderOptions, output: Output) -> Self {
    Self::new(Kind::Single {
      output,
      tree: Lazy::Pending(source),
      options,
    })
  }

  /// An animation of `scenes` under `options`.
  pub fn animation(scenes: Vec<(S, u32)>, options: RenderAnimationOptions<IgnoredAny>) -> Self {
    Self::new(Kind::Animation {
      scenes: Lazy::Pending(scenes),
      options,
    })
  }

  fn new(kind: Kind<S>) -> Self {
    Self { kind, held: None }
  }

  /// The images the render provides, taken from its options.
  pub fn take_images(&mut self) -> Vec<ImageSource> {
    match &mut self.kind {
      Kind::Single { options, .. } => options.images.take(),
      Kind::Animation { options, .. } => options.images.take(),
    }
    .unwrap_or_default()
  }

  /// The tree and stylesheet, or the scenes and stylesheet, parsed the first time.
  fn parsed<C: Context<Source = S>>(&mut self, context: &C) -> Result<Tree, C::Error> {
    let gone = || {
      C::error(
        ErrorCode::Internal,
        "this job already used its source".to_owned(),
      )
    };

    match &mut self.kind {
      Kind::Single { tree, options, .. } => {
        let css = options.css.take();

        tree
          .get(
            |source| {
              let (node, document) = context.parse(source)?;
              let sheet =
                stylesheet(context.cache(), append_css(css, document)).map_err(C::fail)?;

              Ok((node, sheet))
            },
            gone,
          )
          .map(|(node, sheet)| Tree::Single(node, sheet))
      }
      Kind::Animation { scenes, options } => {
        let css = options.css.take();

        scenes
          .get(
            |sources| {
              let mut document_css = Vec::new();
              let nodes = sources
                .into_iter()
                .map(|(source, duration_ms)| {
                  let (node, document) = context.parse(source)?;

                  document_css.extend(document);
                  Ok((node, duration_ms))
                })
                .collect::<Result<Vec<_>, C::Error>>()?;
              let sheet =
                stylesheet(context.cache(), append_css(css, document_css)).map_err(C::fail)?;

              Ok((nodes, sheet))
            },
            gone,
          )
          .map(|(nodes, sheet)| Tree::Scenes(nodes, sheet))
      }
    }
  }

  /// The families and grapheme images of `inputs` set on the options.
  fn apply(&mut self, inputs: &Inputs<'_>) {
    match &mut self.kind {
      Kind::Single { options, .. } => {
        options.font_families.clone_from(&inputs.font_families);
        options.grapheme_images = Some(inputs.grapheme_images.clone());
      }
      Kind::Animation { options, .. } => {
        options.font_families.clone_from(&inputs.font_families);
        options.grapheme_images = Some(inputs.grapheme_images.clone());
      }
    }
  }
}

/// A parsed document.
enum Tree {
  Single(Node, Arc<StyleSheet>),
  Scenes(Vec<(Node, u32)>, Arc<StyleSheet>),
}

impl<C: Context> Document<C> for ImageDocument<C::Source> {
  type Output = Rendered;

  fn read(&mut self, context: &C, inputs: Inputs<'_>) -> Result<RenderNeeds, C::Error> {
    let tree = self.parsed(context)?;

    self.apply(&inputs);

    let images = decode_images(
      context.cache(),
      inputs.images.iter().filter(|image| image.is_svg()),
    );

    match (tree, &mut self.kind) {
      (Tree::Single(node, stylesheet), Kind::Single { options, .. }) => {
        let draw = Draw {
          fonts: &inputs.fonts,
          cache: context.cache(),
          stylesheet,
          images,
        };

        let tree = options.raster(node, draw).map_err(C::fail)?.into_tree();
        let needs = tree.needs();

        inputs.keep_tree(tree);
        Ok(needs)
      }
      (Tree::Scenes(nodes, stylesheet), Kind::Animation { options, .. }) => {
        let draw = Draw {
          fonts: &inputs.fonts,
          cache: context.cache(),
          stylesheet,
          images,
        };

        Ok(
          options
            .frames(nodes, draw)
            .map_err(C::fail)?
            .into_iter()
            .map(|(options, _)| needs(options))
            .collect(),
        )
      }
      _ => Err(C::error(
        ErrorCode::Internal,
        "a document parsed as another kind".to_owned(),
      )),
    }
  }

  fn render(&mut self, context: &C, inputs: Inputs<'_>) -> Result<Rendering<Rendered>, C::Error> {
    match self.draw(context, inputs)?.try_ready() {
      Ok(rendered) => rendered.map(Rendering::Output).map_err(C::fail),
      Err(mut held) => {
        let data = held.take_needs();

        self.held = Some(held);
        Ok(Rendering::Deflate(data))
      }
    }
  }

  fn finish(&mut self, streams: Vec<Vec<u8>>) -> Result<Rendering<Rendered>, C::Error> {
    let held = self.held.take().ok_or_else(nothing_held::<C>)?;

    held
      .finish(streams)
      .map_err(C::fail)?
      .map(Rendering::Output)
      .map_err(C::fail)
  }
}

impl<S> ImageDocument<S> {
  /// The output under `inputs`, finished once its PNG data deflates.
  fn draw<C: Context<Source = S>>(
    &mut self,
    context: &C,
    inputs: Inputs<'_>,
  ) -> Result<Deflating<CoreResult<Rendered>>, C::Error> {
    let tree = self.parsed(context)?;
    let read = inputs.take_tree();

    self.apply(&inputs);

    let draw = Draw {
      fonts: &inputs.fonts,
      cache: context.cache(),
      stylesheet: match &tree {
        Tree::Single(_, sheet) | Tree::Scenes(_, sheet) => Arc::clone(sheet),
      },
      images: decode_images(context.cache(), inputs.images),
    };

    match (tree, &mut self.kind) {
      (
        Tree::Single(node, _),
        Kind::Single {
          output, options, ..
        },
      ) => match output {
        Output::Image => {
          let format = options
            .format
            .unwrap_or_default()
            .raster(options.quality, options.lossless);
          let tree = styled_tree(read, options, node, draw).map_err(C::fail)?;
          let image = render_tree(tree, options.viewport()).map_err(C::fail)?;
          let Some(format) = format else {
            return Ok(Deflating::ready(Ok(Rendered::Bytes(image.into_raw()))));
          };

          Ok(
            write_image_deflating(&image, format)
              .map_err(C::fail)?
              .map(|bytes| bytes.map(Rendered::Bytes)),
          )
        }
        Output::DataUrl => {
          let Some(format) = options.format.unwrap_or_default().raster(None, None) else {
            return Err(C::error(
              ErrorCode::InvalidInput,
              "Raw format is not supported for data URL".to_owned(),
            ));
          };
          let tree = styled_tree(read, options, node, draw).map_err(C::fail)?;
          let image = render_tree(tree, options.viewport()).map_err(C::fail)?;
          let content_type = format.content_type();

          Ok(
            write_image_deflating(&image, format)
              .map_err(C::fail)?
              .map(move |bytes| {
                bytes.map(|bytes| Rendered::Text(to_data_url(content_type, &bytes)))
              }),
          )
        }
        #[cfg(feature = "svg-output")]
        #[cfg(feature = "svg-output")]
        Output::Svg => Ok(
          options
            .render_svg(node, draw)
            .map_err(C::fail)?
            .map(|svg| Ok(Rendered::Text(svg))),
        ),
        Output::Measure => {
          let tree = styled_tree(read, options, node, draw).map_err(C::fail)?;

          Ok(Deflating::ready(Ok(Rendered::Measured(
            measure_tree(&tree, options.viewport()).map_err(C::fail)?,
          ))))
        }
      },
      (Tree::Scenes(nodes, _), Kind::Animation { options, .. }) => {
        let format = options
          .format
          .unwrap_or_default()
          .raster(options.quality, options.lossless);
        let scenes = options
          .frames(nodes, draw)
          .map_err(C::fail)?
          .into_iter()
          .map(|(options, duration_ms)| {
            SequentialScene::builder()
              .duration_ms(duration_ms)
              .options(options)
              .build()
          })
          .collect::<Vec<_>>();

        Ok(
          write_animation_deflating(&scenes, options.fps, format)
            .map_err(C::fail)?
            .map(|bytes| bytes.map(Rendered::Bytes)),
        )
      }
      _ => Err(C::error(
        ErrorCode::Internal,
        "a document parsed as another kind".to_owned(),
      )),
    }
  }
}
