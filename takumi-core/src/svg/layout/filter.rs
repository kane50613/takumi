//! An element's `filter` resolved to user space, after Blink's `SVGFilterBuilder`.

use std::{collections::HashSet, sync::Arc};

use super::{
  Scope, Styled, SvgLayout,
  object::{Container, Units},
  painter::SvgPainter,
  view_box::PreserveAspectRatio,
};
use crate::{
  filter::{ColorMatrix, ColorMatrixChain, TransferFunction},
  geometry::{Rect, Size},
  resources::image::SvgOp,
  style::{Angle, BlendMode, Color, ColorInterpolation, Filter, FromCssStr, Length},
  svg::{
    element::SvgElementKind,
    filter::{
      ColorChannel, ColorSpace, CompositeOperator, ConvolveMatrix, DiffuseLighting,
      DisplacementMap, DropShadow, EdgeMode, Input, Kernel, Kind, LightSource, MorphologyOperator,
      Primitive, SpecularLighting, SpotLight, SvgFilter, Turbulence,
    },
    length::{LengthAxis, SvgLengthContext},
  },
};

/// Most cells a convolution kernel has, Skia's `kLargeKernelSize`. A larger one makes no Skia
/// filter, which passes the source graphic on.
const MAX_KERNEL_CELLS: u32 = 256;

/// Most octaves of noise a turbulence runs, Blink's cap in `FETurbulence::CreateImageFilter`.
const MAX_OCTAVES: f32 = 9.0;

