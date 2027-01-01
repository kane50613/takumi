// Copyright 2018 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Running the primitives of a filter on a layer. The structure is resvg's `filter/mod.rs`, with
//! Blink's `FilterEffect` in `filter_effect.cc` as the model for what each primitive reads.

use std::{collections::HashMap, f32::consts::SQRT_2, ops::Range, rc::Rc, sync::Arc};

use crate::{
  CanvasViewport, Error, FilterImage,
  blend::unorm_to_byte,
  color_filter::{ColorFilter, ColorFilters, convert_color},
  context::ResolvedStyle,
  fit_to_max_texture_size,
  int_rect::IntRect,
  pixmap::{Pixmap, PixmapRef},
};

use super::{
  ColorSpace, CompositeOperator, DropShadow, Input, Kind, LightSource, Primitive, SpotLight,
  SvgFilter, composite, convolve_matrix, displacement_map,
  lighting::{Lighting, Material},
  morphology, turbulence,
};
use takumi_core::{
  blur::{MIN_SIGMA, blur_alpha_axes, blur_pixels, blur_rgba_axes, image_filter_sigma},
  geometry::{Point, Rect, Size},
  math::approx_eq,
  resources::{
    image::{ImageError, MAX_RASTER_PIXELS, within_raster_pixel_budget},
    image_buffer::premultiply_pixel,
  },
  scene::SceneBounds,
  style::{Affine, BlendMode, Color, FilterReference, math::mul_div_255},
};

use crate::{
  canvas::{PaintSource, alpha_mask},
  pixel_budget::{PixelBudget, area},
  svg::drawing::{LayerRoom, draw as draw_svg},
};

/// A primitive's pixels over the filter region, with `filters` deferred as Skia's `FilterResult`
/// defers them.
#[derive(Clone)]
struct Image {
  pixmap: Rc<Pixmap>,
  /// The part of the filter region with data, in the layer's pixels. The rest is transparent.
  region: IntRect,
  /// The space of the colors after `filters`.
  color_space: ColorSpace,
  filters: ColorFilters,
}

impl Image {
  fn new(pixmap: Pixmap, color_space: ColorSpace) -> Self {
    Self {
      region: IntRect::from_size(0, 0, pixmap.width(), pixmap.height()),
      pixmap: Rc::new(pixmap),
      color_space,
      filters: ColorFilters::default(),
    }
  }

  /// The image with `filter` deferred after its other filters.
  fn with_filter(mut self, filter: ColorFilter) -> Self {
    self.filters.push(filter);
    self
  }

  /// The image with its colors to be converted to `color_space`, deferred.
  fn in_color_space(self, color_space: ColorSpace) -> Self {
    if color_space == self.color_space {
      return self;
    }

    Self {
      color_space,
      ..self.with_filter(ColorFilter::Space(color_space))
    }
  }

  /// The pixels in `color_space`, with every filter run.
  fn into_color_space(self, color_space: ColorSpace) -> Self {
    self.in_color_space(color_space).resolved()
  }

  /// The image with its filters run over every pixel.
  fn resolved(self) -> Self {
    let whole = whole(self.pixmap.size());

    self.resolved_within(whole)
  }

  /// The image with its filters run over the pixels of `window`, leaving the rest as they were.
  fn resolved_within(mut self, window: Rect<usize>) -> Self {
    let filters = std::mem::take(&mut self.filters);

    if !filters.is_empty() {
      let mut pixmap = Rc::unwrap_or_clone(self.pixmap);

      let width = pixmap.width() as usize;
      if window.left == 0 && window.right == width {
        filters.apply(&mut pixmap.pixels_mut()[window.top * width..window.bottom * width]);
      } else {
        for line in rows_within(&mut pixmap, window) {
          filters.apply(line);
        }
      }
      self.pixmap = Rc::new(pixmap);
    }
    self
  }

  fn view(&self) -> PixmapRef<'_> {
    Pixmap::as_ref(&self.pixmap)
  }

  /// The image with its colors black, as `SourceAlpha` is.
  fn alpha(&self) -> Self {
    let mut pixmap = (*self.pixmap).clone();

    for pixel in pixmap.pixels_mut() {
      pixel[..3].fill(0);
    }

    Self {
      pixmap: Rc::new(pixmap),
      ..self.clone()
    }
  }

  /// The pixels with every filter run, copied only when another result still reads them.
  fn take(self) -> Pixmap {
    Rc::unwrap_or_clone(self.resolved().pixmap)
  }
}

