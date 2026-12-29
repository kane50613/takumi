//! Lays an SVG document out to drawing ops, after Blink's `LayoutSVGRoot`.

mod budget;
mod clip_mask;
#[cfg(feature = "svg-raster")]
mod filter;
mod image;
mod marker;
mod object;
mod paint;
mod paint_server;
mod painter;
mod shape;
mod switch;
mod text;
mod use_element;
mod view_box;

#[cfg(feature = "svg-raster")]
use std::sync::Arc;
use std::{cell::Cell, rc::Rc};

use cssparser::Parser;
use rustc_hash::FxHashMap;

use self::{
  budget::Budget,
  image::ImageContent,
  object::{Container, Fill, LayoutClip, LayoutDocument, LayoutMask, LayoutObject, Paint, Stroke},
  painter::SvgPainter,
  view_box::PreserveAspectRatio,
};
use super::{
  HostReads, SvgDocument, SvgHost,
  element::SvgElementKind,
  length::{LengthAxis, SvgLengthContext},
  style::StyleResolver,
};
#[cfg(feature = "svg-raster")]
use crate::svg::filter::SvgFilter;
use crate::{
  context::RenderContext,
  geometry::{Rect, Size},
  math::approx_eq,
  resources::{
    font::FontsSnapshot,
    image::{SvgGradientStop, SvgOp},
    svg_size::ViewBox,
  },
  style::{
    Affine, BackgroundImage, BasicShape, BlendMode, Color, ColorInput, ComputedStyle, Display,
    Isolation, Length, SizingContext, SvgResource,
  },
};

/// An element with the style it resolved to.
#[derive(Clone)]
struct Styled {
  index: usize,
  kind: SvgElementKind,
  context: RenderContext,
}

impl Styled {
  fn style(&self) -> &ComputedStyle {
    &self.context.style
  }

  fn sizing(&self) -> &SizingContext {
    &self.context.sizing
  }
}

/// What a subtree is laid out within.
#[derive(Clone)]
struct Scope {
  /// The clip path whose children are being laid out, which fills them black and strokes them not.
  parent_clip_path: Option<usize>,
  /// The markers being laid out, which a marker may not recurse into.
  parent_markers: Vec<usize>,
  /// The fill and stroke of the `use` element or marked shape, for `context-fill` and
  /// `context-stroke`.
  context_paints: Option<(Option<Fill>, Option<Stroke>)>,
  /// The nearest viewport, which percentages are of.
  view_box: Rect<f32>,
  /// The size a `use` element gives the `svg` it references.
  use_size: (Option<f32>, Option<f32>),
}

/// Lays one document out.
pub(super) struct SvgLayout<'a> {
  document: &'a SvgDocument,
  styles: StyleResolver<'a>,
  /// The clip paths and masks laid out, by element and the viewport their percentages resolved
  /// against.
  clip_paths: FxHashMap<(usize, [u32; 4]), Rc<LayoutClip>>,
  masks: FxHashMap<(usize, [u32; 4]), Rc<LayoutMask>>,
  /// The filters in user units, by element and the viewport their percentages resolved against.
  #[cfg(feature = "svg-raster")]
  filters: FxHashMap<(usize, [u32; 4]), Arc<SvgFilter>>,
  #[cfg(feature = "svg-raster")]
  draw_filter_images: bool,
  /// Whether each clip path or mask, or one it chains to, is in bounding box units.
  bounding_box_units: FxHashMap<(clip_mask::Resource, usize), bool>,
  /// The paint servers laid out, by element and the viewport their percentages resolved against.
  paint_servers: FxHashMap<(usize, [u32; 4]), Paint>,
  /// The stops of the gradients laid out so far, by the element that holds them.
  gradient_stops: FxHashMap<usize, Rc<[SvgGradientStop]>>,
  /// The images decoded so far by the element that names them.
  images: FxHashMap<usize, Option<(ImageContent, Size<f32>)>>,
  /// The `use` elements and resources being laid out, which may not contain themselves.
  active: Vec<usize>,
  /// The outlines of the shapes `textPath` elements name, by the element.
  text_paths: FxHashMap<usize, Rc<text::TextPathShape>>,
  /// The position and rotation lists of the elements in a `text`, by the element.
  position_lists: FxHashMap<usize, Rc<text::PositionLists>>,
  /// The size the root is laid out at.
  viewport: Size<f32>,
  /// The device pixels per CSS pixel the root scales by, Blink's effective zoom of an inline `svg`.
  zoom: f32,
  /// Whether a root without a `viewBox` takes one from its `width` and `height`, as Blink's
  /// `SVGSVGElement::ShouldSynthesizeViewBox` does for an `SVGImage`.
  synthesizes_view_box: bool,
  /// How many SVG images the one being laid out sits in.
  image_depth: usize,
  /// How many more element instances may be laid out.
  budget: Budget,
  fonts: Option<&'a FontsSnapshot>,
  /// Whether the root inherits the host's `color`.
  inherits_color: bool,
  /// What the layout has read from the host so far.
  reads: Cell<HostReads>,
}

