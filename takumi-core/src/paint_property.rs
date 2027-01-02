//! Clip and effect trees every painted box refers to, after Blink's
//! [paint property trees](https://chromium.googlesource.com/chromium/src/+/main/third_party/blink/renderer/core/paint/README.md#paint-property-trees).
//!
//! Transforms stay accumulated on each box, so only clips and effects form trees here. A box's
//! decorations paint under its border-box state and its content under its contents state, the way
//! Blink's `PaintPropertyTreeBuilder` hands out `LocalBorderBoxProperties` and
//! `ContentsProperties`.

// The property rules follow Blink, under the notice in LICENSE-CHROMIUM.

use std::{collections::HashMap, iter::successors, rc::Rc, sync::Arc};

#[cfg(feature = "native-motion")]
use crate::style::{ProjectiveId, ProjectiveLayer};
use crate::{
  context::{BoxStyle, ResolvedStyle},
  geometry::{ComputedLayout, Point, Size},
  layout::tree::BoxId,
  painter::{BoxPainter, FillShape, SnappedBox, UNBOUNDED},
  scene::SceneBounds,
  style::{Affine, BasicShape, Clip, FillRule, Filter, Length},
};

/// A clip in [`PropertyTrees`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClipId(usize);

/// An effect in [`PropertyTrees`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectId(usize);

impl EffectId {
  /// The effect's position in its trees.
  pub fn index(self) -> usize {
    self.0
  }
}

/// A geometric clip or a filter input boundary.
#[derive(Debug, Clone)]
pub struct ClipNode {
  /// The clip this one sits inside, or `None` under the root.
  pub parent: Option<ClipId>,
  /// Where the shape sits.
  pub transform: Affine,
  /// The region.
  pub kind: ClipKind,
  /// The subtree of the box that owns the clip.
  pub owner: std::ops::Range<usize>,
}

impl ClipNode {
  /// Whether the clip cuts content off below some block offset, which an overflow clip on the
  /// inline axis alone does not: its block axis spans [`UNBOUNDED`] both ways. Approximate: it
  /// reads the box's own block axis, so a rotated clip counts as the axis it clips locally.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn clips_block_end(&self) -> bool {
    match &self.kind {
      ClipKind::Shape(shape) => match **shape {
        FillShape::Rect(size) => size.height < 1.5 * UNBOUNDED,
        _ => true,
      },
      ClipKind::ClipPath(_) | ClipKind::CssClip(_) | ClipKind::PixelMovingFilter(_) => false,
    }
  }
}

/// A geometric clip or Blink's input boundary for a pixel-moving filter.
#[derive(Debug, Clone)]
pub enum ClipKind {
  /// Clips to a geometric shape.
  Shape(Arc<FillShape>),
  /// Clips the element and its descendants to its clip-path.
  ClipPath(Arc<FillShape>),
  /// Clips the element and its descendants to its CSS 2.1 `clip: rect(...)`.
  CssClip(Arc<FillShape>),
  /// Marks a pixel-moving filter boundary without applying a geometric clip.
  PixelMovingFilter(EffectId),
}

impl ClipKind {
  /// The region it keeps, none for a filter boundary.
  pub fn shape(&self) -> Option<&FillShape> {
    match self {
      Self::Shape(shape) | Self::ClipPath(shape) | Self::CssClip(shape) => Some(shape),
      Self::PixelMovingFilter(_) => None,
    }
  }
}

/// A group composited as one, such as `opacity` or `filter`.
#[derive(Debug, Clone)]
pub struct EffectNode {
  /// Which stage the effect applies.
  pub kind: EffectKind,
  /// The effect this one composites into, or `None` under the root.
  pub parent: Option<EffectId>,
  /// The clip the group composites under, or `None` when a descendant escapes the clips the
  /// owner sits in and the group has to open outside all of them.
  pub output_clip: Option<ClipId>,
  /// The subtree of the box that owns the effect.
  pub owner: std::ops::Range<usize>,
  /// Device-space bounds of what the group paints, filters included, or `None` when unknown.
  pub bounds: Option<SceneBounds>,
  /// Device-space bounds of what the group's content paints before its filters, which cc's
  /// render surface holds, or `None` when unknown.
  pub content_bounds: Option<SceneBounds>,
}