const GRAPHIC: usize = 0;
const ALPHA: usize = 1;
const FIRST_RESULT: usize = 2;

#[derive(Clone, Default)]
struct Slot {
  readers: usize,
  image: Option<Image>,
}

/// What running a filter keeps between its primitives.
struct Run<'a> {
  transform: Affine,
  /// The layer's size, which every input and result has. A primitive reads its inputs past the
  /// filter region, as Blink leaves `SourceGraphic` uncropped, and crops what it writes.
  size: Size<u32>,
  /// The whole filter region in the pixels of the layer.
  filter_bounds: IntRect,
  slots: Vec<Slot>,
  live_bytes: u64,
  room: LayerRoom<'a>,
}

/// Applies the filter to a layer, which `transform` maps the user space of the filter onto. A
/// filter that cannot run clears the layer, and one past the budget fails the whole render.
pub(crate) fn apply(filter: &SvgFilter, transform: Affine, layer: &mut Pixmap, room: LayerRoom) {
  if room.spend(area(layer.size())).is_none() {
    return;
  }

  let Some(blank) = Pixmap::new(layer.size()) else {
    return;
  };
  let source = std::mem::replace(layer, blank);

  if let Some(image) = run(filter, transform, source, room) {
    *layer = image.take();
  }
}

/// The output of the primitives on the layer, in sRGB.
fn run(filter: &SvgFilter, transform: Affine, source: Pixmap, room: LayerRoom) -> Option<Image> {
  let size = source.size();
  let filter_bounds = filter
    .region
    .transformed(transform)
    .and_then(pixel_bounds)?;
  let Plan {
    inputs,
    slots,
    output,
  } = plan(&filter.primitives)?;
  let mut run = Run {
    transform,
    size,
    filter_bounds,
    slots,
    live_bytes: 0,
    room,
  };
  let graphic = Image::new(source, ColorSpace::Srgb);
  if run.slots[ALPHA].readers != 0 {
    run.store(ALPHA, graphic.alpha());
  }
  if run.slots[GRAPHIC].readers != 0 {
    run.store(GRAPHIC, graphic);
  } else {
    drop(graphic);
  }

  for (index, (primitive, inputs)) in filter.primitives.iter().zip(inputs).enumerate() {
    let slot = index + FIRST_RESULT;
    if run.slots[slot].readers == 0 {
      continue;
    }

    let image = run.primitive(primitive, &inputs)?;
    run.store(slot, image);

    if run.live_bytes > MAX_LIVE_BYTES {
      return None;
    }
  }

  Some(run.input(Some(output))?.into_color_space(ColorSpace::Srgb))
}

/// Which results the primitives of a filter read.
struct Plan {
  /// The slots each primitive reads.
  inputs: Vec<Vec<Option<usize>>>,
  /// Each slot's readers.
  slots: Vec<Slot>,
  /// The slot of the filter's output.
  output: usize,
}

/// The plan of `primitives`, none without one.
fn plan(primitives: &[Primitive]) -> Option<Plan> {
  let mut names = HashMap::new();
  // An `feImage` that draws what an earlier one drew reads that result, and is not run.
  let mut images = HashMap::new();
  let mut output = None;
  let inputs: Vec<Vec<Option<usize>>> = primitives
    .iter()
    .enumerate()
    .map(|(index, primitive)| {
      let inputs = primitive
        .kind
        .inputs()
        .into_iter()
        .map(|input| match input {
          Input::SourceGraphic => Some(GRAPHIC),
          Input::SourceAlpha => Some(ALPHA),
          Input::Reference(name) => names.get(name.as_str()).copied(),
        })
        .collect();

      let slot = match &primitive.kind {
        Kind::Image(ops) => {
          let region = primitive.subregion;
          let key = (
            Arc::as_ptr(ops),
            [region.left, region.top, region.right, region.bottom].map(f32::to_bits),
          );

          *images.entry(key).or_insert(index + FIRST_RESULT)
        }
        _ => index + FIRST_RESULT,
      };

      names.insert(primitive.result.as_str(), slot);
      output = Some(slot);
      inputs
    })
    .collect();

  let output = output?;
  let mut slots = vec![Slot::default(); primitives.len() + FIRST_RESULT];
  slots[output].readers = 1;

  for (index, inputs) in inputs.iter().enumerate().rev() {
    if slots[index + FIRST_RESULT].readers != 0 {
      for &input in inputs.iter().flatten() {
        slots[input].readers += 1;
      }
    }
  }

  Some(Plan {
    inputs,
    slots,
    output,
  })
}

