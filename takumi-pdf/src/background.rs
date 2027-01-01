//! Background and mask layers of a box.

use std::sync::Arc;

#[cfg(all(feature = "svg", feature = "images"))]
use takumi_core::resources::image::ImageSource;
#[cfg(feature = "images")]
use takumi_core::{geometry::Size, layout::node::resolve_image};
use takumi_core::{
  geometry::{ComputedLayout as Layout, Point, Rect},
  layout::{
    background_image_geometry::{BackgroundLayer, ImageTiling},
    border::BorderProperties,
    tree::BoxRef,
  },
  painter::{
    BackgroundClipArea, BoxBackground, BoxFrame, BoxPainter, CellArea, CellBackground, FillShape,
    MaskPaint, MaskStroke,
  },
  path::Path,
  style::{Affine, BackgroundImage, BlendMode, FillRule, MaskType},
};

use crate::{
  device::GlyphBackground,
  emitter::Emitter,
  gradient::GradientTile,
  options::PT_PER_PX,
  paint::{draw_stream, fill_from_rgba, shape_path},
  writer::{
    mask::Mask,
    num::NormalizedF32,
    paint::{Fill, Paint, Pattern},
    surface::Surface,
    tagging::ContentTag,
  },
};

impl Emitter<'_> {
  /// Emits the background colour and image layers of the box `painter` paints.
  pub(crate) fn emit_background(
    &mut self,
    node: BoxRef<'_>,
    painter: &BoxPainter<'_>,
    frame: BoxFrame,
    surface: &mut Surface,
  ) {
    let canvas;
    let (painter, frame) = if self.window.background_bleed > 0.0 {
      let outset = self.window.background_bleed.ceil();
      canvas = painter.page_canvas(outset);
      (
        &canvas,
        BoxFrame::new(canvas.layout(), frame.origin - Point::new(outset, outset)),
      )
    } else {
      (painter, frame)
    };
    painter.background_color(frame.origin, &mut self.device(surface));
    self.emit_background_layers(node, &painter.background(), frame, surface);
  }

  /// Emits the background of `node`, a table part, over `background.area` inside its cell, both
  /// relative to `frame`, the box painting it.
  pub(crate) fn emit_cell_background(
    &mut self,
    node: BoxRef<'_>,
    frame: BoxFrame,
    background: CellBackground,
    surface: &mut Surface,
  ) {
    let cell_top = frame.origin.y + background.cell.offset.y;

    if self
      .window
      .excludes(cell_top, cell_top + background.cell.size.height)
    {
      return;
    }
    let at = background.area.offset;
    let layout = Layout {
      location: frame.layout.location + at,
      size: background.area.size,
      border: Default::default(),
      padding: Default::default(),
    };

    within_cell(frame.origin, background.cell, surface, |surface| {
      self.emit_background(
        node,
        &BoxPainter::new(&node.context, layout),
        BoxFrame::new(layout, frame.origin + at),
        surface,
      );
    });
  }

  /// Paints `background-image` layers bottom first, clipped to the `background-clip` box.
  fn emit_background_layers(
    &mut self,
    node: BoxRef<'_>,
    background: &BoxBackground<'_>,
    frame: BoxFrame,
    surface: &mut Surface,
  ) {
    if background.layers.is_empty() {
      return;
    }
    let Some(shape) = background.clip.shape(background.size) else {
      return;
    };
    let mask = background.clip.border_mask();
    let origin = frame.origin + background.offset;
    let clip = shape_path(&shape, origin);

    if mask.is_none() && clip.is_none() {
      return;
    }

    // A gradient in `content` with alternative text is that content, not a decoration of its box.
    if self.tagged && node.alternative_text.is_some() {
      self.start_tagged_node(node, surface);
    } else if self.tagged {
      surface.start_tagged(ContentTag::Artifact);
    }
    match (mask, &clip) {
      (Some(border), _) => {
        let mask = self.border_mask(&border, background.size, origin, surface);

        surface.push_mask(mask);
      }
      (None, Some(clip)) => surface.push_clip_path(clip, &shape.rule()),
      (None, None) => return,
    }
    self.paint_background_layers(node, background, frame, surface);
    surface.pop();
    if self.tagged {
      surface.end_tagged();
    }
  }

  /// Draws one layer, a repeated one as a single pattern tile.
  fn layer(
    &mut self,
    image: &BackgroundImage,
    node: BoxRef<'_>,
    tiling: &ImageTiling,
    origin: Point<f32>,
    surface: &mut Surface,
    tile_space: Affine,
  ) {
    let dest = tiling.dest;
    let Some(dest_path) = Rect::from_ltrb(
      origin.x + dest.left,
      origin.y + dest.top,
      origin.x + dest.right,
      origin.y + dest.bottom,
    )
    .map(Path::from_rect) else {
      return;
    };

    if let Some(at) = tiling.lone_origin() {
      let clipped = !tiling.covers(Rect {
        left: at.x,
        top: at.y,
        right: at.x + tiling.tile.width,
        bottom: at.y + tiling.tile.height,
      });

      if clipped {
        surface.push_clip_path(&dest_path, &FillRule::NonZero);
      }
      self.background_layer(image, node, tiling, origin + at, surface, Affine::IDENTITY);
      if clipped {
        surface.pop();
      }
      return;
    }

    let stream = draw_stream(surface, |tile| {
      self.background_layer(image, node, tiling, Point::ZERO, tile, tile_space);
    });
    let step = tiling.step();

    surface.set_fill(Some(Fill {
      paint: Paint::Pattern(Arc::new(Pattern {
        stream,
        transform: Affine::translation(origin.x + tiling.phase.x, origin.y + tiling.phase.y),
        width: step.width,
        height: step.height,
      })),
      opacity: NormalizedF32::ONE,
      rule: FillRule::NonZero,
    }));
    surface.draw_path(&dest_path);
  }

  fn background_layer(
    &mut self,
    image: &BackgroundImage,
    node: BoxRef<'_>,
    tiling: &ImageTiling,
    at: Point<f32>,
    surface: &mut Surface,
    pattern_space: Affine,
  ) {
    let size = tiling.tile;
    let (w, h) = (size.width, size.height);

    #[cfg(feature = "images")]
    if let BackgroundImage::Url(url) = image {
      if Rect::from_xywh(at.x, at.y, w, h).is_some_and(|tile| self.window.excludes_rect(tile)) {
        return;
      }

      let Ok(source) = resolve_image(url, &node.context.resources) else {
        return;
      };
      #[cfg(feature = "svg")]
      if let ImageSource::Svg(svg) = &source {
        self.draw_svg(svg, &node.context, at, tiling.image_size, size, surface);
        return;
      }
      let image = self.document.images.get(
        url,
        &source,
        &node.context,
        self.color_filter.as_ref(),
        surface.image_sample_size(size),
      );
      let Some(pdf_image) = self.drawable(url, image) else {
        return;
      };
      let Some(target) = Size::positive(w, h) else {
        return;
      };

      surface.push_transform(&Affine::translation(at.x, at.y));
      surface.draw_image(pdf_image, target);
      surface.pop();
      return;
    }
    let Some((paint, clip)) = (GradientTile {
      context: &node.context,
      filter: self.color_filter.as_ref(),
      size,
      at,
      space: pattern_space,
    })
    .paint(image) else {
      return;
    };
    let Some(path) = Rect::from_xywh(at.x, at.y, w, h).map(Path::from_rect) else {
      return;
    };

    if let Some(clip) = &clip {
      surface.push_clip_path(clip, &FillRule::NonZero);
    }
    surface.set_fill(Some(Fill {
      paint,
      opacity: NormalizedF32::ONE,
      rule: FillRule::NonZero,
    }));
    surface.draw_path(&path);
    if clip.is_some() {
      surface.pop();
    }
  }

  /// Builds the soft mask for `mask-image`, drawing its layers into their own stream.
  pub(crate) fn mask(
    &mut self,
    node: BoxRef<'_>,
    frame: BoxFrame,
    surface: &mut Surface,
  ) -> Option<Mask> {
    let images = node.context.style.misc2_data.mask_image.as_deref()?;

    if !images.iter().any(BackgroundImage::paints) {
      return None;
    }
    let filter = self.color_filter.take();
    let border =
      BorderProperties::from_context(&node.context, frame.layout.size, frame.layout.border);
    let mask = BoxBackground::mask(&node.context, frame.layout, border, frame.layout.location);
    let plain = mask.layers.iter().all(BackgroundLayer::is_plain_mask);
    let stream = draw_stream(surface, |content| {
      if plain {
        for layer in &mask.layers {
          self.mask_layer(layer, node, frame, content);
        }
      } else {
        self.composite_mask(&mask, node, frame, content);
      }
    });

    self.color_filter = filter;
    let kind = if plain {
      MaskType::Alpha
    } else {
      MaskType::Luminance
    };

    Some(Mask::new(stream, kind))
  }

  fn mask_layer(
    &mut self,
    layer: &BackgroundLayer<'_>,
    node: BoxRef<'_>,
    frame: BoxFrame,
    surface: &mut Surface,
  ) {
    self.layer(
      layer.image,
      node,
      &layer.tiling,
      frame.origin,
      surface,
      Affine::IDENTITY,
    );
  }

  /// Draws `mask`'s layers as one luminance picture, each blended onto those before it.
  fn composite_mask(
    &mut self,
    mask: &BoxBackground<'_>,
    node: BoxRef<'_>,
    frame: BoxFrame,
    surface: &mut Surface,
  ) {
    let offset = frame.layout.location;
    let border =
      BorderProperties::from_context(&node.context, frame.layout.size, frame.layout.border);
    let origin = frame.origin + mask.offset;
    let Some(cover) = shape_path(&FillShape::Rect(mask.size), origin) else {
      return;
    };
    let fill_cover = |surface: &mut Surface, level: u8| {
      surface.set_fill(Some(fill_from_rgba([level, level, level, 255], 1.0)));
      surface.set_stroke(None);
      surface.draw_path(&cover);
    };

    fill_cover(surface, 0);
    for layer in &mask.layers {
      let area = BackgroundClipArea::mask(layer.clip, frame.layout, border, offset);
      let Some(shape) = area.shape(mask.size) else {
        continue;
      };
      let Some(clip) = shape_path(&shape, origin) else {
        continue;
      };

      surface.push_clip_path(&clip, &shape.rule());
      for stroke in MaskStroke::of(layer.composite) {
        let blended = stroke.blend_mode != BlendMode::Normal;
        let gray = stroke.paint == MaskPaint::Gray;
        let shaped = stroke.paint != MaskPaint::Black;

        if blended {
          surface.push_blend_mode(stroke.blend_mode);
        }
        if gray {
          surface.push_isolated();
          fill_cover(surface, 0);
        }
        if shaped {
          let alpha = draw_stream(surface, |content| {
            self.mask_layer(layer, node, frame, content);
          });

          surface.push_mask(Mask::new(alpha, MaskType::Alpha));
        }

        fill_cover(surface, stroke.paint.level());
        for pushed in [shaped, gray, blended] {
          if pushed {
            surface.pop();
          }
        }
      }
      surface.pop();
    }
    surface.set_fill(None);
  }

  /// Paints `background`'s layers, `node`'s laid over `frame`, unclipped.
  pub(crate) fn paint_background_layers(
    &mut self,
    node: BoxRef<'_>,
    background: &BoxBackground<'_>,
    frame: BoxFrame,
    surface: &mut Surface,
  ) {
    for layer in &background.layers {
      let blended = layer.blend_mode != BlendMode::Normal;

      if blended {
        surface.push_blend_mode(layer.blend_mode);
      }
      self.layer(
        layer.image,
        node,
        &layer.tiling,
        frame.origin,
        surface,
        Affine::scale(PT_PER_PX, PT_PER_PX),
      );
      if blended {
        surface.pop();
      }
    }
  }

  /// One layer as a pattern glyphs can be filled with, over a box whose border box sits at
  /// `origin`. An axis with one tile repeats it farther apart than the layer's `dest` reaches.
  fn layer_pattern(
    &mut self,
    image: &BackgroundImage,
    node: BoxRef<'_>,
    tiling: &ImageTiling,
    origin: Point<f32>,
    surface: &mut Surface,
  ) -> Option<Paint> {
    let (xs, ys) = tiling.origins();
    let (first_x, first_y) = (*xs.first()?, *ys.first()?);
    let step = tiling.step();
    let dest = tiling.dest;
    let lone =
      |start: f32, end: f32, tile: f32, first: f32| end - start + tile + (first - start).abs();
    let width = if xs.len() > 1 {
      step.width
    } else {
      lone(dest.left, dest.right, tiling.tile.width, first_x)
    };
    let height = if ys.len() > 1 {
      step.height
    } else {
      lone(dest.top, dest.bottom, tiling.tile.height, first_y)
    };
    let stream = draw_stream(surface, |inner| {
      self.background_layer(
        image,
        node,
        tiling,
        Point::ZERO,
        inner,
        Affine::scale(PT_PER_PX, PT_PER_PX),
      );
    });

    Some(Paint::Pattern(Arc::new(Pattern {
      stream,
      transform: Affine::translation(origin.x + first_x, origin.y + first_y),
      width,
      height,
    })))
  }

  /// The paints `background`, `node`'s laid over `frame`, fills glyphs with: its colour, then
  /// each layer.
  pub(crate) fn background_fills(
    &mut self,
    node: BoxRef<'_>,
    background: &BoxBackground<'_>,
    frame: BoxFrame,
    surface: &mut Surface,
  ) -> Vec<GlyphBackground> {
    let mut fills = Vec::new();
    let rect_clip = |left: f32, top: f32, right: f32, bottom: f32| {
      Rect::from_ltrb(
        frame.origin.x + left,
        frame.origin.y + top,
        frame.origin.x + right,
        frame.origin.y + bottom,
      )
      .map(Path::from_rect)
    };

    if let Some(color) = background.color {
      let offset = background.offset;

      fills.push(GlyphBackground {
        fill: fill_from_rgba(self.filtered(color), 1.0),
        clip: rect_clip(
          offset.x,
          offset.y,
          offset.x + background.size.width,
          offset.y + background.size.height,
        ),
      });
    }

    for layer in &background.layers {
      let tiling = &layer.tiling;
      let Some(paint) = self.layer_pattern(layer.image, node, tiling, frame.origin, surface) else {
        continue;
      };
      let dest = tiling.dest;
      let clip = rect_clip(dest.left, dest.top, dest.right, dest.bottom);

      fills.push(GlyphBackground {
        fill: Fill {
          paint,
          opacity: NormalizedF32::ONE,
          rule: FillRule::NonZero,
        },
        clip,
      });
    }
    fills
  }
}

/// Runs `emit` clipped to `cell`, relative to `origin`.
pub(crate) fn within_cell(
  origin: Point<f32>,
  cell: CellArea,
  surface: &mut Surface,
  emit: impl FnOnce(&mut Surface),
) {
  let clip = shape_path(&FillShape::Rect(cell.size), origin + cell.offset);

  let Some(clip) = clip else {
    return;
  };

  surface.push_clip_path(&clip, &FillRule::NonZero);
  emit(surface);
  surface.pop();
}
