//! The seam between deciding what to paint and painting it.

mod background;
mod border;
mod box_side;
mod content;
mod control;
mod decoration;
mod outline;
mod replaced;
mod shadow;
mod snapped_box;
mod table;
#[cfg(test)]
pub(crate) use table::COLUMN_BACKGROUND_SECTION_VISITS;
mod text;
mod text_clip;

pub use self::{
  background::{BackgroundClipArea, BoxBackground, MaskPaint, MaskStroke},
  border::BoxBorderPainter,
  content::{OwnContent, PaintedInline},
  outline::{InlineOutlines, PendingOutline},
  replaced::ReplacedContent,
  shadow::ShadowShape,
  snapped_box::SnappedBox,
  table::{CellArea, CellBackground, ColumnBackground, TableDecorations, paint_collapsed_borders},
  text::{GlyphDevice, GlyphFill, InlineLines, LineItem, StripBackground},
  text_clip::TextClip,
};

use crate::{
  context::BoxStyle,
  error::Result,
  geometry::{ComputedLayout, PathCommand, Point, Rect, Size},
  layout::{
    border::{BorderDash, BorderProperties},
    clip::push_ellipse,
    decoration::{ClipBox, ContourOrigin, OutlineGeometry},
    tree::{BoxId, BoxRef, LayoutResults, StitchedFragment},
  },
  path::{Stroke, StrokeDash},
  scene::NodePaint,
  shadow::SizedShadow,
  style::{Affine, BoxShadow, Color, FillRule, LineCap, Overflow, SpacePair},
};

/// How far a layer's paint can reach: a rectangle of `size` at the origin under `transform`, as
/// Skia's `saveLayer` bounds.
#[derive(Debug, Clone, Copy)]
pub struct LayerBounds {
  /// The rectangle's size.
  pub size: Size<f32>,
  /// Where the rectangle sits.
  pub transform: Affine,
}

/// A distance far enough out that an edge placed there never shows, for a clip that is unbounded on
/// some side.
pub const UNBOUNDED: f32 = 1.0e6;

/// A closed shape to fill, in the coordinate space of the box that owns it.
#[derive(Debug, Clone)]
pub enum FillShape {
  /// An axis-aligned rectangle at the box origin.
  Rect(Size<f32>),
  /// A rectangle whose corners come from `border`.
  RoundedRect {
    /// The corner geometry.
    border: BorderProperties,
    /// The rectangle's size.
    size: Size<f32>,
    /// Where the rectangle sits inside the box.
    offset: Point<f32>,
  },
  /// An axis-aligned ellipse.
  Ellipse {
    /// The centre.
    center: Point<f32>,
    /// The horizontal and vertical radii.
    radius: SpacePair<f32>,
  },
  /// A region inset from a border box whose corners are not all round, its corners following the
  /// border box's.
  Contoured(ClipBox),
  /// Anything else.
  Path {
    /// The path.
    commands: Vec<PathCommand>,
    /// How to decide what lies inside the path.
    rule: FillRule,
  },
}

impl FillShape {
  /// The shape as path commands, for a backend that only draws paths.
  pub fn to_commands(&self) -> Vec<PathCommand> {
    let mut commands = Vec::with_capacity(BorderProperties::PATH_COMMANDS_AMOUNT * 2);

    match self {
      Self::Rect(size) => {
        BorderProperties::default().append_mask_commands(&mut commands, *size, Point::ZERO);
      }
      Self::RoundedRect {
        border,
        size,
        offset,
      } => border.append_mask_commands(&mut commands, *size, *offset),
      Self::Ellipse { center, radius } => push_ellipse(&mut commands, *center, *radius),
      Self::Contoured(clip) => clip.append_contour(&mut commands),
      Self::Path { commands: path, .. } => commands.extend_from_slice(path),
    }
    commands
  }

  /// How to decide what lies inside the shape.
  pub fn rule(&self) -> FillRule {
    match self {
      Self::Path { rule, .. } => *rule,
      Self::Contoured(_) => FillRule::EvenOdd,
      _ => FillRule::NonZero,
    }
  }