impl SvgLayout<'_> {
  /// The filter the element `id` names, for content of `width` by `height` at the origin.
  pub(in crate::svg) fn filter_by_id(
    mut self,
    id: &str,
    width: f32,
    height: f32,
    draw_images: bool,
  ) -> Option<Arc<SvgFilter>> {
    self.draw_filter_images = draw_images;
    let link = *self.document.last_ids.get(id)?;
    let bounds = Rect::positive_from_xywh(0.0, 0.0, width, height)?;

    self.filter_element(link, &Scope::root(bounds), Some(bounds))
  }

  /// The filters an element draws through, none when one of them names no filter and nothing else
  /// is left, which hides the element.
  pub(super) fn convert_filters(
    &mut self,
    styled: &Styled,
    scope: &Scope,
    bounding_box: Option<Rect<f32>>,
  ) -> Option<Vec<Arc<SvgFilter>>> {
    let mut filters = Vec::new();
    let mut names_nothing = false;
    // Consecutive color functions fold into one pass.
    let mut colors = ColorMatrixChain::default();

    for filter in &styled.style().misc1_data.filter {
      if let Some(matrix) = ColorMatrix::from_filter(filter) {
        colors.push(matrix);
        continue;
      }

      if !colors.0.is_empty() {
        let chain = std::mem::take(&mut colors);

        filters.extend(self.function_filter(
          Kind::ColorMatrix {
            input: Input::SourceGraphic,
            chain,
          },
          bounding_box,
        ));
      }

      match filter {
        Filter::Url(resource) => {
          let link = self.reference(resource);

          // An element that a filter of its own lays out with `feImage` goes unfiltered by it.
          if link.is_some_and(|link| self.draws_element_in_image(link, styled.index)) {
            continue;
          }

          let element = link.and_then(|link| self.filter_element(link, scope, bounding_box));

          match element {
            Some(element) => filters.push(element),
            None => names_nothing = true,
          }
        }
        Filter::Reference(_) => {}
        function => {
          let kind = self.function_kind(function, styled, scope);

          filters.extend(kind.and_then(|kind| self.function_filter(kind, bounding_box)));
        }
      }
    }

    if !colors.0.is_empty() {
      filters.extend(self.function_filter(
        Kind::ColorMatrix {
          input: Input::SourceGraphic,
          chain: colors,
        },
        bounding_box,
      ));
    }

    (!filters.is_empty() || !names_nothing).then_some(filters)
  }

  /// Whether a primitive of the filter at `filter` is an `feImage` that draws `element`.
  fn draws_element_in_image(&self, filter: usize, element: usize) -> bool {
    self
      .document
      .element_children(filter)
      .into_iter()
      .any(|child| {
        self.styles.node(child).tag_name() == Some("feImage")
          && self.href_target(child) == Some(element)
      })
  }

  /// The filter a CSS filter function stands for, none for one without a region to filter.
  fn function_filter(&self, kind: Kind, bounding_box: Option<Rect<f32>>) -> Option<Arc<SvgFilter>> {
    let bounding_box = bounding_box?;
    let fraction =
      |x, y, size| Rect::positive_from_xywh(x, y, size, size)?.in_bounding_box(&bounding_box);
    // The box spread by three standard deviations and moved by an offset, as cc's
    // `FilterOperation::MapRect` reaches.
    let reach = |std_dev_x: f32, std_dev_y: f32, dx: f32, dy: f32| {
      let (spread_x, spread_y) = (std_dev_x * 3.0, std_dev_y * 3.0);

      Rect::from_ltrb(
        bounding_box.left.min(bounding_box.left + dx - spread_x),
        bounding_box.top.min(bounding_box.top + dy - spread_y),
        bounding_box.right.max(bounding_box.right + dx + spread_x),
        bounding_box.bottom.max(bounding_box.bottom + dy + spread_y),
      )
    };
    // A function has no filter region, so it takes one past the box, grown to what a blur or a
    // shadow reaches.
    let region = match &kind {
      Kind::GaussianBlur {
        std_dev_x,
        std_dev_y,
        ..
      } => fraction(-0.5, -0.5, 2.0)?.union(&reach(*std_dev_x, *std_dev_y, 0.0, 0.0)?),
      Kind::DropShadow(shadow) => fraction(-0.5, -0.5, 2.0)?.union(&reach(
        shadow.std_dev_x,
        shadow.std_dev_y,
        shadow.dx,
        shadow.dy,
      )?),
      _ => fraction(-0.1, -0.1, 1.2)?,
    };

    Some(Arc::new(SvgFilter {
      region,
      primitives: vec![Primitive {
        subregion: region,
        // A function, unlike a `filter` element, computes in sRGB.
        color_space: ColorSpace::Srgb,
        result: "result".to_owned(),
        kind,
      }],
    }))
  }

  /// The primitive a function stands for when it is not a color one.
  fn function_kind(&self, function: &Filter, styled: &Styled, scope: &Scope) -> Option<Kind> {
    let input = Input::SourceGraphic;

    Some(match function {
      Filter::Blur(length) => {
        let std_dev = self.px(styled, scope, length, LengthAxis::X).max(0.0);

        Kind::GaussianBlur {
          input,
          std_dev_x: std_dev,
          std_dev_y: std_dev,
        }
      }
      Filter::DropShadow(shadow) => {
        let Color([red, green, blue, alpha]) = self.resolve_color(styled, &shadow.color);

        Kind::DropShadow(DropShadow {
          input,
          dx: self.px(styled, scope, &shadow.offset_x, LengthAxis::X),
          dy: self.px(styled, scope, &shadow.offset_y, LengthAxis::Y),
          std_dev_x: self
            .px(styled, scope, &shadow.blur_radius, LengthAxis::X)
            .max(0.0),
          std_dev_y: self
            .px(styled, scope, &shadow.blur_radius, LengthAxis::X)
            .max(0.0),
          color: Color([red, green, blue, 255]),
          opacity: f32::from(alpha) / 255.0,
        })
      }
      _ => return None,
    })
  }

  /// The filter the element at `link` makes for content with `bounding_box`, none when it is not
  /// a valid filter. A filter in user units is shared by every element it filters.
  fn filter_element(
    &mut self,
    link: usize,
    scope: &Scope,
    bounding_box: Option<Rect<f32>>,
  ) -> Option<Arc<SvgFilter>> {
    if self.document.elements[link].kind != SvgElementKind::Filter {
      return None;
    }

    let units = self.units(link, "filterUnits", Units::ObjectBoundingBox);
    let primitive_units = self.units(link, "primitiveUnits", Units::UserSpaceOnUse);
    let key = (link, scope.view_box.to_bits());
    let cacheable = units == Units::UserSpaceOnUse && primitive_units == Units::UserSpaceOnUse;

    if cacheable && let Some(filter) = self.filters.get(&key) {
      return Some(Arc::clone(filter));
    }

    let filter = self
      .guarded(link, |layout| {
        layout.build_filter(link, units, primitive_units, scope, bounding_box)
      })
      .flatten()?;

    if cacheable {
      self.filters.insert(key, Arc::clone(&filter));
    }

    Some(filter)
  }

  fn build_filter(
    &mut self,
    link: usize,
    units: Units,
    primitive_units: Units,
    scope: &Scope,
    bounding_box: Option<Rect<f32>>,
  ) -> Option<Arc<SvgFilter>> {
    let number = |layout: &Self, name: &str, percent: f32| {
      layout.resolve_number(link, name, units, scope, Length::Percentage(percent))
    };
    let mut region = Rect::positive_from_xywh(
      number(self, "x", -10.0),
      number(self, "y", -10.0),
      number(self, "width", 120.0),
      number(self, "height", 120.0),
    )?;

    if units == Units::ObjectBoundingBox {
      region = region.in_bounding_box(&bounding_box?)?;
    }

    let source = self.filter_with_primitives(link)?;
    let primitives = self.primitives(source, primitive_units, scope, bounding_box, region);

    (!primitives.is_empty()).then(|| Arc::new(SvgFilter { region, primitives }))
  }

  /// The element of the `href` chain of the filter that has primitives, none when the chain meets
  /// anything but a filter first.
  fn filter_with_primitives(&self, link: usize) -> Option<usize> {
    for element in self.href_chain(link) {
      if self.document.elements[element].kind != SvgElementKind::Filter {
        return None;
      }

      if !self.document.element_children(element).is_empty() {
        return Some(element);
      }
    }

    None
  }

  fn primitives(
    &mut self,
    filter: usize,
    units: Units,
    scope: &Scope,
    bounding_box: Option<Rect<f32>>,
    region: Rect<f32>,
  ) -> Vec<Primitive> {
    let scale = match (units, bounding_box) {
      (Units::ObjectBoundingBox, Some(bounds)) => Size::new(bounds.width(), bounds.height()),
      (Units::ObjectBoundingBox, None) => return Vec::new(),
      (Units::UserSpaceOnUse, _) => Size::new(1.0, 1.0),
    };
    let mut primitives: Vec<Primitive> = Vec::new();
    let mut names = HashSet::new();
    let mut counter = 1;

    for child in self.document.element_children(filter) {
      if self.document.elements[child].kind != SvgElementKind::FilterPrimitive {
        continue;
      }

      // Each primitive holds buffers of the filter region when it runs, so it costs an instance.
      if !self.budget.spend_instance() {
        return Vec::new();
      }

      let tag = self.styles.node(child).tag_name().unwrap_or_default();
      // Only `feImage` reads its subregion to resolve, and with no input its default is the
      // filter region.
      let Some(provisional) = self.primitive_subregion(child, units, scope, bounding_box, region)
      else {
        break;
      };
      let Some(kind) = self.primitive_kind(child, tag, scale, provisional, scope, &primitives)
      else {
        continue;
      };
      let default = default_subregion(tag, &kind, &primitives, region);
      let Some(subregion) = self.primitive_subregion(child, units, scope, bounding_box, default)
      else {
        break;
      };
      let color_space = match self
        .styled_in_place(child)
        .style()
        .svg_inherited_data
        .color_interpolation_filters
      {
        ColorInterpolation::LinearRgb => ColorSpace::LinearRgb,
        ColorInterpolation::Srgb | ColorInterpolation::Auto => ColorSpace::Srgb,
      };

      primitives.push(Primitive {
        subregion,
        color_space,
        result: self.result_name(child, &mut names, &mut counter),
        kind,
      });
    }

    primitives
  }

  /// The name later primitives read the result of the primitive by.
  fn result_name(&self, child: usize, names: &mut HashSet<String>, counter: &mut usize) -> String {
    if let Some(name) = self.attribute(child, "result") {
      names.insert(name.to_owned());
      *counter += 1;

      return name.to_owned();
    }

    loop {
      let name = format!("result{counter}");

      *counter += 1;

      if !names.contains(&name) {
        return name;
      }
    }
  }

  /// The subregion of a primitive, none when it is invalid.
  fn primitive_subregion(
    &self,
    child: usize,
    units: Units,
    scope: &Scope,
    bounding_box: Option<Rect<f32>>,
    default: Rect<f32>,
  ) -> Option<Rect<f32>> {
    let styled = self.styled_in_place(child);
    let length = |name: &str, axis| {
      let length = self.length_attribute(child, name)?;

      Some(if units == Units::ObjectBoundingBox {
        SvgLengthContext::resolve_in_bounding_box(&length, styled.sizing())
      } else {
        self.px(&styled, scope, &length, axis)
      })
    };
    let (x, y) = (length("x", LengthAxis::X), length("y", LengthAxis::Y));
    let (width, height) = (
      length("width", LengthAxis::X),
      length("height", LengthAxis::Y),
    );
    // A specified value is a fraction of the bounding box and a missing one takes the edge of
    // `default`, as Blink's `SVGFilterPrimitiveStandardAttributes::SetStandardAttributes`.
    if units == Units::ObjectBoundingBox {
      let bounding_box = bounding_box?;

      return Rect::positive_from_xywh(
        x.map_or(default.left, |x| {
          bounding_box.left + x * bounding_box.width()
        }),
        y.map_or(default.top, |y| {
          bounding_box.top + y * bounding_box.height()
        }),
        width.map_or(default.width(), |width| width * bounding_box.width()),
        height.map_or(default.height(), |height| height * bounding_box.height()),
      );
    }

    Rect::positive_from_xywh(
      x.unwrap_or(default.left),
      y.unwrap_or(default.top),
      width.unwrap_or(default.width()),
      height.unwrap_or(default.height()),
    )
  }

  /// A primitive that is malformed makes a transparent image, which a clear flood stands for.
  fn dummy_primitive() -> Kind {
    Kind::Flood {
      color: Color::black(),
      opacity: 0.0,
    }
  }

  /// What a primitive reads: the input the attribute names, else the result before it.
  fn input(&self, child: usize, name: &str, primitives: &[Primitive]) -> Input {
    let previous = || {
      primitives.last().map_or(Input::SourceGraphic, |last| {
        Input::Reference(last.result.clone())
      })
    };

    match self.attribute(child, name) {
      Some("SourceGraphic") => Input::SourceGraphic,
      Some("SourceAlpha") => Input::SourceAlpha,
      // A result nothing made, `BackgroundImage` and the paint inputs among them, falls back to
      // the result before, as Blink's `SVGFilterBuilder::GetEffectById` does.
      Some(reference)
        if primitives
          .iter()
          .any(|primitive| primitive.result == reference) =>
      {
        Input::Reference(reference.to_owned())
      }
      _ => previous(),
    }
  }

  fn primitive_kind(
    &mut self,
    fe: usize,
    tag: &str,
    scale: Size<f32>,
    subregion: Rect<f32>,
    scope: &Scope,
    primitives: &[Primitive],
  ) -> Option<Kind> {
    let input = |layout: &Self, name: &str| layout.input(fe, name, primitives);
    let number = |name: &str| self.number_attribute(fe, name);
    let styled = self.styled_in_place(fe);

    Some(match tag {
      "feDropShadow" => {
        let (std_dev_x, std_dev_y) = self.std_deviation(fe, scale, "2 2");
        let (color, opacity) = self.flood(&styled);

        Kind::DropShadow(DropShadow {
          input: input(self, "in"),
          dx: number("dx").unwrap_or(2.0) * scale.width,
          dy: number("dy").unwrap_or(2.0) * scale.height,
          std_dev_x,
          std_dev_y,
          color,
          opacity,
        })
      }
      "feGaussianBlur" => {
        let (std_dev_x, std_dev_y) = self.std_deviation(fe, scale, "0 0");

        Kind::GaussianBlur {
          input: input(self, "in"),
          std_dev_x,
          std_dev_y,
        }
      }
      "feOffset" => Kind::Offset {
        input: input(self, "in"),
        dx: number("dx").unwrap_or(0.0) * scale.width,
        dy: number("dy").unwrap_or(0.0) * scale.height,
      },
      "feBlend" => Kind::Blend {
        input1: input(self, "in"),
        input2: input(self, "in2"),
        mode: self
          .attribute(fe, "mode")
          .and_then(|mode| BlendMode::from_css_str(mode).ok())
          .unwrap_or_default(),
      },
      "feFlood" => {
        let (color, opacity) = self.flood(&styled);

        Kind::Flood { color, opacity }
      }
      "feComposite" => Kind::Composite {
        input1: input(self, "in"),
        input2: input(self, "in2"),
        operator: self.composite_operator(fe),
      },
      "feMerge" => Kind::Merge {
        inputs: self
          .document
          .element_children(fe)
          .into_iter()
          .map(|child| self.input(child, "in", primitives))
          .collect(),
      },
      "feTile" => Kind::Tile {
        input: input(self, "in"),
      },
      // An image and a flood have the same subregion and neither reads the source graphic.
      "feImage" if !self.draw_filter_images => Self::dummy_primitive(),
      "feImage" => self.image_primitive(fe, subregion, scope),
      "feComponentTransfer" => Kind::ComponentTransfer {
        input: input(self, "in"),
        tables: Box::new(
          self
            .transfer_functions(fe)
            .map(|function| function.truncated_table()),
        ),
      },
      "feColorMatrix" => Kind::ColorMatrix {
        input: input(self, "in"),
        chain: self.color_matrix(fe).unwrap_or_default().into(),
      },
      "feConvolveMatrix" => self
        .convolve_matrix(fe, input(self, "in"))
        .unwrap_or_else(Self::dummy_primitive),
      "feMorphology" => self.morphology(fe, scale, input(self, "in")),
      "feDisplacementMap" => {
        let channel = |name: &str| match self.attribute(fe, name) {
          Some("R") => ColorChannel::R,
          Some("G") => ColorChannel::G,
          Some("B") => ColorChannel::B,
          _ => ColorChannel::A,
        };

        Kind::DisplacementMap(DisplacementMap {
          input1: input(self, "in"),
          input2: input(self, "in2"),
          scale: number("scale").unwrap_or(0.0) * (scale.width + scale.height) / 2.0,
          x_channel: channel("xChannelSelector"),
          y_channel: channel("yChannelSelector"),
        })
      }
      "feTurbulence" => self.turbulence(fe),
      "feDiffuseLighting" => self
        .light_source(fe)
        .map(|light_source| {
          Kind::DiffuseLighting(DiffuseLighting {
            input: input(self, "in"),
            surface_scale: number("surfaceScale").unwrap_or(1.0),
            diffuse_constant: number("diffuseConstant").unwrap_or(1.0),
            lighting_color: self.lighting_color(&styled),
            light_source,
          })
        })
        .unwrap_or_else(Self::dummy_primitive),
      "feSpecularLighting" => {
        // Blink's `FESpecularLighting` clamps the exponent to its range.
        let exponent = number("specularExponent").unwrap_or(1.0).clamp(1.0, 128.0);

        match self.light_source(fe) {
          Some(light_source) => Kind::SpecularLighting(SpecularLighting {
            input: input(self, "in"),
            surface_scale: number("surfaceScale").unwrap_or(1.0),
            specular_constant: number("specularConstant").unwrap_or(1.0),
            specular_exponent: exponent,
            lighting_color: self.lighting_color(&styled),
            light_source,
          }),
          _ => Self::dummy_primitive(),
        }
      }
      _ => return None,
    })
  }

  /// `stdDeviation` as two numbers, `0 0` unless it has one or two.
  fn std_deviation(&self, fe: usize, scale: Size<f32>, default: &str) -> (f32, f32) {
    let numbers = self
      .attribute(fe, "stdDeviation")
      .and_then(|_| self.number_list(fe, "stdDeviation"))
      .or_else(|| {
        default
          .split_ascii_whitespace()
          .map(|number| number.parse().ok())
          .collect()
      })
      .unwrap_or_default();
    let (x, y) = match numbers.as_slice() {
      [x, y] => (*x, *y),
      [x] => (*x, *x),
      _ => (0.0, 0.0),
    };

    ((x * scale.width).max(0.0), (y * scale.height).max(0.0))
  }

  fn composite_operator(&self, fe: usize) -> CompositeOperator {
    let k = |name: &str| self.number_attribute(fe, name).unwrap_or(0.0);

    match self.attribute(fe, "operator").unwrap_or("over") {
      "in" => CompositeOperator::In,
      "out" => CompositeOperator::Out,
      "atop" => CompositeOperator::Atop,
      "xor" => CompositeOperator::Xor,
      "arithmetic" => CompositeOperator::Arithmetic {
        k1: k("k1"),
        k2: k("k2"),
        k3: k("k3"),
        k4: k("k4"),
      },
      _ => CompositeOperator::Over,
    }
  }

  /// Blink's `FEColorMatrix`: values of the wrong count leave the identity, and none is clamped.
  fn color_matrix(&self, fe: usize) -> Option<ColorMatrix> {
    let values = self.number_list(fe, "values").unwrap_or_default();

    match (self.attribute(fe, "type"), values.as_slice()) {
      (Some("saturate"), &[amount]) => Some(ColorMatrix::saturate(amount)),
      (Some("hueRotate"), &[angle]) => Some(ColorMatrix::hue_rotate(Angle::new(angle))),
      (Some("luminanceToAlpha"), _) => Some(ColorMatrix::luminance_to_alpha()),
      (Some("saturate" | "hueRotate"), _) => None,
      _ => <[f32; 20]>::try_from(values)
        .ok()
        .map(ColorMatrix::from_values),
    }
  }

  fn transfer_functions(&self, fe: usize) -> [TransferFunction; 4] {
    let mut functions = [
      TransferFunction::Identity,
      TransferFunction::Identity,
      TransferFunction::Identity,
      TransferFunction::Identity,
    ];

    for child in self.document.element_children(fe) {
      let slot = match self.styles.node(child).tag_name() {
        Some("feFuncR") => 0,
        Some("feFuncG") => 1,
        Some("feFuncB") => 2,
        Some("feFuncA") => 3,
        _ => continue,
      };

      if let Some(function) = self.transfer_function(child) {
        functions[slot] = function;
      }
    }

    functions
  }

  fn transfer_function(&self, node: usize) -> Option<TransferFunction> {
    let number = |name: &str, default: f32| self.number_attribute(node, name).unwrap_or(default);
    let table = || self.number_list(node, "tableValues").unwrap_or_default();

    match self.attribute(node, "type")? {
      "identity" => Some(TransferFunction::Identity),
      "table" => Some(TransferFunction::Table(table())),
      "discrete" => Some(TransferFunction::Discrete(table())),
      "linear" => Some(TransferFunction::Linear {
        slope: number("slope", 1.0),
        intercept: number("intercept", 0.0),
      }),
      "gamma" => Some(TransferFunction::Gamma {
        amplitude: number("amplitude", 1.0),
        exponent: number("exponent", 1.0),
        offset: number("offset", 0.0),
      }),
      _ => None,
    }
  }

  fn convolve_matrix(&self, fe: usize, input: Input) -> Option<Kind> {
    let parse_target = |target: Option<f32>, order: u32| {
      let target = target.unwrap_or((order as f32 / 2.0).floor()) as i32;

      u32::try_from(target).ok().filter(|target| *target < order)
    };
    let (mut order_x, mut order_y) = (3, 3);

    if let Some(order) = self.number_list(fe, "order") {
      let x = order.first().map_or(3, |value| *value as i32);
      let y = order.get(1).map_or(x, |value| *value as i32);

      if x > 0 && y > 0 {
        (order_x, order_y) = (x as u32, y as u32);
      }
    }

    if order_x
      .checked_mul(order_y)
      .is_none_or(|cells| cells > MAX_KERNEL_CELLS)
    {
      return Some(Kind::Merge {
        inputs: vec![Input::SourceGraphic],
      });
    }

    let matrix = self
      .number_list(fe, "kernelMatrix")
      .filter(|list| order_x.checked_mul(order_y).map(|len| len as usize) == Some(list.len()))
      .unwrap_or_default();
    // `FEConvolveMatrix::ComputeDivisor`: a divisor of zero falls back to the sum, and a sum of
    // zero to one.
    let divisor = match self.number_attribute(fe, "divisor") {
      Some(divisor) if divisor != 0.0 => divisor,
      _ => match matrix.iter().sum::<f32>() {
        0.0 => 1.0,
        sum => sum,
      },
    };

    let kernel = Kernel::new(
      parse_target(self.number_attribute(fe, "targetX"), order_x)?,
      parse_target(self.number_attribute(fe, "targetY"), order_y)?,
      order_x,
      order_y,
      matrix,
    )?;

    Some(Kind::ConvolveMatrix(ConvolveMatrix {
      input,
      kernel,
      divisor,
      bias: self.number_attribute(fe, "bias").unwrap_or(0.0),
      edge_mode: match self.attribute(fe, "edgeMode").unwrap_or("duplicate") {
        "none" => EdgeMode::None,
        "wrap" => EdgeMode::Wrap,
        _ => EdgeMode::Duplicate,
      },
      preserve_alpha: self.attribute(fe, "preserveAlpha") == Some("true"),
    }))
  }

  fn morphology(&self, fe: usize, scale: Size<f32>, input: Input) -> Kind {
    let operator = match self.attribute(fe, "operator").unwrap_or("erode") {
      "dilate" => MorphologyOperator::Dilate,
      _ => MorphologyOperator::Erode,
    };
    // `SVGFEMorphologyElement::Build`: a missing or invalid radius is zero, and `FEMorphology`
    // takes a negative one as zero.
    let (x, y) = match self.number_list(fe, "radius").as_deref() {
      Some(&[x, y]) => (x, y),
      Some(&[x]) => (x, x),
      _ => (0.0, 0.0),
    };

    Kind::Morphology {
      input,
      operator,
      radius_x: x.max(0.0) * scale.width,
      radius_y: y.max(0.0) * scale.height,
    }
  }

  fn turbulence(&self, fe: usize) -> Kind {
    let (mut base_frequency_x, mut base_frequency_y) = (0.0, 0.0);

    if let Some(list) = self.number_list(fe, "baseFrequency") {
      let (x, y) = match list.as_slice() {
        [x, y] => (*x, *y),
        [x] => (*x, *x),
        _ => (0.0, 0.0),
      };

      if x.is_sign_positive() && y.is_sign_positive() {
        (base_frequency_x, base_frequency_y) = (x, y);
      }
    }

    let octaves = self.number_attribute(fe, "numOctaves").unwrap_or(1.0);

    Kind::Turbulence(Turbulence {
      base_frequency_x,
      base_frequency_y,
      num_octaves: octaves.clamp(0.0, MAX_OCTAVES).round() as u32,
      seed: self.number_attribute(fe, "seed").unwrap_or(0.0).trunc() as i32,
      stitch_tiles: self.attribute(fe, "stitchTiles") == Some("stitch"),
      fractal_noise: self.attribute(fe, "type") == Some("fractalNoise"),
    })
  }

  /// The first light source child of a lighting primitive.
  fn light_source(&self, parent: usize) -> Option<LightSource> {
    let child = self
      .document
      .element_children(parent)
      .into_iter()
      .find(|child| {
        matches!(
          self.styles.node(*child).tag_name(),
          Some("feDistantLight" | "fePointLight" | "feSpotLight")
        )
      })?;
    let number = |name: &str| self.number_attribute(child, name).unwrap_or(0.0);

    match self.styles.node(child).tag_name()? {
      "feDistantLight" => Some(LightSource::Distant {
        azimuth: number("azimuth"),
        elevation: number("elevation"),
      }),
      "fePointLight" => Some(LightSource::Point {
        x: number("x"),
        y: number("y"),
        z: number("z"),
      }),
      _ => Some(LightSource::Spot(SpotLight {
        x: number("x"),
        y: number("y"),
        z: number("z"),
        points_at_x: number("pointsAtX"),
        points_at_y: number("pointsAtY"),
        points_at_z: number("pointsAtZ"),
        // `SpotLightSource` clamps the exponent to `1..=128`.
        specular_exponent: self
          .number_attribute(child, "specularExponent")
          .unwrap_or(1.0)
          .clamp(1.0, 128.0),
        limiting_cone_angle: self.number_attribute(child, "limitingConeAngle"),
      })),
    }
  }

  /// The ops of the element or image an `feImage` names, laid out at the origin.
  fn image_primitive(&mut self, fe: usize, subregion: Rect<f32>, scope: &Scope) -> Kind {
    let Some(ops) = self.image_ops(fe, subregion, scope) else {
      return Self::dummy_primitive();
    };

    Kind::Image(ops)
  }

  fn image_ops(&mut self, fe: usize, subregion: Rect<f32>, scope: &Scope) -> Option<Vec<SvgOp>> {
    let mut root = Container::new(crate::style::Affine::IDENTITY);

    if let Some(target) = self.href_target(fe) {
      let parent_context = match self.document.elements[target].parent {
        Some(parent) => self.styles.in_place(parent),
        None => self.styles.root_context().clone(),
      };

      self.convert_element(target, &parent_context, scope, &mut root);
    } else {
      let (content, size) = self.image_content(self.attribute(fe, "href")?)?;
      let aspect = self
        .attribute(fe, "preserveAspectRatio")
        .and_then(PreserveAspectRatio::parse)
        .unwrap_or_default();
      let rect = Rect::positive_from_xywh(0.0, 0.0, subregion.width(), subregion.height())?;
      let (content, size) = self.picture_content(content, size, aspect, rect)?;
      let picture = super::object::Picture {
        content,
        width: size.width,
        height: size.height,
        visible: true,
        rendering: self
          .styled_in_place(fe)
          .style()
          .misc_inherited_data
          .image_rendering,
      };

      Self::fit_image(picture, aspect, size, rect, &mut root)?;
    }

    if !root.has_children() {
      return None;
    }

    root.finish();
    SvgPainter::paint(&root, &mut self.budget)
  }

  /// The color and opacity of the flood `styled` makes, from `flood-color` and `flood-opacity`.
  fn flood(&self, styled: &Styled) -> (Color, f32) {
    let data = &styled.style().svg_misc_data;
    let Color([red, green, blue, alpha]) = self.resolve_color(styled, &data.flood_color);

    (
      Color([red, green, blue, 255]),
      f32::from(alpha) / 255.0 * data.flood_opacity.0.clamp(0.0, 1.0),
    )
  }

  /// The color of the lighting primitive `styled`, whose alpha does not matter.
  fn lighting_color(&self, styled: &Styled) -> Color {
    let Color([red, green, blue, _]) =
      self.resolve_color(styled, &styled.style().svg_misc_data.lighting_color);

    Color([red, green, blue, 255])
  }
}

/// Blink's `DefaultFilterPrimitiveSubregion`: the filter `region` for a primitive with no input, an
/// `feTile`, or one reading a standard input, else the union of the subregions it reads.
/// <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/svg/svg_filter_primitive_standard_attributes.cc>
fn default_subregion(
  tag: &str,
  kind: &Kind,
  primitives: &[Primitive],
  region: Rect<f32>,
) -> Rect<f32> {
  let inputs = kind.inputs();

  if tag == "feTile" || inputs.is_empty() {
    return region;
  }

  let mut union: Option<Rect<f32>> = None;

  for input in inputs {
    let Input::Reference(name) = input else {
      return region;
    };
    let Some(read) = primitives
      .iter()
      .rev()
      .find(|primitive| primitive.result == *name)
    else {
      return region;
    };

    union = Some(union.map_or(read.subregion, |union| union.union(&read.subregion)));
  }

  union.unwrap_or(region)
}