/// Blink's separate normal, filter, and projective effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectKind {
  /// Opacity, blending, backdrop filters, and masks.
  Group,
  /// The element's foreground filter.
  Filter,
  /// A flat isolated layer composited through a 3×3 projective map (`PropertyTrees::projective`).
  #[cfg(feature = "native-motion")]
  Projective(ProjectiveId),
}

/// The clip and effect a draw paints under.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PropertyState {
  /// The innermost clip, or `None` for none.
  pub clip: Option<ClipId>,
  /// The innermost effect, or `None` for none.
  pub effect: Option<EffectId>,
}

/// The states one box paints under.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NodeProperties {
  /// For its background, border, shadows and outline.
  pub border_box: PropertyState,
  /// For its content and children.
  pub contents: PropertyState,
}

/// A box's layout, transform, and paint offset in paint-offset space.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BoxGeometry {
  pub(crate) layout: ComputedLayout,
  pub(crate) transform: Affine,
  pub(crate) paint_offset: Point<f32>,
}

impl NodeProperties {
  /// Adds the box's clip and effect stages in Blink's self and children order.
  pub(crate) fn build(
    trees: &mut PropertyTrees,
    state: PropertyState,
    subtree: &std::ops::Range<usize>,
    context: &BoxStyle,
    geometry: BoxGeometry,
    overflow_clip: Option<(FillShape, Point<f32>)>,
  ) -> Self {
    let BoxGeometry {
      layout,
      transform,
      paint_offset,
    } = geometry;
    let css_clip = if context.style.base_data.position.is_out_of_flow()
      && let Clip::Rect(sides) = &context.style.misc1_data.clip
    {
      let zoom = context.zoom();
      let [top, right, bottom, left] = [
        (0.0, &sides[0]),
        (layout.size.width, &sides[1]),
        (layout.size.height, &sides[2]),
        (0.0, &sides[3]),
      ]
      .map(|(fallback, side)| {
        if *side == Length::Auto {
          fallback
        } else {
          side.used_px(zoom, 0.0)
        }
      });
      let snapped = SnappedBox::new(paint_offset, layout.size);
      let (offset, size) = snapped.snap(
        Point { x: left, y: top },
        Size {
          width: (right - left).max(0.0),
          height: (bottom - top).max(0.0),
        },
      );
      let origin = offset + snapped.offset();

      Some(trees.add_clip(ClipNode {
        parent: state.clip,
        transform: transform * Affine::translation(origin.x, origin.y),
        kind: ClipKind::CssClip(Arc::new(FillShape::Rect(size))),
        owner: subtree.clone(),
      }))
    } else {
      state.clip
    };
    let output_clip = trees
      .clip_path(context, layout)
      .map(|shape| {
        trees.add_clip(ClipNode {
          parent: css_clip,
          transform,
          kind: ClipKind::ClipPath(shape),
          owner: subtree.clone(),
        })
      })
      .or(css_clip);
    let effect = if context.style.needs_effect_group() {
      Some(trees.add_effect(EffectNode {
        kind: EffectKind::Group,
        parent: state.effect,
        output_clip,
        owner: subtree.clone(),
        bounds: None,
        content_bounds: None,
      }))
    } else {
      state.effect
    };
    let effect = if context.style.misc1_data.filter.is_empty() {
      effect
    } else {
      Some(trees.add_effect(EffectNode {
        kind: EffectKind::Filter,
        parent: effect,
        output_clip,
        owner: subtree.clone(),
        bounds: None,
        content_bounds: None,
      }))
    };
    let input_clip = if let Some(effect) = effect
      && trees.effect(effect).kind == EffectKind::Filter
      && context
        .style
        .misc1_data
        .filter
        .iter()
        .any(Filter::moves_pixels)
    {
      Some(trees.add_clip(ClipNode {
        parent: output_clip,
        transform,
        kind: ClipKind::PixelMovingFilter(effect),
        owner: subtree.clone(),
      }))
    } else {
      output_clip
    };
    let clip = overflow_clip
      .map(|(shape, origin)| {
        trees.add_clip(ClipNode {
          parent: input_clip,
          transform: transform * Affine::translation(origin.x, origin.y),
          kind: ClipKind::Shape(Arc::new(shape)),
          owner: subtree.clone(),
        })
      })
      .or(input_clip);

    Self {
      border_box: PropertyState {
        clip: input_clip,
        effect,
      },
      contents: PropertyState { clip, effect },
    }
  }
}