  /// Closed polygons with these corners, filled nonzero.
  pub(crate) fn polygons<P: IntoIterator<Item = Point<f32>>>(
    polygons: impl IntoIterator<Item = P>,
  ) -> Self {
    let commands = polygons
      .into_iter()
      .flat_map(|corners| {
        corners
          .into_iter()
          .enumerate()
          .map(|(index, corner)| {
            if index == 0 {
              PathCommand::MoveTo(corner)
            } else {
              PathCommand::LineTo(corner)
            }
          })
          .chain([PathCommand::Close])
      })
      .collect();

    Self::Path {
      commands,
      rule: FillRule::NonZero,
    }
  }

  /// The ring between the outer and inner edges of `border` on a `size` box.
  pub(crate) fn border_ring(border: &BorderProperties, size: Size<f32>) -> Self {
    let mut commands = Vec::with_capacity(BorderProperties::PATH_COMMANDS_AMOUNT * 2);

    border.append_border_ring_commands(&mut commands, size);
    Self::Path {
      commands,
      rule: FillRule::EvenOdd,
    }
  }
}

/// Approximate: inset radii that no longer fit the region scale to fit it again, where Blink's
/// `RoundedInnerRectClipper` clips each corner with its own radius.
impl From<ClipBox> for FillShape {
  fn from(clip: ClipBox) -> Self {
    if clip.follows_origin() {
      return Self::Contoured(clip);
    }

    Self::RoundedRect {
      border: clip.border,
      size: clip.size,
      offset: clip.offset,
    }
  }
}

/// A box's layout, its border-box top-left at `origin`.
#[derive(Debug, Clone, Copy)]
pub struct BoxFrame {
  /// The box's layout.
  pub layout: ComputedLayout,
  /// The border-box top-left.
  pub origin: Point<f32>,
}

impl BoxFrame {
  /// Places `layout` at `origin`.
  pub fn new(layout: ComputedLayout, origin: Point<f32>) -> Self {
    Self { layout, origin }
  }

  /// Moves the origin by `offset`.
  pub fn shifted(self, offset: Point<f32>) -> Self {
    Self {
      origin: self.origin + offset,
      ..self
    }
  }

  /// The translation to the origin.
  pub fn translation(self) -> Affine {
    Affine::translation(self.origin.x, self.origin.y)
  }

  /// Moves a border-box-relative transform to the origin's space.
  pub fn place(self, transform: Affine) -> Affine {
    Affine {
      x: transform.x + self.origin.x,
      y: transform.y + self.origin.y,
      ..transform
    }
  }
}

/// What a box's `overflow` clips its content to, pixel-snapped as Blink's `ToSnappedClipRect`
/// and `PixelSnappedContouredInnerBorder` snap an overflow clip.
pub enum OverflowClip {
  /// The rounded padding box. A corner radius clips both axes, whatever each axis asks for.
  Rounded(Box<ClipBox>),
  /// The padding box on each axis that clips, the other axis left unbounded, relative to the
  /// border box.
  Axes(Rect<f32>),
}

impl OverflowClip {
  /// Printing slices monolithic descendants visually. A child can therefore paint into
  /// any fragment's padding box, even when each fragment clones its own border.
  pub(crate) fn for_fragment(
    context: &BoxStyle,
    results: &LayoutResults,
    node: BoxId,
    index: usize,
    paint_offset: Point<f32>,
  ) -> Result<Option<(FillShape, Point<f32>)>> {
    let fragment = results.stitched_fragment(node, index)?;
    let offset = Point::new(0.0, fragment.block_offset());
    let origin = paint_offset - offset;
    let Some(clip) = Self::of(context, fragment.stitched(), origin) else {
      return Ok(None);
    };
    #[cfg(feature = "fragmentation")]
    if fragment.has_multiple_fragments
      && context.style.box_data.box_decoration_break == crate::style::BoxDecorationBreak::Clone
      && (matches!(clip, Self::Rounded(_))
        || (context.style.resolve_overflows().y != Overflow::Visible
          && (fragment.stitched.border.top != 0.0 || fragment.stitched.border.bottom != 0.0)))
    {
      let mut commands = Vec::new();
      let mut position = Point::ZERO;
      for part in results.fragments(node) {
        if let Some(clip) = Self::of(context, part.layout, origin + position) {
          let (shape, inset) = clip.shape();
          commands.extend(
            shape
              .to_commands()
              .into_iter()
              .map(|command| command.map_points(|point| point + inset + position)),
          );
        }
        let Some(next) = part.continuation_offset() else {
          break;
        };
        position.y = next;
      }
      return Ok(Some((
        FillShape::Path {
          commands,
          rule: FillRule::NonZero,
        },
        Point::ZERO - offset,
      )));
    }
    let (shape, inset) = clip.shape();
    Ok(Some((shape, inset - offset)))
  }