/// Resolves an SVG filter in its reference box and paints the requested region of a whole layer.
pub(crate) fn apply_reference(
  image: FilterImage,
  reference: &FilterReference,
  context: &ResolvedStyle,
  reference_box: SceneBounds,
  wanted: SceneBounds,
  budget: &PixelBudget,
) -> crate::Result<Option<FilterImage>> {
  let Some(svg) = reference
    .filter_with_cache(context.resources.cache(), reference_box)
    .map_err(Error::ImageResolveError)?
  else {
    // An invalid filter reference hides the element.
    return Ok(None);
  };
  // The image covers what the filter paints of `wanted` and the source it reads for it.
  let Some(painted) = CanvasViewport::covering(wanted)
    .and_then(|wanted| wanted.clamp_bounds(svg.region_in(reference_box)))
    .map(|painted| CanvasViewport::from(painted).bounds())
  else {
    return Ok(None);
  };
  let read = svg
    .source_bounds_in(painted, reference_box)
    .map_or(painted, |read| read.union(painted));
  let Some(mut image) = image.reframed(fit_to_max_texture_size(painted, read)) else {
    return Ok(None);
  };

  let (width, height) = (image.pixmap.width(), image.pixmap.height());
  let at = (
    reference_box.left - image.origin.x,
    reference_box.top - image.origin.y,
  );

  apply_to_layer(&svg, image.pixmap.data_mut(), width, height, at, budget)?;

  Ok(Some(image))
}

/// Applies the filter to a premultiplied RGBA layer in place, the reference box its user space
/// starts at sitting at `reference` in the layer.
pub(crate) fn apply_to_layer(
  filter: &SvgFilter,
  layer: &mut [u8],
  width: u32,
  height: u32,
  reference: (i32, i32),
  budget: &PixelBudget,
) -> Result<(), ImageError> {
  if !within_raster_pixel_budget(width, height) {
    return Err(ImageError::InvalidPixmapSize);
  }

  let mut pixmap = Pixmap::from_vec(layer.to_vec(), Size::new(width, height))
    .ok_or(ImageError::InvalidPixmapSize)?;

  apply(
    filter,
    Affine::translation(reference.0 as f32, reference.1 as f32),
    &mut pixmap,
    LayerRoom::new(budget, &takumi_core::resources::cache::Cache::for_svg()),
  );
  layer.copy_from_slice(pixmap.data());

  budget.spend(0)
}

/// Most bytes a filter's live results and sources hold at once, takumi's own limit.
const MAX_LIVE_BYTES: u64 = MAX_RASTER_PIXELS * 4;