/// Blink's `line_clamp_float_clip_state`: where a line-clamp container clips the floats inside it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LineClampFloatClip {
  /// The container's transform.
  pub(crate) transform: Affine,
  /// Its content box's block end, in its border box.
  pub(crate) block_end: f32,
}

impl LineClampFloatClip {
  /// The clip a line-clamp container sets up for its floats, as Blink's paint property tree builder
  /// records it: its content box's block end.
  pub(crate) fn of(
    context: &ResolvedStyle,
    layout: ComputedLayout,
    transform: Affine,
  ) -> Option<Self> {
    context.style.line_clamp().map(|_| Self {
      transform,
      block_end: layout.content_box_offset().y + layout.content_box_height(),
    })
  }

  /// Blink's `UpdateLineClampFloatClip`: `state` clipped past the block end, unbounded on every
  /// other side, for the float at `owner`.
  pub(crate) fn apply(
    self,
    trees: &mut PropertyTrees,
    state: PropertyState,
    owner: &std::ops::Range<usize>,
  ) -> PropertyState {
    let clip = trees.add_clip(ClipNode {
      parent: state.clip,
      transform: self.transform * Affine::translation(-UNBOUNDED, -UNBOUNDED),
      kind: ClipKind::Shape(Arc::new(FillShape::Rect(Size {
        width: 2.0 * UNBOUNDED,
        height: UNBOUNDED + self.block_end,
      }))),
      owner: owner.clone(),
    });

    PropertyState {
      clip: Some(clip),
      ..state
    }
  }
}

/// What an out-of-flow box takes from its containing block.
pub(crate) struct ContainerContents {
  /// The clip the containing block's contents paint under.
  pub(crate) clip: Option<ClipId>,
  /// The containing block's preorder id.
  pub(crate) node: BoxId,
  /// The containing block's fragment the scene paints, which holds the boxes hoisted to it.
  pub(crate) fragment_index: usize,
}

/// The clip and effect trees of a scene.
#[derive(Debug, Clone, Default)]
pub struct PropertyTrees {
  clips: Vec<ClipNode>,
  effects: Vec<EffectNode>,
  #[cfg(feature = "native-motion")]
  projectives: Vec<ProjectiveLayer>,
  /// The copy of each clip path under each other parent it was moved to.
  moved_paths: HashMap<(ClipId, Option<ClipId>), ClipId>,
  /// The shape of each `clip-path`, by what it resolves from.
  clip_paths: HashMap<ClipPathKey, Arc<FillShape>>,
}

/// What the shape of a `clip-path` resolves from, sizes and the zoom by their bits.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ClipPathKey {
  source: ClipPathSource,
  rule: FillRule,
  zoom: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ClipPathSource {
  /// The text of a `path()`, whose coordinates no box size changes.
  Path(Box<str>),
  /// The address of the style group that declares another shape, and the size of the box.
  Shape(usize, [u32; 2]),
}

impl PropertyTrees {
  /// The shape `context` clips a box of `layout` to, shared by the boxes that resolve it alike.
  fn clip_path(&mut self, context: &BoxStyle, layout: ComputedLayout) -> Option<Arc<FillShape>> {
    let style = &context.style;

    let source = match style.misc1_data.clip_path.as_ref()? {
      BasicShape::Path(shape) => ClipPathSource::Path(shape.path.clone()),
      _ => ClipPathSource::Shape(
        Rc::as_ptr(&style.misc1_data).addr(),
        [layout.size.width, layout.size.height].map(f32::to_bits),
      ),
    };
    let key = ClipPathKey {
      source,
      rule: style.misc_inherited_data.clip_rule,
      zoom: context.zoom().to_bits(),
    };

    if let Some(shape) = self.clip_paths.get(&key) {
      return Some(Arc::clone(shape));
    }

    let shape = Arc::new(BoxPainter::new(context, layout).clip_path()?);

    self.clip_paths.insert(key, Arc::clone(&shape));
    Some(shape)
  }