  /// The clip as a shape in the border box, with where the shape's origin sits.
  pub fn shape(self) -> (FillShape, Point<f32>) {
    match self {
      Self::Rounded(clip) => ((*clip).into(), Point::ZERO),
      Self::Axes(edges) => (
        FillShape::Rect(Size {
          width: edges.right - edges.left,
          height: edges.bottom - edges.top,
        }),
        edges.top_left(),
      ),
    }
  }

  /// What the box at `layout`, its border box at `paint_offset`, clips its content to, or `None`
  /// when it clips nothing.
  pub fn of(context: &BoxStyle, layout: ComputedLayout, paint_offset: Point<f32>) -> Option<Self> {
    let overflow = context.style.resolve_overflows();

    if !overflow.should_clip_content() {
      return None;
    }

    let border = BorderProperties::from_context(context, layout.size, layout.border);
    let snapped = SnappedBox::new(paint_offset, layout.size);

    if !border.is_zero() {
      let (offset, size) = snapped.contoured_inset(layout.border, false);
      let padding_box = ClipBox::padding_box(border, layout);

      return Some(Self::Rounded(Box::new(ClipBox {
        offset: offset + snapped.offset(),
        size,
        origin: padding_box.origin.map(|origin| ContourOrigin {
          size: snapped.size(),
          offset: snapped.offset(),
          ..origin
        }),
        ..padding_box
      })));
    }

    let (offset, size) = snapped.inset(layout.border);
    let offset = offset + snapped.offset();
    let (left, right) = if overflow.x == Overflow::Visible {
      (-UNBOUNDED, layout.size.width + UNBOUNDED)
    } else {
      (offset.x, offset.x + size.width)
    };
    let (top, bottom) = if overflow.y == Overflow::Visible {
      (-UNBOUNDED, layout.size.height + UNBOUNDED)
    } else {
      (offset.y, offset.y + size.height)
    };

    Some(Self::Axes(Rect {
      left,
      top,
      right,
      bottom,
    }))
  }
}

/// What a draw paints for its box, so a device that records draws can name them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintRole {
  /// `background-color` and `background-image`.
  Background,
  /// `border`.
  Border,
  /// `box-shadow`.
  BoxShadow,
  /// `outline`.
  Outline,
  /// A replaced element's image.
  Image,
  /// Glyphs.
  Text,
  /// `text-shadow`.
  TextShadow,
  /// `text-decoration` lines.
  TextDecoration,
  /// An inline element's background.
  InlineBackground,
}

/// What a backend has to be able to do for the shared painting code to drive it.
pub trait PaintDevice {
  /// Names what the draws that follow paint. Only a device that records draws needs it.
  fn set_role(&mut self, _role: PaintRole) {}

  /// Maps the space draws are placed in onto the output's pixels.
  fn transform(&self) -> Affine;

  /// The part of `transform`'s space that a draw can show in, `None` where nothing shows.
  fn visible_area(&self, transform: Affine) -> Option<Rect<f32>>;

  /// Fills `shape` under `transform`, with a single colour.
  fn fill_shape(&mut self, shape: &FillShape, color: Color, transform: Affine);

  /// Strokes `shape` under `transform`.
  fn stroke_shape(&mut self, _shape: &FillShape, _stroke: &StrokeStyle, _transform: Affine) {}

  /// Clips later draws to `shape` under `transform`, until the matching [`PaintDevice::pop_clip`].
  fn push_clip(&mut self, shape: &FillShape, transform: Affine);

  /// Clips later draws to everything outside `shape` under `transform`, until the matching
  /// [`PaintDevice::pop_clip`].
  fn push_clip_out(&mut self, shape: &FillShape, transform: Affine);

  /// Clips later draws to `shape` without antialiasing until [`PaintDevice::pop_clip`].
  fn push_aliased_clip(&mut self, shape: &FillShape, transform: Affine) {
    self.push_clip(shape, transform);
  }

  /// Clips later draws to everything outside `shape` under `transform`, keeping only the pixels
  /// whose centres fall outside, until the matching [`PaintDevice::pop_clip`].
  fn push_aliased_clip_out(&mut self, shape: &FillShape, transform: Affine) {
    self.push_clip_out(shape, transform);
  }