impl Run<'_> {
  fn store(&mut self, slot: usize, image: Image) {
    self.live_bytes += image.pixmap.data().len() as u64;
    self.slots[slot].image = Some(image);
  }

  /// Runs one primitive over its subregion, cutting its result to the subregion within the filter
  /// region, Blink's `FilterEffect::GetCropRect`. A crop that covers nothing leaves a
  /// transparent result.
  fn primitive(&mut self, primitive: &Primitive, inputs: &[Option<usize>]) -> Option<Image> {
    let subregion = primitive
      .subregion
      .transformed(self.transform)
      .and_then(pixel_bounds)?;
    let crop = subregion.intersection(&self.filter_bounds);
    let work = if crop.is_some() {
      self.work(&primitive.kind, self.window(subregion))
    } else {
      area(self.size)
    };
    self.room.spend(work)?;
    let mut image = match crop {
      Some(crop) => {
        let image = self.apply_kind(primitive, subregion, inputs)?;

        if IntRect::from_size(0, 0, self.size.width, self.size.height) == crop {
          image
        } else {
          let color_space = image.color_space;
          let mut pixmap = image.take();

          clear_outside(&mut pixmap, self.window(crop));
          Image::new(pixmap, color_space)
        }
      }
      None => {
        for &input in inputs {
          self.input(input);
        }
        Image::new(self.blank()?, primitive.color_space)
      }
    };

    image.region = subregion;

    Some(image)
  }

  /// Pointwise filters visit only their window. Blurs read across its edges.
  fn work(&self, kind: &Kind, window: Rect<usize>) -> u64 {
    let layer = area(self.size);
    let pixels = (window.right - window.left) as u64 * (window.bottom - window.top) as u64;
    match kind {
      Kind::ConvolveMatrix(fe) => {
        let cells = u64::from(fe.kernel.columns()) * u64::from(fe.kernel.rows());
        layer.max(pixels * cells)
      }
      Kind::Turbulence(fe) => {
        // Each octave samples four corners, with a gradient for each RGBA channel.
        layer.max(pixels * u64::from(fe.num_octaves) * 4 * 4)
      }
      Kind::GaussianBlur {
        std_dev_x,
        std_dev_y,
        ..
      } => blur_pixels(
        self.size,
        self.scaled(*std_dev_x, *std_dev_y).map(image_filter_sigma),
      ),
      Kind::DropShadow(fe) => blur_pixels(self.size, self.scaled(fe.std_dev_x, fe.std_dev_y)),
      _ => layer * kind.inputs().len().max(1) as u64,
    }
  }

  fn apply_kind(
    &mut self,
    primitive: &Primitive,
    subregion: IntRect,
    inputs: &[Option<usize>],
  ) -> Option<Image> {
    let space = primitive.color_space;
    // The part of the result that the subregion keeps, which is all that pointwise primitives run on.
    let window = self.window(subregion);
    let width = self.size.width as usize;
    let scale = self.transform.row_scales();
    let deferred = matches!(
      primitive.kind,
      Kind::ColorMatrix { .. } | Kind::ComponentTransfer { .. }
    );
    let prepared = if matches!(primitive.kind, Kind::Merge { .. }) {
      Vec::new()
    } else {
      inputs
        .iter()
        .map(|&slot| self.input(slot))
        .collect::<Option<Vec<_>>>()?
    };
    let mut prepared = prepared
      .into_iter()
      .map(|image| if deferred { image } else { image.resolved() });

    let mut next = || prepared.next();
    let pixmap = match &primitive.kind {
      // `FEBlend` in `fe_blend.cc`.
      Kind::Blend { mode, .. } => {
        let top = next()?.into_color_space(space);
        let mut pixmap = next()?.into_color_space(space).take();

        draw(&mut pixmap, top.view(), Point::ZERO, *mode);
        pixmap
      }
      // `FEDropShadow` in `fe_drop_shadow.cc`.
      Kind::DropShadow(shadow) => {
        self.drop_shadow(shadow, next()?.into_color_space(space), space)?
      }
      // `FEFlood` in `fe_flood.cc`.
      Kind::Flood { color, opacity } => {
        let Color([red, green, blue, _]) = *color;
        let mut pixmap = self.blank()?;
        let flood = premultiply_pixel([red, green, blue, unorm_to_byte(*opacity)]);

        for line in rows_within(&mut pixmap, window) {
          line.fill(flood);
        }
        return Some(Image::new(pixmap, ColorSpace::Srgb));
      }
      // `FEGaussianBlur` in `fe_gaussian_blur.cc`, blurred as CSS `blur()` is.
      Kind::GaussianBlur {
        std_dev_x,
        std_dev_y,
        ..
      } => {
        let input = next()?;
        let sigma = self.scaled(*std_dev_x, *std_dev_y);

        if sigma.x.max(sigma.y) <= MIN_SIGMA {
          return Some(input);
        }

        let mut pixmap = input.into_color_space(space).take();

        blur_rgba_axes(
          pixmap.pixels_mut(),
          self.size.width as usize,
          self.size.height as usize,
          sigma,
        );
        pixmap
      }
      // `FEOffset` in `fe_offset.cc`.
      Kind::Offset { dx, dy, .. } => {
        let input = next()?;
        let offset = self.scaled(*dx, *dy);

        if approx_eq(offset.x, 0.0) && approx_eq(offset.y, 0.0) {
          return Some(input);
        }

        let mut pixmap = self.blank()?;

        draw(&mut pixmap, input.view(), offset, BlendMode::Normal);
        return Some(Image::new(pixmap, input.color_space));
      }
      // `FEComposite` in `fe_composite.cc`.
      Kind::Composite { operator, .. } => {
        let top = next()?.into_color_space(space);
        let bottom = next()?.into_color_space(space);

        if let CompositeOperator::Arithmetic { k1, k2, k3, k4 } = *operator {
          let mut pixmap = self.blank()?;

          composite::arithmetic(
            [k1, k2, k3, k4],
            top.pixmap.pixels(),
            bottom.pixmap.pixels(),
            pixmap.pixels_mut(),
          );
          pixmap
        } else {
          let mut pixmap = bottom.take();

          if *operator == CompositeOperator::Over {
            draw(&mut pixmap, top.view(), Point::ZERO, BlendMode::Normal);
          } else {
            composite::porter_duff(*operator, top.pixmap.pixels(), pixmap.pixels_mut());
          }
          pixmap
        }
      }
      // `FEMerge` in `fe_merge.cc` reads each input in order.
      Kind::Merge { .. } => {
        let mut pixmap = self.blank()?;

        for &slot in inputs {
          let input = self.input(slot)?.into_color_space(space);
          draw(&mut pixmap, input.view(), Point::ZERO, BlendMode::Normal);
        }
        pixmap
      }
      Kind::Tile { .. } => return self.tile(next()?),
      // `SVGFEImage` in `core/svg/graphics/filters/svg_fe_image.cc`.
      Kind::Image(ops) => {
        let pixmap = draw_svg(
          ops,
          Affine {
            a: scale.x,
            b: 0.0,
            c: 0.0,
            d: scale.y,
            x: subregion.left as f32,
            y: subregion.top as f32,
          },
          self.blank()?,
          self.room,
        )?;

        return Some(Image::new(pixmap, ColorSpace::Srgb));
      }
      // `FEComponentTransfer` in `fe_component_transfer.cc`.
      Kind::ComponentTransfer { tables, .. } => {
        let filter = ColorFilter::Table(tables.clone());

        return Some(self.color_filter(next()?.in_color_space(space), window, filter));
      }
      // `FEColorMatrix` in `fe_color_matrix.cc`, which CSS filter functions build as well.
      Kind::ColorMatrix { chain, .. } => {
        let filter = ColorFilter::Matrix(chain.clone());

        return Some(self.color_filter(next()?.in_color_space(space), window, filter));
      }
      Kind::ConvolveMatrix(fe) => {
        let input = next()?.into_color_space(space);
        let mut pixmap = self.blank()?;

        convolve_matrix::apply(
          fe,
          input.pixmap.pixels(),
          width,
          window,
          pixmap.pixels_mut(),
        );
        pixmap
      }
      Kind::Morphology {
        operator,
        radius_x,
        radius_y,
        ..
      } => {
        let mut pixmap = next()?.into_color_space(space).take();
        let radius = self.scaled(*radius_x, *radius_y);

        morphology::apply(*operator, radius.x, radius.y, pixmap.pixels_mut(), width);
        pixmap
      }
      Kind::DisplacementMap(fe) => {
        let source = next()?.into_color_space(space);
        let map = next()?.into_color_space(space);
        let mut pixmap = self.blank()?;

        displacement_map::apply(
          fe,
          [scale.x, scale.y],
          width,
          window,
          source.pixmap.pixels(),
          map.pixmap.pixels(),
          pixmap.pixels_mut(),
        );
        pixmap
      }
      Kind::Turbulence(fe) => {
        let mut pixmap = self.blank()?;
        let canvas = turbulence::Canvas {
          offset: (self.transform.x, self.transform.y),
          scale: (scale.x, scale.y),
        };
        let tile = primitive.subregion;

        if !approx_eq(scale.x, 0.0) && !approx_eq(scale.y, 0.0) {
          turbulence::apply(
            fe,
            &canvas,
            (tile.width(), tile.height()),
            pixmap.pixels_mut(),
            width,
            window,
          );
        }
        pixmap
      }
      Kind::DiffuseLighting(fe) => {
        let (light, depth) = self.light_source(fe.light_source);
        let lighting = Lighting::new(
          Material::Diffuse,
          light,
          convert_color(space, fe.lighting_color),
          fe.diffuse_constant,
          fe.surface_scale * depth,
        );

        self.light(&lighting, &next()?, subregion)?
      }
      Kind::SpecularLighting(fe) => {
        let (light, depth) = self.light_source(fe.light_source);
        let lighting = Lighting::new(
          Material::Specular {
            shininess: fe.specular_exponent,
          },
          light,
          convert_color(space, fe.lighting_color),
          fe.specular_constant,
          fe.surface_scale * depth,
        );

        self.light(&lighting, &next()?, subregion)?
      }
    };

    Some(Image::new(pixmap, space))
  }

  fn input(&mut self, index: Option<usize>) -> Option<Image> {
    let slot = &mut self.slots[index?];
    slot.readers -= 1;
    if slot.readers == 0 {
      let image = slot.image.take()?;
      self.live_bytes -= image.pixmap.data().len() as u64;
      Some(image)
    } else {
      slot.image.clone()
    }
  }

  /// A pointwise primitive, deferred on `input` when its `window` covers the layer.
  fn color_filter(&self, input: Image, window: Rect<usize>, filter: ColorFilter) -> Image {
    let input = if input.filters.is_full() {
      input.resolved()
    } else {
      input
    };
    let image = input.with_filter(filter);

    if window == whole(self.size) {
      image
    } else {
      image.resolved_within(window)
    }
  }

  /// The pixels of the layer that `subregion` covers.
  fn window(&self, subregion: IntRect) -> Rect<usize> {
    let column = |x: i32| x.clamp(0, self.size.width as i32) as usize;
    let row = |y: i32| y.clamp(0, self.size.height as i32) as usize;

    Rect {
      left: column(subregion.left),
      right: column(subregion.right),
      top: row(subregion.top),
      bottom: row(subregion.bottom),
    }
  }

  /// A transparent pixmap as large as the layer.
  fn blank(&self) -> Option<Pixmap> {
    Pixmap::new(self.size)
  }

  /// The lengths along the axes of the filter's user space as lengths of the layer.
  fn scaled(&self, x: f32, y: f32) -> Point<f32> {
    let Point { x: sx, y: sy } = self.transform.row_scales();

    Point {
      x: x * sx,
      y: y * sy,
    }
  }

  /// `input`, already in `space`, over its shadow.
  fn drop_shadow(&self, shadow: &DropShadow, input: Image, space: ColorSpace) -> Option<Pixmap> {
    let mut alpha = alpha_mask(input.pixmap.data());

    blur_alpha_axes(
      &mut alpha,
      self.size.width as usize,
      self.size.height as usize,
      self.scaled(shadow.std_dev_x, shadow.std_dev_y),
    );

    let mut silhouette = self.blank()?;
    let Color([red, green, blue, _]) = shadow.color;
    let opacity = unorm_to_byte(shadow.opacity);

    for (pixel, coverage) in silhouette.pixels_mut().iter_mut().zip(alpha) {
      *pixel = premultiply_pixel([red, green, blue, mul_div_255(coverage, opacity)]);
    }

    // The shadow color is defined in sRGB, so only a linearRGB interpolation space needs a
    // conversion.
    let silhouette = Image::new(silhouette, ColorSpace::Srgb).into_color_space(space);
    let mut pixmap = self.blank()?;

    draw(
      &mut pixmap,
      silhouette.view(),
      self.scaled(shadow.dx, shadow.dy),
      BlendMode::Normal,
    );
    draw(&mut pixmap, input.view(), Point::ZERO, BlendMode::Normal);
    Some(pixmap)
  }

  /// Blink's `FETile` in `fe_tile.cc`, as Skia's `SkImageFilters::Tile` crops the input to its
  /// subregion and repeats it from the subregion's origin, transparent where it reads past the
  /// filter region. The layer holds the tile, which `SvgFilter::source_bounds` reads whole, so
  /// only a layer the max texture size cuts reads past it, and takes the nearest pixel there.
  fn tile(&self, input: Image) -> Option<Image> {
    let IntRect {
      left,
      top,
      right,
      bottom,
    } = input.region;
    let filter = self.filter_bounds;
    let mut pixmap = self.blank()?;
    let [width, height] = [self.size.width, self.size.height].map(|side| side as usize);
    // Where a tile starting at `start` and `length` long repeats the pixel at `position` from.
    let repeated = |position: usize, start: i32, end: i32, size: usize, bounds: Range<i32>| {
      let start = i64::from(start);
      let source = start + (position as i64 - start).rem_euclid(i64::from(end) - start);

      (i64::from(bounds.start)..i64::from(bounds.end))
        .contains(&source)
        .then(|| source.clamp(0, size as i64 - 1) as usize)
    };

    if left < right && top < bottom {
      let source = input.pixmap.pixels();
      let columns: Vec<_> = (0..width)
        .map(|x| repeated(x, left, right, width, filter.left..filter.right))
        .collect();

      for (y, line) in pixmap.pixels_mut().chunks_exact_mut(width).enumerate() {
        let Some(row) = repeated(y, top, bottom, height, filter.top..filter.bottom) else {
          continue;
        };

        for (pixel, column) in line.iter_mut().zip(&columns) {
          if let Some(column) = column {
            *pixel = source[row * width + column];
          }
        }
      }
    }

    Some(Image::new(pixmap, input.color_space))
  }

  /// Lights `input`, clamping its samples to the edges Skia's `SkLightingImageFilter` picks: the
  /// window's edge where the input ends there, and one pixel past the window elsewhere.
  fn light(&self, lighting: &Lighting, input: &Image, output: IntRect) -> Option<Pixmap> {
    let mut pixmap = self.blank()?;
    let edge = |input: i32, output: i32, outset: i32| {
      (if input == output {
        output
      } else {
        output + outset
      }) as isize
    };
    let edges = Rect {
      left: edge(input.region.left, output.left, -1),
      right: edge(input.region.right, output.right, 1),
      top: edge(input.region.top, output.top, -1),
      bottom: edge(input.region.bottom, output.bottom, 1),
    };

    lighting.apply(
      input.pixmap.pixels(),
      self.size.width as usize,
      self.window(output),
      edges,
      pixmap.pixels_mut(),
    );
    Some(pixmap)
  }

  /// The light source in the pixels of the layer, and how far a unit of depth reaches there.
  fn light_source(&self, source: LightSource) -> (LightSource, f32) {
    let to_layer = |x: f32, y: f32| self.transform.transform_point(x, y);
    let scale = self.transform.row_scales();
    let depth = scale.x.hypot(scale.y) / SQRT_2;
    let light = match source {
      LightSource::Distant { .. } => source,
      LightSource::Point { x, y, z } => {
        let (x, y) = to_layer(x, y);

        LightSource::Point { x, y, z: z * depth }
      }
      LightSource::Spot(light) => {
        let (x, y) = to_layer(light.x, light.y);
        let (points_at_x, points_at_y) = to_layer(light.points_at_x, light.points_at_y);

        LightSource::Spot(SpotLight {
          x,
          y,
          z: light.z * depth,
          points_at_x,
          points_at_y,
          points_at_z: light.points_at_z * depth,
          ..light
        })
      }
    };

    (light, depth)
  }
}