impl<'a> SvgLayout<'a> {
  /// A layout of `document` drawn in `host` at `viewport`, Blink's container size of an
  /// `SVGImage` or the content box of an inline `svg`, in device pixels.
  pub(super) fn new(document: &'a SvgDocument, host: SvgHost<'a>, viewport: Size<f32>) -> Self {
    Self::nested(document, host, viewport, 0)
  }

  fn nested(
    document: &'a SvgDocument,
    host: SvgHost<'a>,
    viewport: Size<f32>,
    image_depth: usize,
  ) -> Self {
    Self {
      document,
      styles: StyleResolver::new(document, host, viewport),
      viewport,
      synthesizes_view_box: matches!(host, SvgHost::Image { .. }),
      zoom: match host {
        SvgHost::Image { .. } => 1.0,
        SvgHost::Inline(context) => context.sizing.viewport.effective_dpr(),
      },
      clip_paths: FxHashMap::default(),
      masks: FxHashMap::default(),
      #[cfg(feature = "svg-raster")]
      filters: FxHashMap::default(),
      #[cfg(feature = "svg-raster")]
      draw_filter_images: true,
      bounding_box_units: FxHashMap::default(),
      paint_servers: FxHashMap::default(),
      gradient_stops: FxHashMap::default(),
      images: FxHashMap::default(),
      text_paths: FxHashMap::default(),
      position_lists: FxHashMap::default(),
      active: Vec::new(),
      image_depth,
      budget: Budget::default(),
      fonts: host.fonts(),
      inherits_color: !matches!(
        host,
        SvgHost::Image {
          current_color: None,
          ..
        }
      ),
      reads: Cell::default(),
    }
  }

  /// The ops of the document and what they read from the host, none when its root cannot be laid
  /// out and empty ops when it outgrows the budget.
  pub(super) fn layout(mut self) -> Option<(Vec<SvgOp>, HostReads)> {
    let document = self.layout_root()?;

    // A document that outgrows the budget draws nothing.
    let ops = SvgPainter::paint(&document.root, &mut self.budget).unwrap_or_default();

    Some((ops, self.host_reads()))
  }

  /// What the layout has read from the host so far, its styles' font metrics included.
  fn host_reads(&self) -> HostReads {
    let mut reads = self.reads.get();

    reads.fonts |= self.styles.read_fonts();
    reads.color |= self.inherits_color && self.styles.read_current_color();
    reads
  }

  /// `color` in the context of `styled`.
  /// Approximate: a colour reading `currentColor` under an ancestor's own `color` counts as a read
  /// of the host's.
  fn resolve_color(&self, styled: &Styled, color: &ColorInput) -> Color {
    if self.inherits_color
      && color.reads_current_color()
      && styled.style().inherited_data.color == ColorInput::CurrentColor
    {
      self.read(HostReads {
        color: true,
        fonts: false,
      });
    }

    color.resolve(styled.context.current_color).to_rgba8()
  }

  fn read(&self, reads: HostReads) {
    let mut all = self.reads.get();

    all |= reads;
    self.reads.set(all);
  }