  /// Removes the most recent clip.
  fn pop_clip(&mut self);

  /// Paints `content` only where `border` paints on a box of `size` at `origin`, as a `DstIn`
  /// layer keeps it, for `background-clip: border-area`.
  fn with_border_mask(
    &mut self,
    border: &BorderProperties,
    size: Size<f32>,
    origin: Point<f32>,
    content: impl FnOnce(&mut Self),
  ) where
    Self: Sized;

  /// Draws what follows into a layer that composites at `opacity` on the matching
  /// [`PaintDevice::end_layer`], reaching no further than `bounds` when given.
  fn begin_layer(&mut self, opacity: f32, bounds: Option<LayerBounds>);

  /// Composites the most recent layer.
  fn end_layer(&mut self);

  /// Fills `shape` moved by `shadow`'s offset, in its colour, blurred by a Gaussian whose standard
  /// deviation is half its blur radius, as a CSS shadow blurs.
  fn fill_shadow(&mut self, shape: &ShadowShape, shadow: &SizedShadow, transform: Affine);
}

/// The part of `transform`'s space that lands on a page of `page` pixels, or near enough for a filter
/// to move it there: twice its longer side around it. `None` where `transform` has no inverse.
pub fn page_area(page: Size<f32>, transform: Affine) -> Option<Rect<f32>> {
  let reach = 2.0 * page.width.max(page.height);

  Rect::from_ltrb(-reach, -reach, page.width + reach, page.height + reach)?
    .transformed(transform.skia_invert()?)
}

/// How to stroke a shape.
pub struct StrokeStyle {
  /// The stroke colour.
  pub color: Color,
  /// The stroke width.
  pub width: f32,
  /// Dash and gap lengths, when the stroke is dashed or dotted.
  pub dash: Option<[f32; 2]>,
  /// Whether the dashes have round caps, which is how `dotted` draws.
  pub round_cap: bool,
}

/// The outline a stroke draws: its width, its caps, and its dashes from the start.
impl From<&StrokeStyle> for Stroke {
  fn from(style: &StrokeStyle) -> Self {
    Stroke {
      width: style.width,
      line_cap: if style.round_cap {
        LineCap::Round
      } else {
        LineCap::Butt
      },
      dash: style
        .dash
        .and_then(|intervals| StrokeDash::new(intervals.into(), 0.0)),
      ..Stroke::default()
    }
  }
}

impl StrokeStyle {
  /// A border or outline stroke in `color`, dashed as `dash` says.
  pub fn border(color: Color, width: f32, dash: Option<BorderDash>) -> Self {
    Self {
      color,
      width,
      dash: dash.map(|dash| dash.intervals),
      round_cap: dash.is_some_and(|dash| dash.round_cap),
    }
  }
}

/// A box's `box-shadow` layers, split by where they fall.
#[derive(Default, Clone)]
pub struct BoxShadows {
  /// Shadows inside the box.
  pub inset: Vec<SizedShadow>,
  /// Shadows outside it.
  pub outer: Vec<SizedShadow>,
}

/// Everything a backend needs to paint one box, decided once.
pub struct BoxPainter<'c> {
  context: &'c BoxStyle,
  /// The fragment it paints, placed in its box's fragments stitched together.
  fragment: StitchedFragment,
  border: BorderProperties,
  /// The border box its decorations paint in.
  snapped: SnappedBox,
  /// The root element's box, when it paints the canvas.
  root: Option<StitchedFragment>,
}

impl<'c> BoxPainter<'c> {
  /// Prepares the box at `layout` for painting.
  pub fn new(context: &'c BoxStyle, layout: ComputedLayout) -> Self {
    Self::of_fragment(context, StitchedFragment::unbroken(layout))
  }

  /// Prepares the fragment `paint` paints, from `results`, for painting in `context`.
  pub fn of(results: &LayoutResults, paint: &NodePaint, context: &'c BoxStyle) -> Result<Self> {
    Ok(Self::of_fragment(
      context,
      paint.stitched_fragment(results)?,
    ))
  }