/// Draws `source` onto `target` in `mode`, moved by the whole pixels of `offset`.
#[inline(never)]
fn draw(target: &mut Pixmap, source: PixmapRef, offset: Point<f32>, mode: BlendMode) {
  PaintSource::Pixmap(source).blit(
    &mut target.as_mut(),
    offset.map(|offset| offset as i32),
    mode,
    None,
    None,
  );
}

/// The window over all of a pixmap of `size`.
fn whole(size: Size<u32>) -> Rect<usize> {
  Rect {
    left: 0,
    right: size.width as usize,
    top: 0,
    bottom: size.height as usize,
  }
}

/// The part of each row of `pixmap` inside `window`.
fn rows_within(pixmap: &mut Pixmap, window: Rect<usize>) -> impl Iterator<Item = &mut [[u8; 4]]> {
  let width = pixmap.width() as usize;

  pixmap.pixels_mut()[window.top * width..window.bottom * width]
    .chunks_exact_mut(width)
    .map(move |line| &mut line[window.left..window.right])
}

/// Clears the pixels outside `keep`.
fn clear_outside(pixmap: &mut Pixmap, keep: Rect<usize>) {
  let width = pixmap.width() as usize;
  let pixels = pixmap.pixels_mut();

  pixels[..keep.top * width].fill([0; 4]);
  pixels[keep.bottom * width..].fill([0; 4]);
  for line in pixels[keep.top * width..keep.bottom * width].chunks_exact_mut(width) {
    line[..keep.left].fill([0; 4]);
    line[keep.right..].fill([0; 4]);
  }
}

