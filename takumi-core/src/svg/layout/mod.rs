//! Lays an SVG document out to drawing ops, after Blink's `LayoutSVGRoot`.

mod budget;
mod clip_mask;
#[cfg(feature = "svg-raster")]
mod filter;
mod image;
mod marker;
mod ops;
mod paint;
mod paint_server;
mod shape;
mod text;
mod view_box;
mod viewport;

#[cfg(feature = "svg-raster")]
use std::sync::Arc;
use std::{cell::RefCell, rc::Rc};

use cssparser::Parser;
use rustc_hash::FxHashMap;

use self::{
  budget::Budget,
  image::ImageContent,
  ops::{OpList, bound_layers, is_identity},
  paint::ContextPaints,
  paint_server::{Inherited, Server},
  view_box::PreserveAspectRatio,
};
use super::{
  SvgDocument, SvgHost, Targets,
  element::SvgElementKind,
  length::{LengthAxis, SvgLengthContext},
  style::StyleResolver,
};
use crate::{
  budget::SVG_PAINTED,
  context::BoxStyle,
  geometry::{PathCommand, Rect, Size},
  input::Nesting,
  resources::{
    font::FontsSnapshot,
    image::{SvgFill, SvgGradientStop, SvgOp, SvgOpPaint},
    svg_size::ViewBox,
  },
  style::{
    Affine, BackgroundImage, BasicShape, BlendMode, Color, ColorInput, ComputedStyle, Display,
    HostReads, Isolation, Length, SizingContext, SvgResource,
  },
};
#[cfg(feature = "svg-raster")]
use crate::{resources::image::SvgFilters, svg::filter::SvgFilter};

/// An element with the style it resolved to.
#[derive(Clone)]
struct Styled {
  index: usize,
  kind: SvgElementKind,
  context: BoxStyle,
}

impl Styled {
  fn style(&self) -> &ComputedStyle {
    &self.context.style
  }

  fn sizing(&self) -> &SizingContext {
    self.context.cascade_sizing()
  }
}

/// The union of the outlines an element lays out, drawn or not, in the space around it. None when
/// it lays out nothing.
type Bounds = Option<Rect<f32>>;

fn joined(first: Bounds, second: Bounds) -> Bounds {
  match (first, second) {
    (Some(first), Some(second)) => Some(first.union(&second)),
    (first, second) => first.or(second),
  }
}

/// What a length or a coordinate system is relative to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Units {
  UserSpaceOnUse,
  ObjectBoundingBox,
}

/// What a subtree is laid out within.
#[derive(Clone, Copy)]
struct Scope<'s> {
  /// Whether this subtree defines a clip, with black fill and no stroke.
  in_clip_path: bool,
  /// The fill and stroke of the `use` element or marked shape, for `context-fill` and
  /// `context-stroke`.
  context_paints: Option<&'s ContextPaints>,
  /// The nearest viewport, which percentages are of.
  view_box: Rect<f32>,
  /// The size a `use` element gives the `svg` it references.
  use_size: (Option<f32>, Option<f32>),
  /// The transform from the space of the subtree to the canvas, or to the edge of the resource it
  /// belongs to.
  to_canvas: Affine,
}

/// Lays one document out.
pub(super) struct SvgLayout<'a> {
  document: &'a SvgDocument,
  styles: StyleResolver<'a, 'a>,
  /// What the document draws so far.
  ops: Vec<SvgOp>,
  /// The bounds of the shapes on the canvas.
  extent: Bounds,
  /// The clip paths and masks laid out, by element and the viewport their percentages resolved
  /// against.
  resources: FxHashMap<(usize, [u32; 4]), Rc<OpList>>,
  /// Whether the clip path or mask being laid out depends on the box of the content it applies to.
  read_object_box: bool,
  /// Whether a paint of the `use` being laid out waits for its bounding box.
  awaits_use_box: bool,
  /// The bounding box of the last `use` whose content paints in units of it, by the element it
  /// instantiates.
  use_boxes: FxHashMap<usize, Bounds>,
  /// The filters in user units, by element and the viewport their percentages resolved against.
  #[cfg(feature = "svg-raster")]
  filters: FxHashMap<(usize, [u32; 4]), Arc<SvgFilter>>,
  #[cfg(feature = "svg-raster")]
  draw_filter_images: bool,
  /// The paint servers laid out, by element and the viewport their percentages resolved against.
  servers: FxHashMap<(usize, [u32; 4]), Rc<Server>>,
  /// Which element of its `href` chain hands an element what it lacks, none where the chain has none.
  href_sources: FxHashMap<(usize, Inherited), Option<usize>>,
  /// The stops of the gradients laid out so far, by the element that holds them.
  gradient_stops: FxHashMap<usize, Rc<[SvgGradientStop]>>,
  /// The images decoded so far by the element that names them.
  images: FxHashMap<usize, Option<(ImageContent, Size<f32>)>>,
  /// The `use` elements, markers and resources being laid out, which may not contain themselves.
  active: Vec<usize>,
  /// The outlines of the shapes `textPath` elements name, by the element.
  text_paths: FxHashMap<usize, Rc<text::TextPathShape>>,
  /// The number lists of the attributes read so far, by the element and the attribute.
  number_lists: RefCell<NumberLists>,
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
  image_depth: Nesting,
  /// Whether only the [`Self::extent`] is asked for, which nothing inside an image reaches.
  measures: bool,
  /// How many more element instances may be laid out.
  budget: Budget,
  fonts: Option<&'a FontsSnapshot>,
  /// Whether the root inherits the host's `color`.
  inherits_color: bool,
}