  /// Prepares `fragment`, placed among its box's fragments, for painting.
  pub fn of_fragment(context: &'c BoxStyle, fragment: StitchedFragment) -> Self {
    let layout = fragment.layout;

    Self {
      context,
      fragment,
      border: BorderProperties::from_context(context, layout.size, layout.border),
      snapped: SnappedBox::new(layout.location, layout.size),
      root: None,
    }
  }

  /// Prepares the canvas `paint` covers for painting the background `root`, the root element's node,
  /// gives it. `None` when `paint` paints no canvas.
  pub fn of_canvas(paint: &NodePaint, root: BoxRef<'c>) -> Option<Self> {
    let context = &root.canvas_background()?.get().context;
    let canvas = paint.canvas?;
    let layout = canvas.layout(paint.paint_offset);

    Some(Self {
      context,
      fragment: StitchedFragment::unbroken(layout),
      border: BorderProperties::default(),
      snapped: SnappedBox::new(layout.location, layout.size),
      root: Some(canvas.root),
    })
  }

  /// Paints the page background on a larger canvas, keeping the page as its positioning area.
  /// <https://drafts.csswg.org/css-page-3/#painting>
  pub fn page_canvas(&self, outset: f32) -> Self {
    let mut layout = self.layout();
    layout.location = layout.location - Point::new(outset, outset);
    layout.size = layout.size.map(|side| side + 2.0 * outset);
    Self {
      root: Some(self.fragment),
      ..Self::new(self.context, layout)
    }
  }

  /// The pixel-snapped border box the box's decorations paint in.
  pub fn snapped(&self) -> &SnappedBox {
    &self.snapped
  }

