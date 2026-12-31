//! A filter chain requested in strips. Each blur keeps the same pixel grid as the full layer.

use super::{
  BandedBlur, BlurType, CanvasViewport, Color, ColorFilters, Error, Filter, FilterImage, LayerBlur,
  MapDirection, PixelBudget, Pixmap, Placement, Point, ResolvedStyle, Result, SceneBounds,
  ShadowMask, Size, SizedShadow, apply_color_filters, area, blur_frame, checked_area,
  find_nonzero_bounds, is_color_filter, mem, mul_div_255, padding_of, sampled_bounds, wanted_after,
};
#[cfg(feature = "svg")]
use crate::svg::apply_reference;
use takumi_core::blur::{blur_pixels, blur_region};

/// The last blur held at reduced resolution and the operations still to run on each band.
pub(crate) struct LayerFilters {
  input: CanvasViewport,
  reduced: Option<LayerBlur>,
  colors: ColorFilters,
  steps: Vec<Step>,
  zoom: f32,
  scale: Point<f32>,
}

pub(super) enum Input<'a> {
  Image {
    image: &'a mut Option<FilterImage>,
    budget: &'a PixelBudget,
    exact_output: bool,
  },
  Bands {
    rows: u32,
    paint: &'a mut dyn FnMut(Placement) -> Result<FilterImage>,
  },
}

struct Step {
  filter: Filter,
  frame: CanvasViewport,
  sigma: Point<f32>,
  output: CanvasViewport,
  shadow: Option<Shadow>,
  colors: ColorFilters,
}

struct Shadow {
  offset: Point<i64>,
  color: Color,
  reduced: Option<BandedBlur<1>>,
}

fn shifted(bounds: SceneBounds, offset: Point<i64>) -> SceneBounds {
  let shift =
    |v: i32, d: i64| (i64::from(v) - d).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
  SceneBounds {
    left: shift(bounds.left, offset.x),
    right: shift(bounds.right, offset.x),
    top: shift(bounds.top, offset.y),
    bottom: shift(bounds.bottom, offset.y),
  }
}

fn alpha(image: &FilterImage, color: Color) -> Vec<[u8; 1]> {
  image
    .pixmap
    .as_ref()
    .pixels()
    .iter()
    .map(|pixel| [mul_div_255(color.0[3], pixel[3])])
    .collect()
}

impl FilterImage {
  fn ink(&self) -> Option<SceneBounds> {
    let at = find_nonzero_bounds(
      self.pixmap.as_ref().pixels(),
      self.pixmap.width(),
      self.pixmap.height(),
      |p| p[3],
    )?;
    Some(CanvasViewport::from(at.translate(self.origin.x, self.origin.y)).bounds())
  }
}

impl Step {
  fn apply(&self, image: Option<FilterImage>, output: Placement) -> Option<FilterImage> {
    let size = Size::new(output.width, output.height);
    let origin = Point::new(output.left, output.top);
    let Some(shadow) = &self.shadow else {
      return image?.blurred(self.frame, CanvasViewport::from(output), self.sigma);
    };
    let bounds = CanvasViewport::from(output).bounds();
    let mask = if let Some(region) = self.frame.clamp_bounds(shifted(bounds, shadow.offset)) {
      let local = self.frame.to_local(region);
      let alpha = if let Some(blur) = &shadow.reduced {
        blur.region(local)
      } else {
        let image = image.as_ref()?;
        blur_region(
          &alpha(image, shadow.color),
          self.frame.to_local(image.placement()),
          self.frame.size,
          local,
          self.sigma,
        )
      };
      Some(ShadowMask {
        alpha,
        left: i64::from(region.left) + shadow.offset.x - i64::from(output.left),
        top: i64::from(region.top) + shadow.offset.y - i64::from(output.top),
        width: region.width,
        height: region.height,
      })
    } else {
      None
    };
    let mut target = match image {
      Some(image) => image.reframed(bounds)?,
      None => FilterImage {
        pixmap: Pixmap::new(size)?,
        origin,
      },
    };
    if let Some(mask) = mask {
      mask.composite_under(&mut target.pixmap.as_mut(), (0, 0), shadow.color);
    }
    Some(target)
  }
}