  /// The document as Blink's `LayoutSVGRoot` lays it out: the container of everything it draws and
  /// the canvas size.
  fn layout_root(&mut self) -> Option<LayoutDocument> {
    let canvas = Size::new(
      self.viewport.width / self.zoom,
      self.viewport.height / self.zoom,
    );
    let parent_context = self.styles.root_context().clone();
    let root = self.styled(0, &parent_context);
    let view_box = self
      .attribute(0, "viewBox")
      .and_then(ViewBox::parse)
      .and_then(|view_box| {
        Rect::positive_from_xywh(view_box.x, view_box.y, view_box.width, view_box.height)
      });
    let (view_box_rect, aspect) = match view_box {
      Some(view_box) => (
        view_box,
        self
          .attribute(0, "preserveAspectRatio")
          .and_then(PreserveAspectRatio::parse)
          .unwrap_or_default(),
      ),
      // Blink's `SVGSVGElement::CurrentPreserveAspectRatio` stretches a synthesized view box.
      None if self.synthesizes_view_box => {
        let size = self.synthesized_view_box_size();

        (
          Rect::positive_from_xywh(0.0, 0.0, size.width, size.height)?,
          PreserveAspectRatio::NONE,
        )
      }
      None => (
        Rect::positive_from_xywh(0.0, 0.0, canvas.width, canvas.height)?,
        PreserveAspectRatio::default(),
      ),
    };
    let background =
      Some(self.resolve_color(&root, &root.style().background_data.background_color))
        .filter(|color| color.0[3] != 0);
    let scope = Scope::root(view_box_rect);
    let mut tree = Container::new(Affine::IDENTITY);

    if !self.is_visible_element(&root, &scope) {
      return Some(LayoutDocument {
        width: self.viewport.width,
        height: self.viewport.height,
        root: tree,
      });
    }

    let root_transform = Affine::scale(self.zoom, self.zoom)
      * ViewBox {
        x: view_box_rect.left,
        y: view_box_rect.top,
        width: view_box_rect.width(),
        height: view_box_rect.height(),
      }
      .to_transform(aspect, canvas);
    let identity = root_transform.to_cols_array() == Affine::IDENTITY.to_cols_array();

    // The root's background propagates to the canvas, which the viewport covers.
    if let Some(background) = background {
      tree.children.push(LayoutObject::background(
        Rect::positive_from_xywh(0.0, 0.0, self.viewport.width, self.viewport.height)?,
        background,
      )?);
    }

    if identity {
      self.convert_element(0, &parent_context, &scope, &mut tree);
    } else {
      let mut group = Container::new(root_transform);

      group.transform = root_transform;
      self.convert_element(0, &parent_context, &scope, &mut group);
      group.finish();
      tree.children.push(LayoutObject::Container(Box::new(group)));
    }

    Some(LayoutDocument {
      width: self.viewport.width,
      height: self.viewport.height,
      root: tree,
    })
  }

  /// `transform` without the root's zoom, the space Blink's `ComputeNonScalingStrokeTransform`
  /// strokes a non-scaling stroke in.
  fn non_scaling_stroke_transform(&self, transform: Affine) -> Affine {
    Affine::scale(self.zoom.recip(), self.zoom.recip()) * transform
  }

  /// The `viewBox` size Blink's `SVGSVGElement::ViewBoxToViewTransform` synthesizes for a root
  /// without one: its `width` and `height`, a percentage of the viewport.
  fn synthesized_view_box_size(&self) -> Size<f32> {
    let intrinsic = self.document.size.intrinsic;
    let side = |name, absolute: Option<f32>, viewport: f32| {
      absolute.unwrap_or_else(|| match self.length_attribute(0, name) {
        Some(Length::Percentage(percent)) => viewport * percent / 100.0,
        _ => viewport,
      })
    };

    Size::new(
      side("width", intrinsic.width, self.viewport.width),
      side("height", intrinsic.height, self.viewport.height),
    )
  }

  /// Whether the canvas is sized in percentages of a viewport nothing gives, so it takes the extent
  /// of the content.
  fn takes_content_extent(&self) -> bool {
    let relative = |name| {
      self
        .length_attribute(0, name)
        .is_none_or(|length| matches!(length, Length::Percentage(_)))
    };

    (relative("width") || relative("height"))
      && self
        .attribute(0, "viewBox")
        .and_then(ViewBox::parse)
        .is_none()
  }