  /// The context the box paints in.
  pub fn context(&self) -> &'c BoxStyle {
    self.context
  }

  /// The layout of the box it paints.
  pub fn layout(&self) -> ComputedLayout {
    self.fragment.layout
  }

  /// The box's border geometry, corners included.
  pub fn border(&self) -> &BorderProperties {
    &self.border
  }

  /// The area the box clips its background to, per `background-clip`, relative to the snapped
  /// border box.
  pub fn background_clip(&self) -> BackgroundClipArea {
    BackgroundClipArea::new(self.context, self.layout(), self.border, &self.snapped)
  }

  /// The box's background, resolved.
  pub fn background(&self) -> BoxBackground<'c> {
    if let Some(root) = self.root {
      return BoxBackground::canvas(self.context, self.layout(), root);
    }

    BoxBackground::of_fragment(
      self.context,
      self.fragment,
      self.border,
      self.layout().location,
    )
  }

  /// Paints `background-color`.
  pub fn background_color<D: PaintDevice>(&self, origin: Point<f32>, device: &mut D) {
    let color = self
      .context
      .style
      .background_data
      .background_color
      .resolve(self.context.current_color());

    if color.is_fully_transparent() {
      return;
    }

    let color = color.to_rgba8();
    let clip = self.background_clip();
    let size = self.snapped.size();
    let Some(shape) = clip.shape(size) else {
      return;
    };
    let origin = origin + self.snapped.offset();
    let at = Affine::translation(origin.x, origin.y);

    device.set_role(PaintRole::Background);
    match clip.border_mask() {
      Some(mask) => device.with_border_mask(&mask, size, origin, |device| {
        device.fill_shape(&FillShape::Rect(size), color, at);
      }),
      None => device.fill_shape(&shape, color, at),
    }
  }

  /// The box's `box-shadow` layers, resolved and split into the ones that fall inside the box and
  /// the ones outside it.
  pub fn shadows(&self) -> BoxShadows {
    let Some(shadows) = self.context.style.misc1_data.box_shadow.as_deref() else {
      return BoxShadows::default();
    };
    let resolve = |shadow: &BoxShadow| SizedShadow::from_box_shadow(shadow, self.context);
    let visible = |shadow: &SizedShadow| shadow.color.0[3] != 0 && !shadow.is_fully_obscured();

    BoxShadows {
      inset: shadows
        .iter()
        .filter(|shadow| shadow.inset)
        .map(resolve)
        .filter(visible)
        .collect(),
      outer: shadows
        .iter()
        .filter(|shadow| !shadow.inset)
        .map(resolve)
        .filter(visible)
        .collect(),
    }
  }

  /// Paints the box's `border` at `origin`, or the form control the box is.
  pub fn paint_border(&self, origin: Point<f32>, device: &mut dyn PaintDevice) {
    let control = self.context.control;

    device.set_role(PaintRole::Border);
    if let Some(control) = control.filter(|&control| self.is_themed(control)) {
      self.paint_themed_control(control, origin, device);
      return;
    }

    BoxBorderPainter::new(&self.border, self.snapped.size())
      .paint(origin + self.snapped.offset(), device);
    if let Some(control) = control {
      self.paint_plain_control(control, origin, device);
    }
  }

  /// The `clip-path` shape the box and its descendants clip to, or `None` when it has none or the
  /// shape cannot resolve.
  pub fn clip_path(&self) -> Option<FillShape> {
    let style = &self.context.style;

    style.misc1_data.clip_path.as_ref()?.fill_shape(
      self.context,
      self.layout().size,
      style.misc_inherited_data.clip_rule,
    )
  }

  /// Paints the box's shadows, background, through `text_clip` when it has one, and border, as
  /// its part in a table, if any, paints them.
  pub fn paint_decorations<D: PaintDevice>(
    &self,
    origin: Point<f32>,
    text_clip: Option<&TextClip>,
    table: &TableDecorations,
    device: &mut D,
    background: &mut impl FnMut(&mut D, &BoxPainter<'_>, Point<f32>, Option<&TextClip>) -> Result<()>,
  ) -> Result<()> {
    match table {
      TableDecorations::None => self.paint_box(origin, text_clip, true, device, background),
      TableDecorations::Cell {
        paints_border,
        clip,
      } => {
        if let Some(cell) = clip {
          let at = origin + cell.offset;
          device.push_clip(&FillShape::Rect(cell.size), Affine::translation(at.x, at.y));
        }
        let result = self.paint_box(origin, text_clip, *paints_border, device, background);
        if clip.is_some() {
          device.pop_clip();
        }
        result
      }
      TableDecorations::Table {
        grid,
        grid_offset,
        paints_border,
        columns,
      } => {
        BoxPainter::of_fragment(self.context, *grid).paint_box(
          origin + *grid_offset,
          text_clip,
          *paints_border,
          device,
          background,
        )?;
        for column in columns {
          self.paint_cells(
            &column.node.context,
            origin,
            &column.cells,
            device,
            background,
          )?;
        }
        Ok(())
      }
      TableDecorations::Part { cells } => {
        self.paint_normal_box_shadows(origin, device);
        self.paint_cells(self.context, origin, cells, device, background)?;
        self.paint_inset_box_shadows(origin, device);
        Ok(())
      }
    }
  }

  /// Paints the box's outer shadows, background, inset shadows, and optionally its border.
  fn paint_box<D: PaintDevice>(
    &self,
    origin: Point<f32>,
    text_clip: Option<&TextClip>,
    paints_border: bool,
    device: &mut D,
    background: &mut impl FnMut(&mut D, &BoxPainter<'_>, Point<f32>, Option<&TextClip>) -> Result<()>,
  ) -> Result<()> {
    self.paint_normal_box_shadows(origin, device);
    background(device, self, origin, text_clip)?;
    self.paint_inset_box_shadows(origin, device);
    if paints_border {
      self.paint_border(origin, device);
    }
    Ok(())
  }

  /// Paints the background of `context`, a table part, over each cell's area clipped to its cell.
  fn paint_cells<D: PaintDevice>(
    &self,
    context: &BoxStyle,
    origin: Point<f32>,
    cells: &[CellBackground],
    device: &mut D,
    background: &mut impl FnMut(&mut D, &BoxPainter<'_>, Point<f32>, Option<&TextClip>) -> Result<()>,
  ) -> Result<()> {
    let location = self.layout().location;
    for &CellBackground { cell, area } in cells {
      let at = origin + cell.offset;
      let layout = ComputedLayout::new(
        location + area.offset,
        area.size,
        Default::default(),
        Default::default(),
      );
      device.push_clip(&FillShape::Rect(cell.size), Affine::translation(at.x, at.y));
      let result = background(
        device,
        &BoxPainter::new(context, layout),
        origin + area.offset,
        None,
      );
      device.pop_clip();
      result?;
    }
    Ok(())
  }

  /// The outline the box paints, or `None` when it paints none.
  pub fn outline(&self) -> Option<OutlineGeometry> {
    if !self.context.style.is_visible() {
      return None;
    }

    OutlineGeometry::painted(self.context, self.snapped.size())
  }
}