  /// Adds a clip and returns it.
  pub(crate) fn add_clip(&mut self, clip: ClipNode) -> ClipId {
    self.clips.push(clip);
    ClipId(self.clips.len() - 1)
  }

  /// Adds an effect and returns it.
  pub(crate) fn add_effect(&mut self, effect: EffectNode) -> EffectId {
    self.effects.push(effect);
    EffectId(self.effects.len() - 1)
  }

  /// The clip `id` names.
  pub fn clip(&self, id: ClipId) -> &ClipNode {
    &self.clips[id.0]
  }

  /// The effect `id` names.
  pub fn effect(&self, id: EffectId) -> &EffectNode {
    &self.effects[id.0]
  }

  /// Adds a projective layer effect node and returns its effect id.
  #[cfg(feature = "native-motion")]
  pub(crate) fn add_projective_effect(
    &mut self,
    layer: ProjectiveLayer,
    parent: Option<EffectId>,
    output_clip: Option<ClipId>,
    owner: std::ops::Range<usize>,
  ) -> EffectId {
    let pid = ProjectiveId(self.projectives.len() as u32);
    self.projectives.push(layer);
    self.add_effect(EffectNode {
      kind: EffectKind::Projective(pid),
      parent,
      output_clip,
      owner,
      bounds: None,
      content_bounds: None,
    })
  }

  /// The projective layer `id` names.
  #[cfg(feature = "native-motion")]
  pub fn projective(&self, id: ProjectiveId) -> ProjectiveLayer {
    self.projectives[id.0 as usize]
  }

  /// How many effects the trees hold.
  pub(crate) fn effect_count(&self) -> usize {
    self.effects.len()
  }

  /// Every effect, in the order they were added.
  pub(crate) fn effect_ids(&self) -> impl Iterator<Item = EffectId> + use<> {
    (0..self.effects.len()).map(EffectId)
  }

  /// Sets the bounds of the effect `id`.
  pub(crate) fn set_effect_bounds(
    &mut self,
    id: EffectId,
    bounds: Option<SceneBounds>,
    content_bounds: Option<SceneBounds>,
  ) {
    self.effects[id.0].bounds = bounds;
    self.effects[id.0].content_bounds = content_bounds;
  }

  /// Blink's `EffectCanUseCurrentClipAsOutputClip` for the effects from `effect` to `container`.
  pub(crate) fn release_escaped_effects(
    &mut self,
    effect: Option<EffectId>,
    container: &ContainerContents,
    clip: Option<ClipId>,
  ) {
    let escaped: Vec<EffectId> = self
      .effect_chain(effect)
      .take_while(|&id| !self.effect(id).owner.contains(&usize::from(container.node)))
      .filter(|&id| self.effect(id).output_clip != clip)
      .collect();

    for id in escaped {
      self.effects[id.0].output_clip = None;
    }
  }

  /// Preserves clip paths when a positioned descendant escapes overflow clips.
  pub(crate) fn positioned_clip(
    &mut self,
    current: Option<ClipId>,
    container: Option<ClipId>,
  ) -> Option<ClipId> {
    let common = self.common_clip(current, container);
    let paths: Vec<ClipId> = self
      .clip_chain(current)
      .take_while(|&id| Some(id) != common)
      .filter(|&id| {
        matches!(
          self.clip(id).kind,
          ClipKind::ClipPath(_) | ClipKind::CssClip(_)
        )
      })
      .collect();
    let mut clip = container;

    for id in paths.into_iter().rev() {
      clip = Some(if self.clip(id).parent == clip {
        id
      } else if let Some(&moved) = self.moved_paths.get(&(id, clip)) {
        moved
      } else {
        let mut node = self.clip(id).clone();
        node.parent = clip;

        let moved = self.add_clip(node);
        self.moved_paths.insert((id, clip), moved);
        moved
      });
    }

    clip
  }

  /// Whether `ancestor` is `clip` or contains it.
  fn clip_contains(&self, ancestor: Option<ClipId>, clip: Option<ClipId>) -> bool {
    let Some(ancestor) = ancestor else {
      return true;
    };

    self.clip_chain(clip).any(|id| id == ancestor)
  }