/// `kRoundEpsilon` in `SkImageFilterTypes.cpp`: how far past a pixel edge a crop must reach to
/// cover the next pixel, so float error in a near-integer edge does not add a row.
const ROUND_EPSILON: f32 = 1e-3;

/// The pixels `bounds` covers, none unless it has area, rounded out as Skia's crop image filter
/// rounds a decal crop rect (`RoundOut` in `SkImageFilterTypes.cpp`). Edges past `i32` saturate, so
/// a huge region still meets the layer it covers.
fn pixel_bounds(bounds: Rect<f32>) -> Option<IntRect> {
  (bounds.left < bounds.right && bounds.top < bounds.bottom).then(|| IntRect {
    left: (bounds.left + ROUND_EPSILON).floor() as i32,
    top: (bounds.top + ROUND_EPSILON).floor() as i32,
    right: (bounds.right - ROUND_EPSILON).ceil() as i32,
    bottom: (bounds.bottom - ROUND_EPSILON).ceil() as i32,
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn only_the_latest_matching_result_is_drawn() {
    let size = Size::new(1, 1);
    let region = Rect::from_xywh(0.0, 0.0, 1.0, 1.0).unwrap();
    let flood = |color| Primitive {
      subregion: region,
      color_space: ColorSpace::Srgb,
      result: String::from("flood"),
      kind: Kind::Flood {
        color: Color(color),
        opacity: 1.0,
      },
    };
    let merge = Primitive {
      subregion: region,
      color_space: ColorSpace::Srgb,
      result: String::from("output"),
      kind: Kind::Merge {
        inputs: vec![Input::Reference(String::from("flood")); 2],
      },
    };
    let filter = SvgFilter {
      region,
      primitives: vec![flood([0, 0, 255, 255]), flood([255, 0, 0, 255]), merge],
    };
    let budget = PixelBudget::new(3);
    let output = run(
      &filter,
      Affine::IDENTITY,
      Pixmap::new(size).unwrap(),
      LayerRoom::new(&budget, &takumi_core::resources::cache::Cache::for_svg()),
    )
    .unwrap();

    assert_eq!(output.pixmap.pixels(), &[[255, 0, 0, 255]]);
  }

  #[test]
  fn a_region_past_the_i32_range_keeps_the_pixels_it_covers() {
    let bounds = pixel_bounds(Rect::from_ltrb(-100.0, 0.0, 3e9, 16.0).unwrap()).unwrap();

    assert_eq!(
      bounds.intersection(&IntRect::from_size(0, 0, 16, 16)),
      Some(IntRect::from_size(0, 0, 16, 16))
    );
  }

  #[test]
  fn a_near_integer_edge_rounds_to_that_integer() {
    assert_eq!(
      pixel_bounds(Rect::from_ltrb(0.5, -0.0005, 16.0005, 16.0).unwrap()),
      Some(IntRect::from_size(0, 0, 16, 16))
    );
    assert_eq!(
      pixel_bounds(Rect::from_ltrb(0.75, 1.75, 1.75, 2.75).unwrap()),
      Some(IntRect::from_size(0, 1, 2, 2))
    );
  }
}