fn filter_sigma(radius: f32, scale: Point<f32>) -> Point<f32> {
  scale.map(|axis| BlurType::Filter.to_sigma(axis * radius))
}

impl LayerFilters {
  /// Bands share the cost of filtering the layer once.
  pub(crate) fn pixels(
    size: Size<u32>,
    filters: &[Filter],
    context: &ResolvedStyle,
    scale: Point<f32>,
  ) -> u64 {
    let mut pixels = area(size) * filters.len() as u64;
    for filter in filters {
      let radius = match filter {
        Filter::Blur(radius) => radius.used_px(context.zoom(), 1.0),
        Filter::DropShadow(shadow) => SizedShadow::from_text_shadow(shadow, context).blur_radius,
        _ => continue,
      };
      pixels += blur_pixels(size, filter_sigma(radius, scale));
    }
    pixels
  }

  pub(crate) fn reduces(filters: &[Filter], zoom: f32, scale: Point<f32>, rows: u32) -> bool {
    filters.iter().any(|filter| {
      let Filter::Blur(radius) = filter else {
        return false;
      };
      Self::keep(filter_sigma(radius.used_px(zoom, 1.0), scale), rows)
    })
  }

  fn keep(sigma: Point<f32>, rows: u32) -> bool {
    // Keep the reduced plane when the two margins together exceed half a band.
    4.0 * BlurType::Filter.extent(sigma.y) > rows as f32
  }

  pub(crate) fn output(&self) -> CanvasViewport {
    self.steps.last().map_or(self.input, |step| step.output)
  }

  /// Runs only the part of each step that contributes to the requested pixels.
  pub(crate) fn read(
    &self,
    wanted: SceneBounds,
    paint: &mut impl FnMut(Placement) -> Result<FilterImage>,
  ) -> Result<Option<FilterImage>> {
    let mut read = Some(wanted);
    let mut outputs = Vec::with_capacity(self.steps.len());
    for step in self.steps.iter().rev() {
      let output = read.and_then(|bounds| step.output.clamp_bounds(bounds));
      outputs.push(output);
      read = output.map(|output| {
        let bounds = CanvasViewport::from(output).bounds();
        if step.shadow.as_ref().is_some_and(|s| s.reduced.is_some()) {
          // Only the foreground is left to read once the shadow's alpha is reduced.
          bounds
        } else {
          step.filter.map_bounds_at(
            bounds,
            self.zoom,
            self.scale,
            self.input.bounds(),
            MapDirection::Reverse,
          )
        }
      });
    }

    let mut image = match read.and_then(|bounds| self.input.clamp_bounds(bounds)) {
      None => None,
      Some(band) => match &self.reduced {
        Some(blur) => blur.region(band),
        None => Some(paint(band)?),
      },
    };
    if let Some(image) = &mut image {
      apply_color_filters(&mut image.pixmap.as_mut(), &self.colors);
    }
    for (step, output) in self.steps.iter().zip(outputs.into_iter().rev()) {
      image = output.and_then(|output| step.apply(image, output));
      if let Some(image) = &mut image {
        apply_color_filters(&mut image.pixmap.as_mut(), &step.colors);
      }
    }
    Ok(image)
  }

  /// A shadow's grid starts at the first nontransparent column and row across all bands.
  fn ink(
    &self,
    rows: u32,
    paint: &mut impl FnMut(Placement) -> Result<FilterImage>,
  ) -> Result<Option<SceneBounds>> {
    let source = self.output();
    let rows = rows.max(1);
    let mut ink: Option<SceneBounds> = None;
    for start in (0..source.size.height).step_by(rows as usize) {
      let mut bounds = source.bounds();
      bounds.top = bounds.top.saturating_add_unsigned(start);
      bounds.bottom = bounds.bottom.min(bounds.top.saturating_add_unsigned(rows));
      if let Some(image) = self.read(bounds, paint)?
        && let Some(part) = image.ink()
      {
        ink = Some(ink.map_or(part, |ink| ink.union(part)));
      }
    }
    Ok(ink)
  }

