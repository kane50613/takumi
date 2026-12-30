use super::*;
impl GlyphDevice for CanvasDevice<'_> {
  fn fill_background_layers(
    &mut self,
    background: &StripBackground<'_>,
    clip: &FillShape,
    transform: Affine,
  ) {
    let context = background.context;
    // The strip rasterizes on the device pixel grid, so its layers land where they snapped.
    let origin = background.strip.origin;
    let device = if self.canvas.transform.only_translation() {
      Point {
        x: origin.x + self.canvas.transform.x,
        y: origin.y + self.canvas.transform.y,
      }
    } else {
      origin
    };
    let fraction = Point {
      x: device.x - device.x.floor(),
      y: device.y - device.y.floor(),
    };
    let size = Size {
      width: (background.strip.layout.size.width + fraction.x).ceil() as u32,
      height: (background.strip.layout.size.height + fraction.y).ceil() as u32,
    };
    let box_to_strip = Affine::translation(fraction.x - origin.x, fraction.y - origin.y);
    let Some(fill) = self.visible_fill(clip, transform) else {
      return;
    };
    // Only the strip pixels under the fill show, as Blink's shader fills the strip under its clip.
    let Some(window) = fill.source_window(box_to_strip, size) else {
      return;
    };
    let layers = background_layers(
      &background.background,
      Rect {
        left: window.left as f32 - fraction.x,
        top: window.top as f32 - fraction.y,
        right: window.right() as f32 - fraction.x,
        bottom: window.bottom() as f32 - fraction.y,
      },
      context,
      self.canvas.transform * Affine::translation(origin.x, origin.y),
      false,
    );
    let tile = rasterize_layers(
      &self.canvas.budget,
      layers,
      Size::new(window.width, window.height),
      context,
      BorderProperties::default(),
      Affine::translation(
        fraction.x - window.left as f32,
        fraction.y - window.top as f32,
      ),
    )
    .unwrap_or_else(|error| {
      self.error.get_or_insert(error);
      None
    });

    if let Some(tile) = &tile {
      self.composite_fill(
        fill,
        tile.into(),
        Affine::translation(-window.left as f32, -window.top as f32) * box_to_strip,
        context.style.misc_inherited_data.image_rendering,
      );
    }
  }

  fn fill_text_clip(
    &mut self,
    background: &StripBackground<'_>,
    clip: &FillShape,
    transform: Affine,
    mask: &mut dyn FnMut(&mut dyn GlyphDevice),
  ) {
    let bounds = match clip {
      FillShape::Rect(size) => Some(LayerBounds {
        size: *size,
        transform,
      }),
      _ => None,
    };

    self.with_painted_mask(
      bounds,
      |device| mask(device),
      |device| background.fill(clip, transform, device),
    );
  }

  fn begin_shadow(&mut self, shadow: &SizedShadow) {
    self.shadow = Some(*shadow);
  }

  fn end_shadow(&mut self) {
    self.shadow = None;
  }

  fn draw_glyph_run(&mut self, run: &TextFragment<'_>, fill: GlyphFill, frame: BoxFrame) {
    if let Err(error) = self.draw_glyphs(run, fill, frame) {
      self.error.get_or_insert(error);
    }
  }

  fn draw_image_glyph(
    &mut self,
    glyph: &ImageGlyph,
    size: Size<f32>,
    _fill: GlyphFill,
    transform: Affine,
  ) {
    if let Err(error) = self.draw_cluster_image(glyph, size, transform) {
      self.error.get_or_insert(error);
    }
  }
}

impl CanvasDevice<'_> {
  /// Draws `glyph`'s image over `size` at `transform` as a bitmap glyph decoded at the size it
  /// lands at, so it casts a shadow as a colour glyph does.
  fn draw_cluster_image(
    &mut self,
    glyph: &ImageGlyph,
    size: Size<f32>,
    transform: Affine,
  ) -> Result<()> {
    let (scale_x, scale_y) = (self.canvas.transform * transform).scale_components();
    let width = (size.width * scale_x).ceil().max(1.0) as u32;
    let height = (size.height * scale_y).ceil().max(1.0) as u32;
    let rendering = glyph.host().style.misc_inherited_data.image_rendering;
    let bitmap = match glyph.image() {
      // An SVG lays out at the em box, as an `<img>` lays out at its container size.
      #[cfg(feature = "svg")]
      ImageSource::Svg(svg) if glyph.image().is_drawable_at(width, height) => {
        Some(ResolvedBitmapGlyph::stretched(
          svg.rasterize_cached(
            SvgRaster::whole(size, width, height),
            rendering,
            glyph.host(),
            &SvgPixmapRasterizer,
          )?,
          size.width,
          size.height,
        ))
      }
      _ => glyph.bitmap(size, width, height)?,
    };
    let Some(bitmap) = bitmap else {
      return Ok(());
    };

    if let Some(shadow) = self.shadow {
      let blur_radius = shadow.blur_radius * self.canvas.transform.uniform_scale();
      let viewport = self.shadow_viewport(blur_radius);
      let cast =
        self.canvas.transform * Affine::translation(shadow.offset_x, shadow.offset_y) * transform;

      let coverage = bitmap_coverage(
        &bitmap,
        &[],
        cast,
        viewport,
        self.canvas.glyphs(),
        &self.canvas.budget,
      )?;

      if let Some(coverage) = coverage {
        self.draw_blurred_coverage(coverage, blur_radius, shadow.color);
      }
      return Ok(());
    }

    draw_bitmap_glyph(
      self.canvas,
      &bitmap,
      &[],
      self.canvas.transform * transform,
      rendering,
    )
  }
}