  /// The deepest clip containing both `a` and `b`.
  pub(crate) fn common_clip(&self, a: Option<ClipId>, b: Option<ClipId>) -> Option<ClipId> {
    self
      .clip_chain(a)
      .find(|&id| self.clip_contains(Some(id), b))
  }

  /// The deepest effect containing both `a` and `b`.
  pub(crate) fn common_effect(&self, a: Option<EffectId>, b: Option<EffectId>) -> Option<EffectId> {
    self
      .effect_chain(a)
      .find(|&id| self.effect_chain(b).any(|other| other == id))
  }

  /// `clip` and its ancestors, innermost first.
  pub(crate) fn clip_chain(&self, clip: Option<ClipId>) -> impl Iterator<Item = ClipId> + '_ {
    successors(clip, |&id| self.clip(id).parent)
  }

  /// `effect` and its ancestors, innermost first.
  pub(crate) fn effect_chain(
    &self,
    effect: Option<EffectId>,
  ) -> impl Iterator<Item = EffectId> + '_ {
    successors(effect, |&id| self.effect(id).parent)
  }
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use super::{ClipKind, EffectKind, NodeProperties};
  use crate::{
    context::{BoxStyle, RenderResources},
    layout::{node::Node, tree::Boxes},
    resources::font::Fonts,
    scene::{PaintItemKind, Scene, StackingContextNode},
    style::{SizingContext, StyleSheet},
    viewport::Viewport,
  };

  const STYLES: &str = r#"
    * { display: block; width: 40px; height: 40px; }
    #positioned { position: relative; }
    #clip { overflow: hidden; }
    #positioned-clip { position: relative; overflow: hidden; }
    #faded { opacity: 0.5; }
    #filtered { opacity: 0.5; filter: blur(4px); }
    #color-filtered { filter: brightness(0.5); }
    #shaped-filter { clip-path: inset(5px); filter: blur(4px); }
    #absolute { position: absolute; }
    #shaped { clip-path: inset(5px); }
  "#;

  /// Lays out `node` under [`STYLES`].
  fn scene(node: Node) -> Scene {
    let fonts = Fonts::default();
    let context = BoxStyle::root(
      RenderResources::builder()
        .fonts(fonts.snapshot())
        .stylesheet(Arc::new(
          StyleSheet::parse(STYLES).expect("stylesheet parses"),
        ))
        .build(),
      SizingContext::builder()
        .viewport(Viewport::new((200, 200)))
        .build(),
    );

    Scene::lay_out(
      Boxes::from_node(&context, node),
      Viewport::new((200, 200)),
      false,
    )
    .expect("scene builds")
  }

  /// The properties of the box at `path`.
  fn properties(scene: &Scene, path: &[usize]) -> NodeProperties {
    let paints =
      |context: &StackingContextNode| {
        context
          .root()
          .into_iter()
          .chain(context.in_paint_order().into_iter().flatten().filter_map(
            |item| match &item.kind {
              PaintItemKind::Node(node) => Some(node),
              PaintItemKind::Context(_) | PaintItemKind::CollapsedBorders(_) => None,
            },
          ))
          .find(|node| node.resolve(&scene.boxes).child_path() == path)
          .map(|node| node.properties)
      };

    scene
      .contexts
      .iter()
      .find_map(paints)
      .expect("box is painted")
  }

  fn div<const N: usize>(id: &str, children: [Node; N]) -> Node {
    Node::container(children).with_id(id)
  }

  #[test]
  fn in_flow_children_paint_under_the_overflow_clip() {
    let scene = scene(div("root", [div("clip", [div("child", [])])]));
    let clip = properties(&scene, &[0]);
    let child = properties(&scene, &[0, 0]);

    assert!(clip.contents.clip.is_some());
    assert_eq!(clip.border_box.clip, None);
    assert_eq!(child.border_box.clip, clip.contents.clip);
  }

  #[test]
  fn absolute_siblings_share_one_copy_of_the_clip_path() {
    let scene = scene(div(
      "positioned",
      [div(
        "clip",
        [div("shaped", [div("absolute", []), div("absolute", [])])],
      )],
    ));
    let first = properties(&scene, &[0, 0, 0]).border_box.clip;

    assert!(first.is_some());
    assert_eq!(properties(&scene, &[0, 0, 1]).border_box.clip, first);
  }

  #[test]
  fn boxes_of_one_style_and_size_share_the_shape_of_their_clip_path() {
    let scene = scene(div("root", [div("shaped", []), div("shaped", [])]));
    let shape = |child: usize| {
      let clip = properties(&scene, &[child])
        .border_box
        .clip
        .expect("a clip");

      match &scene.properties.clip(clip).kind {
        ClipKind::ClipPath(shape) => Arc::as_ptr(shape),
        kind => panic!("{kind:?}"),
      }
    };

    assert_eq!(shape(0), shape(1));
  }

  #[test]
  fn absolute_children_take_their_containing_block_clip() {
    let outside = scene(div("positioned", [div("clip", [div("absolute", [])])]));
    let inside = scene(div("root", [div("positioned-clip", [div("absolute", [])])]));

    assert_eq!(properties(&outside, &[0, 0]).border_box.clip, None);
    assert_eq!(
      properties(&inside, &[0, 0]).border_box.clip,
      properties(&inside, &[0]).contents.clip
    );
  }

  #[test]
  fn effects_escaped_by_absolute_descendants_open_outside_clips() {
    let escaped = scene(div(
      "positioned",
      [div("clip", [div("faded", [div("absolute", [])])])],
    ));
    let contained = scene(div(
      "root",
      [div("clip", [div("faded", [div("child", [])])])],
    ));
    let output_clip = |scene: &Scene| {
      let effect = properties(scene, &[0, 0])
        .border_box
        .effect
        .expect("faded has an effect");

      scene.properties.effect(effect).output_clip
    };

    assert_eq!(output_clip(&escaped), None);
    assert_eq!(
      output_clip(&contained),
      properties(&contained, &[0]).contents.clip
    );
  }

  #[test]
  fn filter_has_its_own_effect_and_pixel_moving_clip() {
    let scene = scene(div(
      "root",
      [div("clip", [div("filtered", [div("child", [])])])],
    ));
    let output_clip = properties(&scene, &[0]).contents.clip;
    let filtered = properties(&scene, &[0, 0]).border_box;
    let filter_id = filtered.effect.expect("filter effect");
    let filter = scene.properties.effect(filter_id);
    let group = scene
      .properties
      .effect(filter.parent.expect("opacity effect"));
    let input = scene
      .properties
      .clip(filtered.clip.expect("filter input clip"));

    assert_eq!(filter.kind, EffectKind::Filter);
    assert_eq!(group.kind, EffectKind::Group);
    assert_eq!(filter.output_clip, output_clip);
    assert_eq!(group.output_clip, output_clip);
    assert_eq!(input.parent, output_clip);
    assert!(matches!(input.kind, ClipKind::PixelMovingFilter(id) if id == filter_id));
    assert_eq!(
      properties(&scene, &[0, 0, 0]).border_box.clip,
      filtered.clip
    );
  }

  #[test]
  fn color_filter_has_no_pixel_moving_clip() {
    let scene = scene(div("root", [div("clip", [div("color-filtered", [])])]));
    let output_clip = properties(&scene, &[0]).contents.clip;
    let filtered = properties(&scene, &[0, 0]).border_box;

    assert_eq!(filtered.clip, output_clip);
    assert_eq!(
      scene.properties.effect(filtered.effect.unwrap()).kind,
      EffectKind::Filter
    );
  }

  #[test]
  fn clip_path_is_the_filter_output_clip() {
    let scene = scene(div("root", [div("clip", [div("shaped-filter", [])])]));
    let ancestor = properties(&scene, &[0]).contents.clip;
    let state = properties(&scene, &[0, 0]).border_box;
    let filter = scene.properties.effect(state.effect.unwrap());
    let output = scene.properties.clip(filter.output_clip.unwrap());
    let input = scene.properties.clip(state.clip.unwrap());

    assert!(matches!(output.kind, ClipKind::ClipPath(_)));
    assert_eq!(output.parent, ancestor);
    assert_eq!(input.parent, filter.output_clip);
    assert!(matches!(input.kind, ClipKind::PixelMovingFilter(_)));
  }

  #[test]
  fn clip_rect_applies_only_to_out_of_flow_boxes() {
    let css = r#"
      * { display: block; width: 40px; height: 40px; }
      #in-flow { clip: rect(0, 0, 0, 0); }
      #abs-hidden { position: absolute; clip: rect(0 0 0 0); }
      #abs-partial { position: absolute; top: 0; left: 0; clip: rect(4px, auto, 20px, 2px); }
      #fixed-child { position: fixed; top: 0; left: 0; }
    "#;
    let fonts = Fonts::default();
    let context = BoxStyle::root(
      RenderResources::builder()
        .fonts(fonts.snapshot())
        .stylesheet(Arc::new(StyleSheet::parse(css).expect("stylesheet parses")))
        .build(),
      SizingContext::builder()
        .viewport(Viewport::new((200, 200)))
        .build(),
    );
    let scene = Scene::lay_out(
      Boxes::from_node(
        &context,
        div(
          "root",
          [
            div("in-flow", []),
            div("abs-hidden", []),
            div("abs-partial", [div("fixed-child", [])]),
          ],
        ),
      ),
      Viewport::new((200, 200)),
      false,
    )
    .expect("scene builds");

    assert_eq!(properties(&scene, &[0]).border_box.clip, None);
    let hidden_clip = properties(&scene, &[1]).border_box.clip.expect("clipped");
    assert_eq!(properties(&scene, &[1]).contents.clip, Some(hidden_clip));
    match &scene.properties.clip(hidden_clip).kind {
      super::ClipKind::CssClip(shape) => match shape.as_ref() {
        crate::painter::FillShape::Rect(size) => {
          assert_eq!(size.width, 0.0);
          assert_eq!(size.height, 0.0);
        }
        other => panic!("{other:?}"),
      },
      other => panic!("{other:?}"),
    }

    let partial_clip = properties(&scene, &[2]).border_box.clip.expect("clipped");
    assert_eq!(scene.properties.clip(partial_clip).transform.x, 2.0);
    assert_eq!(scene.properties.clip(partial_clip).transform.y, 4.0);
    match &scene.properties.clip(partial_clip).kind {
      super::ClipKind::CssClip(shape) => match shape.as_ref() {
        crate::painter::FillShape::Rect(size) => {
          assert_eq!(size.width, 38.0);
          assert_eq!(size.height, 16.0);
        }
        other => panic!("{other:?}"),
      },
      other => panic!("{other:?}"),
    }
    assert_eq!(
      properties(&scene, &[2, 0]).border_box.clip,
      Some(partial_clip)
    );
  }

  #[test]
  fn clip_rect_snaps_fractional_edges_to_pixels() {
    let css = r#"
      * { display: block; width: 20px; height: 20px; }
      #snapped { position: absolute; top: 0; left: 0; clip: rect(0, 10.25px, 10px, 0); }
    "#;
    let fonts = Fonts::default();
    let context = BoxStyle::root(
      RenderResources::builder()
        .fonts(fonts.snapshot())
        .stylesheet(Arc::new(StyleSheet::parse(css).expect("stylesheet parses")))
        .build(),
      SizingContext::builder()
        .viewport(Viewport::new((40, 40)))
        .build(),
    );
    let scene = Scene::lay_out(
      Boxes::from_node(&context, div("root", [div("snapped", [])])),
      Viewport::new((40, 40)),
      false,
    )
    .expect("scene builds");

    let clip = properties(&scene, &[0]).border_box.clip.expect("clipped");
    assert_eq!(scene.properties.clip(clip).transform.x, 0.0);
    assert_eq!(scene.properties.clip(clip).transform.y, 0.0);
    match &scene.properties.clip(clip).kind {
      super::ClipKind::CssClip(shape) => match shape.as_ref() {
        crate::painter::FillShape::Rect(size) => {
          assert_eq!(size.width, 10.0);
          assert_eq!(size.height, 10.0);
        }
        other => panic!("{other:?}"),
      },
      other => panic!("{other:?}"),
    }
  }
}