/// The numbers of each attribute read, by its element and name, none for a list that does not parse.
type NumberLists = FxHashMap<(usize, &'static str), Option<Rc<[f32]>>>;

impl<'a> SvgLayout<'a> {
  /// A layout of `document` drawn in `host` at `viewport`, Blink's container size of an
  /// `SVGImage` or the content box of an inline `svg`, in device pixels.
  pub(super) fn new(document: &'a SvgDocument, host: SvgHost<'a>, viewport: Size<f32>) -> Self {
    Self::nested(document, host, viewport, super::IMAGES)
  }

  fn nested(
    document: &'a SvgDocument,
    host: SvgHost<'a>,
    viewport: Size<f32>,
    image_depth: Nesting,
  ) -> Self {
    Self {
      document,
      styles: StyleResolver::new(document, host, viewport),
      viewport,
      synthesizes_view_box: matches!(host, SvgHost::Image { .. }),
      zoom: match host {
        SvgHost::Image { .. } => 1.0,
        SvgHost::Inline(context) => context.zoom(),
      },
      ops: Vec::new(),
      extent: None,
      resources: FxHashMap::default(),
      read_object_box: false,
      awaits_use_box: false,
      use_boxes: FxHashMap::default(),
      #[cfg(feature = "svg-raster")]
      filters: FxHashMap::default(),
      #[cfg(feature = "svg-raster")]
      draw_filter_images: true,
      servers: FxHashMap::default(),
      href_sources: FxHashMap::default(),
      gradient_stops: FxHashMap::default(),
      images: FxHashMap::default(),
      text_paths: FxHashMap::default(),
      number_lists: RefCell::default(),
      position_lists: FxHashMap::default(),
      active: Vec::new(),
      image_depth,
      measures: false,
      budget: Budget::default(),
      fonts: host.fonts(),
      inherits_color: !matches!(
        host,
        SvgHost::Image {
          current_color: None,
          ..
        }
      ),
    }
  }

  /// The ops of the document and what they read from the host, none when its root cannot be laid
  /// out and empty ops when it outgrows the budget.
  pub(super) fn layout(mut self) -> Option<(Vec<SvgOp>, HostReads, u64)> {
    let result = self.layout_root();

    self
      .budget
      .report(self.styles.root_context().resources.warnings());
    result?;

    let reads = self.host_reads();
    // A document that outgrows the budget draws nothing.
    let Some(left) = self.budget.left_painted() else {
      return Some((Vec::new(), reads, 0));
    };

    bound_layers(&mut self.ops);
    Some((self.ops, reads, SVG_PAINTED - left as u64))
  }

  /// What the layout has read from the host so far, its styles' font metrics included.
  fn host_reads(&self) -> HostReads {
    let reads = self.styles.host_reads();

    HostReads {
      color: self.inherits_color && reads.color,
      ..reads
    }
  }

  /// `color` in the context of `styled`.
  /// Approximate: a colour reading a `currentColor` equal to the host's counts as a read of the
  /// host's.
  fn resolve_color(&self, styled: &Styled, color: &ColorInput) -> Color {
    if color.reads_current_color()
      && styled.context.current_color() == self.styles.root_context().current_color()
    {
      self.read(HostReads {
        color: true,
        ..HostReads::default()
      });
    }

    color.resolve(styled.context.current_color()).to_rgba8()
  }

  fn read(&self, reads: HostReads) {
    self
      .styles
      .root_context()
      .cascade_sizing()
      .note_host_reads(reads);
  }

  /// Draws the document as Blink's `LayoutSVGRoot` lays it out, none when its root has no size.
  fn layout_root(&mut self) -> Option<()> {
    let canvas = Size::new(
      self.viewport.width / self.zoom,
      self.viewport.height / self.zoom,
    );
    let parent_context = self.styles.root_context().clone();
    let root = self.styled(0, &parent_context);
    let (view_box, aspect) = match self.view_box(0) {
      Some((view_box, aspect)) => (view_box, aspect),
      // Blink's `SVGSVGElement::CurrentPreserveAspectRatio` stretches a synthesized view box.
      None if self.synthesizes_view_box => (
        ViewBox::of(self.synthesized_view_box_size()),
        PreserveAspectRatio::NONE,
      ),
      None => (ViewBox::of(canvas), PreserveAspectRatio::default()),
    };
    let scope = Scope {
      in_clip_path: false,
      context_paints: None,
      view_box: view_box.rect()?,
      use_size: (None, None),
      to_canvas: Affine::IDENTITY,
    };

    if !self.is_visible_element(&root, &scope) {
      return Some(());
    }

    let (background, opacity) = self
      .resolve_color(&root, &root.style().background_data.background_color)
      .split_alpha();

    // The root's background propagates to the canvas, which the viewport covers.
    if opacity > 0.0 {
      let rect = ViewBox::of(self.viewport).rect()?;

      self.reach(rect, &scope);
      self.push(SvgOp::Draw {
        path: PathCommand::rectangle(0.0, 0.0, rect.width(), rect.height()),
        fill: Some(SvgFill {
          paint: SvgOpPaint::Color(background),
          opacity,
          evenodd: false,
        }),
        stroke: None,
        anti_alias: true,
        rect: true,
      });
    }

    let transform = Affine::scale(self.zoom, self.zoom) * view_box.to_transform(aspect, canvas);

    self.layer(transform, None, &scope, |layout, scope| {
      layout.convert_element(0, &parent_context, scope)
    });
    Some(())
  }

  /// Notes that a shape covers `bounds` of the space of `scope`.
  fn reach(&mut self, bounds: Rect<f32>, scope: &Scope) {
    self.extent = joined(self.extent, bounds.transformed(scope.to_canvas));
  }

  /// The `viewBox` of the element and how it fits a viewport.
  fn view_box(&self, index: usize) -> Option<(ViewBox, PreserveAspectRatio)> {
    let view_box = ViewBox::parse(self.attribute(index, "viewBox")?)?;

    Some((view_box, self.aspect_ratio(index)))
  }

  fn aspect_ratio(&self, index: usize) -> PreserveAspectRatio {
    self
      .attribute(index, "preserveAspectRatio")
      .and_then(PreserveAspectRatio::parse)
      .unwrap_or_default()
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

  /// Only a relative dimension without a viewBox needs the bounds of the content.
  pub(super) fn canvas_size(
    document: &'a SvgDocument,
    host: SvgHost<'a>,
    image_depth: Nesting,
  ) -> Size<f32> {
    let declared = document.declared_size();
    let relative = |name| {
      document
        .root
        .attribute(name)
        .and_then(Length::from_svg_attribute)
        .is_none_or(|length| matches!(length, Length::Percentage(_)))
    };
    if !(relative("width") || relative("height"))
      || document
        .root
        .attribute("viewBox")
        .and_then(ViewBox::parse)
        .is_some()
    {
      return declared;
    }
    let mut layout = Self::nested(document, host, declared, image_depth);

    layout.measures = true;
    let result = layout.layout_root();

    layout
      .budget
      .report(layout.styles.root_context().resources.warnings());
    result
      .and(layout.extent)
      .filter(|bounds| bounds.right > 0.0 && bounds.bottom > 0.0)
      .map_or(declared, |bounds| Size::new(bounds.right, bounds.bottom))
  }

  /// One level below `parent`, none with a warning past the depth it may nest to.
  fn descend(&self, parent: Nesting) -> Option<Nesting> {
    super::descend(parent, self.styles.root_context().resources.warnings())
  }

  /// Runs `f` one level deeper, none past the depth a document may nest to.
  fn deeper<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> Option<R> {
    let parent = self.budget.depth;

    self.budget.depth = self.descend(parent)?;
    let result = f(self);

    self.budget.depth = parent;
    Some(result)
  }

  /// Runs `f` unless the element at `index` is already being laid out, which would recurse.
  fn guarded<R>(&mut self, index: usize, f: impl FnOnce(&mut Self) -> R) -> Option<R> {
    if self.active.contains(&index) {
      return None;
    }

    self.active.push(index);

    let result = self.deeper(f);

    self.active.pop();
    result
  }

  fn styled(&self, index: usize, parent: &BoxStyle) -> Styled {
    Styled {
      index,
      kind: self.document.elements[index].kind,
      context: self.styles.resolve(index, parent),
    }
  }

  /// The element styled where it stands in the document.
  fn styled_in_place(&mut self, index: usize) -> Styled {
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
  /// `SVGNumberList::SetValueAsString` clears the list on an error. However many elements reference
  /// the one at `index`, its text is read once.
  fn number_list(&self, index: usize, name: &'static str) -> Option<Rc<[f32]>> {
    if let Some(list) = self.number_lists.borrow().get(&(index, name)) {
      return list.clone();
    }

    let list = self.parse_number_list(index, name).map(Rc::from);

    self
      .number_lists
      .borrow_mut()
      .insert((index, name), list.clone());
    list
  }

  fn parse_number_list(&self, index: usize, name: &str) -> Option<Vec<f32>> {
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
    self
      .document
      .ids
      .get(resource.fragment()?)
      .map(|id| id.last)
  }

  /// The element an `href` attribute names.
  fn href_target(&self, index: usize) -> Option<usize> {
    self.href_ids(index).map(|ids| ids.last)
  }

  /// The first and the last element with the `id` an `href` attribute names.
  fn href_ids(&self, index: usize) -> Option<&'a Targets> {
    let fragment = self.attribute(index, "href")?.trim().strip_prefix('#')?;

    self.document.ids.get(fragment)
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
      styled.context.zoom(),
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
      styled.context.zoom(),
      scope.view_box.width(),
      scope.view_box.height(),
    );

    if x == 0.0 && y == 0.0 {
      return transform;
    }

    Affine::translation(x, y) * transform * Affine::translation(-x, -y)
  }

  /// Whether the element's `requiredExtensions` and `systemLanguage` let it render for a user who
  /// reads English, as Blink's `SVGTests::IsValid` reads them. Chrome dropped `requiredFeatures`.
  fn passes_conditions(&self, index: usize) -> bool {
    !self.has_attribute(index, "requiredExtensions")
      && self
        .attribute(index, "systemLanguage")
        .is_none_or(|languages| {
          languages.split(',').any(|language| {
            let primary = language.split('-').next().unwrap_or(language);

            primary.trim().eq_ignore_ascii_case("en")
          })
        })
  }

  fn convert_children(&mut self, index: usize, context: &BoxStyle, scope: &Scope) -> Bounds {
    let mut bounds = None;

    for child in self.document.element_children(index) {
      bounds = joined(bounds, self.convert_element(child, context, scope));
    }

    bounds
  }

  /// Draws the element at `index`, styled against `parent_context`.
  fn convert_element(&mut self, index: usize, parent_context: &BoxStyle, scope: &Scope) -> Bounds {
    let kind = self.document.elements[index].kind;

    if !kind.is_graphic()
      && (scope.in_clip_path
        || !matches!(
          kind,
          SvgElementKind::G | SvgElementKind::Switch | SvgElementKind::Svg
        ))
    {
      return None;
    }

    self
      .deeper(|layout| {
        layout.budget.spend_instance()?;

        let styled = layout.styled(index, parent_context);

        if !layout.is_visible_element(&styled, scope) {
          return None;
        }

        match kind {
          SvgElementKind::Use => return layout.convert_use(&styled, scope),
          SvgElementKind::Svg if index != 0 => return layout.convert_nested_svg(&styled, scope),
          _ => {}
        }

        let transform = layout.resolve_transform(&styled, scope);

        layout.group(&styled, scope, transform, |layout, scope| match kind {
          SvgElementKind::Line | SvgElementKind::Image if scope.in_clip_path => None,
          SvgElementKind::Image => layout.convert_image(&styled, scope),
          SvgElementKind::Text => layout.convert_text(&styled, scope),
          SvgElementKind::Svg | SvgElementKind::G => {
            layout.convert_children(index, &styled.context, scope)
          }
          // Blink's `SVGSwitchElement` draws the first child whose conditions pass.
          SvgElementKind::Switch => {
            let document = layout.document;
            let child = document.element_children(index).find(|child| {
              document.elements[*child].kind.is_instantiable() && layout.passes_conditions(*child)
            })?;

            layout.convert_element(child, &styled.context, scope)
          }
          _ => {
            let commands = layout.shape_commands(&styled, scope)?;

            layout.convert_shape(&styled, scope, commands)
          }
        })
      })
      .flatten()
  }

  /// Draws `content` in the space `transform` maps to the one of `scope`, clipped to `clip` there.
  /// Nothing stays of a layer whose content lays out nothing.
  fn layer(
    &mut self,
    transform: Affine,
    clip: Bounds,
    scope: &Scope,
    content: impl FnOnce(&mut Self, &Scope) -> Bounds,
  ) -> Bounds {
    let start = self.ops.len();
    let extent = self.extent;

    self.push_transform(transform);

    if let Some(clip) = clip {
      self.push_clip_rect(clip);
    }

    let opened = self.ops.len() - start;
    let inner = Scope {
      to_canvas: scope.to_canvas * transform,
      ..*scope
    };
    let Some(bounds) = content(self, &inner) else {
      self.ops.truncate(start);
      self.extent = extent;
      return None;
    };

    self.pop(opened);
    Some(bounds.transformed(transform).unwrap_or(bounds))
  }

  /// Draws `content` as [`Self::layer`] does, under the clip path, mask, blend mode, opacity and
  /// filters of `styled`.
  fn group(
    &mut self,
    styled: &Styled,
    scope: &Scope,
    transform: Affine,
    content: impl FnOnce(&mut Self, &Scope) -> Bounds,
  ) -> Bounds {
    self.layer(transform, None, scope, |layout, scope| {
      let start = layout.ops.len();
      let bounds = content(layout, scope);
      let effects = layout.effects(styled, scope, bounds.filter(Rect::has_area))?;
      let count = effects.len();

      layout
        .budget
        .spend_painted(effects.iter().map(ops::weight).sum())?;

      layout.ops.splice(start..start, effects);
      layout.pop(count);

      // A container that lays out nothing sits at its origin, and one without effects is none.
      let is_container = matches!(styled.kind, SvgElementKind::G | SvgElementKind::Use);

      bounds.or((count > 0 || is_container || !is_identity(transform)).then_some(Rect::ZERO))
    })
  }

  /// The layers the style of an element opens around content with `object_box`, none when one of
  /// them is invalid, which hides the content.
  fn effects(&mut self, styled: &Styled, scope: &Scope, object_box: Bounds) -> Option<Vec<SvgOp>> {
    let style = styled.style();
    let mut effects = Vec::new();
    let clip_path = match &style.misc1_data.clip_path {
      Some(BasicShape::Url(resource)) => self.reference(resource),
      _ => None,
    };
    // A `clipPath` child cannot have a mask, a filter or an opacity.
    let mask = self.mask_reference(style).filter(|_| !scope.in_clip_path);

    let read_object_box = self.read_object_box;

    for (kind, link) in [
      (SvgElementKind::ClipPath, clip_path),
      (SvgElementKind::Mask, mask),
    ] {
      if let Some(link) = link
        && !self.active.contains(&link)
      {
        let layers = self.resource(kind, link, scope, object_box)?;

        effects.extend_from_slice(&layers.ops);
      }
    }

    // The box they read is the one of this element, whatever resource it stands in.
    self.read_object_box = read_object_box;

    let opacity = if scope.in_clip_path {
      1.0
    } else {
      style.svg_data.opacity.0.clamp(0.0, 1.0)
    };
    let blend = style.misc_data.mix_blend_mode;

    if blend != BlendMode::Normal {
      effects.push(SvgOp::PushBlend {
        blend,
        bounds: None,
      });
    } else if style.misc_data.isolation == Isolation::Isolate && opacity >= 1.0 {
      effects.push(SvgOp::PushIsolation { bounds: None });
    }

    if opacity < 1.0 {
      effects.push(SvgOp::PushOpacity {
        opacity,
        bounds: None,
      });
    }

    #[cfg(feature = "svg-raster")]
    if !scope.in_clip_path {
      let filters = self.convert_filters(styled, scope, object_box)?;

      if !filters.is_empty() {
        effects.push(SvgOp::PushFilter(SvgFilters::new(filters)));
      }
    }

    Some(effects)
  }

  /// The element a `mask` property names: the `mask-image` layer that is a `url()` to a fragment.
  fn mask_reference(&self, style: &ComputedStyle) -> Option<usize> {
    let images = style.misc2_data.mask_image.as_ref()?;
    let BackgroundImage::Url(url) = images.first()? else {
      return None;
    };

    self
      .document
      .ids
      .get(url.strip_prefix('#')?)
      .map(|id| id.last)
  }
}

impl ViewBox {
  /// The box of `size` at the origin.
  fn of(size: Size<f32>) -> Self {
    Self {
      x: 0.0,
      y: 0.0,
      width: size.width,
      height: size.height,
    }
  }

  /// The box as a rect, none unless it has an area.
  fn rect(self) -> Bounds {
    Rect::positive_from_xywh(self.x, self.y, self.width, self.height)
  }
}