  pub(crate) fn new(
    filters: &[Filter],
    context: &ResolvedStyle,
    scale: Point<f32>,
    source: Placement,
    visible: SceneBounds,
    rows: u32,
    paint: &mut impl FnMut(Placement) -> Result<FilterImage>,
  ) -> Result<Option<Self>> {
    Self::run(
      filters,
      context,
      scale,
      source,
      visible,
      CanvasViewport::from(source).bounds(),
      Input::Bands { rows, paint },
    )
  }

  /// An image is the whole layer, updated in place. Bands supply a painter for
  /// requested rows. Keep their reduced planes and record the remaining steps for read().
  pub(super) fn run(
    filters: &[Filter],
    context: &ResolvedStyle,
    scale: Point<f32>,
    source: Placement,
    visible: SceneBounds,
    reference_box: SceneBounds,
    input: Input<'_>,
  ) -> Result<Option<Self>> {
    let (resident, budget, exact_output, rows, mut read) = match input {
      Input::Image {
        image,
        budget,
        exact_output,
      } => (image, budget, exact_output, u32::MAX, None),
      Input::Bands { rows, paint } => {
        (&mut None, &PixelBudget::default(), false, rows, Some(paint))
      }
    };
    let paint = &mut |band| read.as_mut().ok_or(Error::InvalidViewport)?(band);
    let scale = scale.map(|axis| if axis.is_finite() { axis } else { 0.0 });
    let zoom = context.zoom();
    let mut chain = Self {
      input: CanvasViewport::from(source),
      reduced: None,
      colors: ColorFilters::default(),
      steps: Vec::new(),
      zoom,
      scale,
    };
    let reference = reference_box;
    let wanted = wanted_after(filters, visible, zoom, scale, reference);
    for (index, (filter, wanted)) in filters.iter().zip(wanted).enumerate() {
      let source = if let Some(image) = resident.as_mut() {
        budget.spend(area(image.pixmap.size()))?;
        CanvasViewport::from(image.placement())
      } else {
        chain.output()
      };
      let colors = chain
        .steps
        .last_mut()
        .map_or(&mut chain.colors, |step| &mut step.colors);
      if colors.push_filter(filter) || matches!(filter, Filter::Url(_)) {
        continue;
      }
      if let Some(image) = resident.as_mut() {
        apply_color_filters(&mut image.pixmap.as_mut(), &mem::take(colors));
      }

      let (frame, sigma, output, shadow) = match filter {
        Filter::Blur(radius) => {
          let sigma = filter_sigma(radius.used_px(zoom, 1.0), scale);
          let Some(frame) = blur_frame(filter, source.bounds(), wanted, zoom, scale, reference)
          else {
            return Ok(None);
          };
          let frame = CanvasViewport::from(frame);
          let trailing_spatial = filters[index + 1..]
            .iter()
            .any(|next| !is_color_filter(next) && !matches!(next, Filter::Url(_)));
          let clamp_to = (!trailing_spatial).then(|| {
            if exact_output {
              wanted
            } else {
              sampled_bounds(wanted)
            }
          });
          let Some(output) = LayerBlur::output(frame, wanted, sigma, clamp_to) else {
            return Ok(None);
          };
          if let Some(image) = resident.take() {
            budget.spend(blur_pixels(frame.size, sigma))?;
            let Some(next) = image.blurred(frame, output, sigma) else {
              return Ok(None);
            };
            *resident = Some(next);
            continue;
          }
          if Self::keep(sigma, rows)
            && let Some(mut blur) = LayerBlur::new(frame, source.placement(), output, sigma, rows)
          {
            for (index, band) in blur.bands().into_iter().enumerate() {
              if band.height > 0
                && let Some(image) = chain.read(CanvasViewport::from(band).bounds(), paint)?
              {
                blur.read(index, &image);
              }
            }
            chain = Self {
              input: output,
              reduced: Some(blur),
              colors: ColorFilters::default(),
              steps: Vec::new(),
              zoom,
              scale,
            };
            continue;
          }
          (frame, sigma, output, None)
        }
        Filter::DropShadow(shadow) => {
          let shadow = SizedShadow::from_text_shadow(shadow, context);
          let color = shadow.color;
          if color.0[3] == 0 {
            continue;
          }
          let sigma = filter_sigma(shadow.blur_radius, scale);
          // Keep offsets beyond the coordinate range outside the image.
          let offset = |v: f32| (v.floor() as i64).clamp(-(1 << 40), 1 << 40);
          let offset = Point::new(
            offset(shadow.offset_x * scale.x),
            offset(shadow.offset_y * scale.y),
          );
          let ink = if let Some(image) = resident.as_ref() {
            image.ink()
          } else {
            chain.ink(rows, paint)?
          };
          let Some(ink) = ink else {
            continue;
          };
          let pad = sigma.map(|s| padding_of(BlurType::Filter.extent(s)));
          let bounds = SceneBounds {
            left: ink.left.saturating_sub(pad.x),
            top: ink.top.saturating_sub(pad.y),
            right: ink.right.saturating_add(pad.x),
            bottom: ink.bottom.saturating_add(pad.y),
          };
          let Some(frame) = CanvasViewport::covering(bounds) else {
            continue;
          };
          if checked_area(frame.size.width, frame.size.height, 1).is_none() {
            continue;
          }
          let written = source.bounds().union(shifted(bounds, offset.map(|v| -v)));
          let Some(output) = CanvasViewport::covering(wanted).and_then(|v| v.clamp_bounds(written))
          else {
            return Ok(None);
          };
          if resident.is_some() {
            budget.spend(blur_pixels(frame.size, sigma))?;
          }
          let mut reduced = None;
          if Self::keep(sigma, rows)
            && let Some(region) = frame.clamp_bounds(shifted(wanted, offset))
            && let Some(mut blur) = BandedBlur::new(
              sigma,
              frame.size,
              frame.to_local(source.placement()),
              frame.to_local(region),
              rows,
            )
          {
            for (index, band) in blur.bands().into_iter().enumerate() {
              let band = band.translate(frame.origin.x, frame.origin.y);
              if band.height > 0
                && let Some(image) = chain.read(CanvasViewport::from(band).bounds(), paint)?
              {
                blur.read(
                  index,
                  &alpha(&image, color),
                  frame.to_local(image.placement()),
                );
              }
            }
            reduced = Some(blur);
          }
          (
            frame,
            sigma,
            CanvasViewport::from(output),
            Some(Shadow {
              offset,
              color,
              reduced,
            }),
          )
        }
        #[cfg(feature = "svg")]
        Filter::Reference(reference) => {
          let Some(image) = resident.take() else {
            return Ok(None);
          };
          let Some(image) =
            apply_reference(image, reference, context, reference_box, wanted, budget)?
          else {
            return Ok(None);
          };
          *resident = Some(image);
          continue;
        }

        _ => continue,
      };
      let step = Step {
        filter: filter.clone(),
        frame,
        sigma,
        output,
        shadow,
        colors: ColorFilters::default(),
      };
      if let Some(image) = resident.take() {
        let Some(next) = step.apply(Some(image), output.placement()) else {
          return Ok(None);
        };
        budget.spend(area(next.pixmap.size()))?;
        *resident = Some(next);
      } else {
        chain.steps.push(step);
      }
    }
    if let Some(image) = resident.as_mut() {
      apply_color_filters(&mut image.pixmap.as_mut(), &chain.colors);
    }
    Ok(Some(chain))
  }
}