  /// The size of the canvas, which the extent of the content gives when the root does not.
  pub(super) fn canvas_size(mut self) -> Size<f32> {
    let size = self.document.size;
    let declared = Size::new(size.width, size.height);

    if !self.takes_content_extent() {
      return declared;
    }

    self
      .layout_root()
      .and_then(|document| document.root.absolute_bounds())
      .filter(|bounds| bounds.right > 0.0 && bounds.bottom > 0.0)
      .map_or(declared, |bounds| Size::new(bounds.right, bounds.bottom))
  }

  /// Runs `f` one level deeper, none past the depth a document may nest to.
  fn deeper<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> Option<R> {
    if !self.budget.enter() {
      return None;
    }

    let result = f(self);

    self.budget.leave();
    Some(result)
  }

  fn styled(&self, index: usize, parent: &RenderContext) -> Styled {
    Styled {
      index,
      kind: self.document.elements[index].kind,
      context: self.styles.resolve(index, parent),
    }
  }

  /// The element styled where it stands in the document.
  fn styled_in_place(&self, index: usize) -> Styled {
    Styled {
      index,
      kind: self.document.elements[index].kind,
      context: self.styles.in_place(index),
    }
  }

  fn attribute(&self, index: usize, name: &str) -> Option<&'a str> {
    self.styles.node(index).attribute(name)
  }

  fn length_attribute(&self, index: usize, name: &str) -> Option<Length> {
    Length::from_svg_attribute(self.attribute(index, name)?)
  }

  /// The numbers a list attribute holds, none unless every one parses, as Blink's
  /// `SVGNumberList::SetValueAsString` clears the list on an error.
  fn number_list(&self, index: usize, name: &str) -> Option<Vec<f32>> {
    let mut parser = Parser::new(self.attribute(index, name)?);
    let mut numbers = Vec::new();

    while !parser.is_exhausted() {
      numbers.push(parser.expect_number().ok()?);

      let _ = parser.try_parse(Parser::expect_comma);
    }

    Some(numbers)
  }

  /// The number an attribute holds, none unless the whole attribute is one finite number.
  #[cfg(feature = "svg-raster")]
  fn number_attribute(&self, index: usize, name: &str) -> Option<f32> {
    let mut parser = Parser::new(self.attribute(index, name)?);
    let number = parser.expect_number().ok()?;

    (parser.is_exhausted() && number.is_finite()).then_some(number)
  }

  fn has_attribute(&self, index: usize, name: &str) -> bool {
    self.attribute(index, name).is_some()
  }

  /// The element a `url()` names.
  fn reference(&self, resource: &SvgResource) -> Option<usize> {
    self.document.last_ids.get(resource.fragment()?).copied()
  }

  /// The element an `href` attribute names.
  fn href_target(&self, index: usize) -> Option<usize> {
    let fragment = self.attribute(index, "href")?.trim().strip_prefix('#')?;

    self.document.last_ids.get(fragment).copied()
  }

  /// `length` in user units against the viewport of `scope`.
  fn px(&self, styled: &Styled, scope: &Scope, length: &Length, axis: LengthAxis) -> f32 {
    SvgLengthContext::new(scope.view_box).resolve(length, axis, styled.sizing())
  }

  /// A length attribute of the element in user units, `default` where it has none.
  fn attribute_px(
    &self,
    styled: &Styled,
    scope: &Scope,
    name: &str,
    axis: LengthAxis,
    default: Length,
  ) -> f32 {
    let length = self.length_attribute(styled.index, name).unwrap_or(default);

    self.px(styled, scope, &length, axis)
  }

  /// Blink's `LayoutObject::StyleRef().Display() != kNone` and the conditional processing of
  /// `SVGTests`, plus a transform that keeps the element drawable.
  fn is_visible_element(&self, styled: &Styled, scope: &Scope) -> bool {
    styled.style().base_data.display != Display::None
      && self
        .authored_transform(styled, scope)
        .is_none_or(Affine::is_renderable)
      && self.passes_conditions(styled.index)
  }

  /// The element's `transform` before its `transform-origin` moves it.
  fn authored_transform(&self, styled: &Styled, scope: &Scope) -> Option<Affine> {
    let transforms = styled.style().svg_data.transform.as_ref()?;

    Some(Affine::from_transforms(
      transforms.iter(),
      styled.sizing(),
      scope.view_box.width(),
      scope.view_box.height(),
    ))
  }

  /// The element's `transform` moved by its `transform-origin`. A transform that keeps no scale
  /// counts as none.
  fn resolve_transform(&self, styled: &Styled, scope: &Scope) -> Affine {
    let transform = self
      .authored_transform(styled, scope)
      .filter(|transform| transform.is_renderable())
      .unwrap_or(Affine::IDENTITY);
    let (x, y) = styled.style().svg_data.transform_origin.to_point(
      styled.sizing(),
      scope.view_box.width(),
      scope.view_box.height(),
    );

    if x == 0.0 && y == 0.0 {
      return transform;
    }

    Affine::translation(x, y) * transform * Affine::translation(-x, -y)
  }

  fn convert_children(
    &mut self,
    index: usize,
    context: &RenderContext,
    scope: &Scope,
    parent: &mut Container,
  ) {
    for child in self.document.element_children(index) {
      self.convert_element(child, context, scope, parent);
    }
  }

  /// Lays out the element at `index`, styled against `parent_context`, into `parent`.
  fn convert_element(
    &mut self,
    index: usize,
    parent_context: &RenderContext,
    scope: &Scope,
    parent: &mut Container,
  ) {
    self.deeper(|layout| layout.lay_out_element(index, parent_context, scope, parent));
  }

  fn lay_out_element(
    &mut self,
    index: usize,
    parent_context: &RenderContext,
    scope: &Scope,
    parent: &mut Container,
  ) {
    if !self.budget.spend_instance() {
      return;
    }

    let kind = self.document.elements[index].kind;

    if !kind.is_graphic()
      && !matches!(
        kind,
        SvgElementKind::G | SvgElementKind::Switch | SvgElementKind::Svg
      )
    {
      return;
    }

    let styled = self.styled(index, parent_context);

    if !self.is_visible_element(&styled, scope) {
      return;
    }

    match kind {
      SvgElementKind::Use => self.convert_use(&styled, scope, parent),
      SvgElementKind::Switch => self.convert_switch(&styled, scope, parent),
      // A nested `svg` makes its own group, so it must not be wrapped in another.
      SvgElementKind::Svg if index != 0 => {
        self.convert_nested_svg(&styled, scope, parent);
      }
      _ => {
        let group = self.convert_group(&styled, scope, false, parent, |layout, group| {
          layout.convert_element_content(&styled, scope, group);
        });

        if let Some(group) = group {
          parent
            .children
            .push(LayoutObject::Container(Box::new(group)));
        }
      }
    }
  }

  fn convert_element_content(&mut self, styled: &Styled, scope: &Scope, parent: &mut Container) {
    match styled.kind {
      kind if kind.is_shape() => {
        if let Some(commands) = self.shape_commands(styled, scope) {
          self.convert_shape(styled, scope, commands, parent);
        }
      }
      SvgElementKind::Image => self.convert_image(styled, scope, parent),
      SvgElementKind::Svg | SvgElementKind::G => {
        self.convert_children(styled.index, &styled.context, scope, parent);
      }
      SvgElementKind::Text => self.convert_text(styled, scope, parent),
      _ => {}
    }
  }

  /// A `clipPath`'s children, which are shapes and `use` elements only.
  fn convert_clip_path_children(
    &mut self,
    index: usize,
    context: &RenderContext,
    scope: &Scope,
    parent: &mut Container,
  ) {
    for child in self.document.element_children(index) {
      self.convert_clip_path_child(child, context, scope, parent);
    }
  }

  /// One child of a `clipPath`, a shape, a `use`, or a `text`. A `line` has no area to clip to.
  fn convert_clip_path_child(
    &mut self,
    index: usize,
    context: &RenderContext,
    scope: &Scope,
    parent: &mut Container,
  ) {
    let kind = self.document.elements[index].kind;

    if !kind.is_graphic() || !self.budget.spend_instance() {
      return;
    }

    let styled = self.styled(index, context);

    if !self.is_visible_element(&styled, scope) {
      return;
    }

    if kind == SvgElementKind::Use {
      self.convert_use(&styled, scope, parent);
      return;
    }

    let group = self.convert_group(
      &styled,
      scope,
      false,
      parent,
      |layout, group| match styled.kind {
        SvgElementKind::Line => {}
        SvgElementKind::Text => layout.convert_text(&styled, scope, group),
        kind if kind.is_shape() => {
          if let Some(commands) = layout.shape_commands(&styled, scope) {
            layout.convert_shape(&styled, scope, commands, group);
          }
        }
        _ => {}
      },
    );

    if let Some(group) = group {
      parent
        .children
        .push(LayoutObject::Container(Box::new(group)));
    }
  }

  /// The container an element makes, as Blink's `SVGContainerPainter` sets it up.
  fn convert_group(
    &mut self,
    styled: &Styled,
    scope: &Scope,
    force: bool,
    parent: &mut Container,
    collect_children: impl FnOnce(&mut Self, &mut Container),
  ) -> Option<Container> {
    let style = styled.style();
    // A `clipPath` child cannot have an opacity.
    let opacity = if scope.parent_clip_path.is_none() {
      style.svg_data.opacity.0.clamp(0.0, 1.0)
    } else {
      1.0
    };
    let transform = self.resolve_transform(styled, scope);
    let blend_mode = style.misc_data.mix_blend_mode;
    let isolate = style.misc_data.isolation == Isolation::Isolate;
    let is_g_or_use = matches!(styled.kind, SvgElementKind::G | SvgElementKind::Use);
    let mut group = Container::new(parent.abs_transform * transform);

    group.transform = transform;
    group.opacity = opacity;
    group.blend_mode = blend_mode;
    group.isolate = isolate;
    collect_children(self, &mut group);

    // The bounding box of the children, which clip paths and masks may be in units of.
    let object_bounding_box = group.object_bounding_box();
    let mut clip_path = None;

    if let Some(BasicShape::Url(resource)) = &style.misc1_data.clip_path
      && let Some(link) = self.reference(resource)
      && !self.active.contains(&link)
    {
      clip_path = Some(self.convert_clip_path(link, scope, object_bounding_box)?);
    }

    let mut mask = None;

    if scope.parent_clip_path.is_none()
      && let Some(link) = self.mask_reference(style)
      && !self.active.contains(&link)
    {
      mask = Some(self.convert_mask(link, scope, object_bounding_box)?);
    }

    // A filter and a mask cannot be set on a `clipPath` child.
    #[cfg(feature = "svg-raster")]
    let filters = if scope.parent_clip_path.is_none() {
      self.convert_filters(styled, scope, object_bounding_box)?
    } else {
      Vec::new()
    };
    #[cfg(feature = "svg-raster")]
    let filtered = !filters.is_empty();
    #[cfg(not(feature = "svg-raster"))]
    let filtered = false;

    let required = !approx_eq(opacity, 1.0)
      || filtered
      || clip_path.is_some()
      || mask.is_some()
      || transform.to_cols_array() != Affine::IDENTITY.to_cols_array()
      || blend_mode != BlendMode::Normal
      || isolate
      || is_g_or_use
      || force;

    if !required {
      parent.children.append(&mut group.children);
      return None;
    }

    group.clip_path = clip_path;
    group.mask = mask;
    #[cfg(feature = "svg-raster")]
    {
      group.filters = filters;
    }
    group.finish();
    Some(group)
  }

  /// The element a `mask` property names: the `mask-image` layer that is a `url()` to a fragment.
  fn mask_reference(&self, style: &ComputedStyle) -> Option<usize> {
    let images = style.misc2_data.mask_image.as_ref()?;
    let BackgroundImage::Url(url) = images.first()? else {
      return None;
    };

    self.document.last_ids.get(url.strip_prefix('#')?).copied()
  }
}

impl Scope {
  fn root(view_box: Rect<f32>) -> Self {
    Self {
      parent_clip_path: None,
      parent_markers: Vec::new(),
      context_paints: None,
      view_box,
      use_size: (None, None),
    }
  }
}
