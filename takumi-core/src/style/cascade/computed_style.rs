use std::{borrow::Cow, rc::Rc};

use crate::{
  context::BoxStyle,
  fonts::selection::FontSelection,
  geometry::{Point, Size as CoreSize},
  style::{
    ComputedStyle, Lang, LonghandId, PropertyMask, SizingContext, Stamped,
    declaration::property_value::PropertyRef, properties::*, values::*,
  },
  text::{
    capitalize::capitalize,
    case_map::CaseMap,
    character::{
      IDEOGRAPHIC_SPACE, is_modern_georgian_uppercase, lowercase_modern_georgian_uppercase,
    },
    character_variants::{full_size_kana_variant, full_width_variant},
  },
  viewport::Viewport,
};

impl ComputedStyle {
  /// The style a render's root inherits from: its language and font fallback chain.
  pub fn root(lang: Option<Lang>, font_family: Option<FontFamily>) -> Self {
    let mut style = Self {
      lang,
      ..Self::default()
    };

    if let Some(font_family) = font_family {
      style.inherited_data_mut().font_family = font_family;
    }
    style
  }

  /// The inherited language text `:lang()` matches, Blink's `Element::ComputeInheritedLanguage`.
  pub(crate) fn inherited_language(&self) -> Option<&str> {
    self
      .lang_text
      .as_deref()
      .or_else(|| self.lang.as_ref().map(Lang::as_str))
  }

  /// Blink's `ResolvedIsColumnFlexDirection`, as a direction: a `-webkit-box` takes its axis from
  /// `-webkit-box-orient`.
  pub(crate) fn resolved_flex_direction(&self) -> FlexDirection {
    if self.base_data.display.is_deprecated_webkit_box() {
      self.misc_data.box_orient.into()
    } else {
      self.misc_data.flex_direction
    }
  }

  /// Makes the longhands a cascade `set` absolute, and adjusts the values that depend on others.
  /// Every other value came from the parent or the initial style, which are computed.
  pub(crate) fn make_computed(&mut self, sizing: &SizingContext, set: &PropertyMask) {
    #[cfg(debug_assertions)]
    let expected = {
      let mut style = self.unshared();

      style.resolve_computed(sizing, &LonghandId::ALL.into_iter().collect());
      style
    };

    self.share_computed_initial_groups();
    self.resolve_computed(sizing, set);
    #[cfg(debug_assertions)]
    debug_assert!(
      *self == expected,
      "a longhand the cascade did not set resolved differently"
    );
  }

  /// [`Self::make_computed`] after a cascade that set every longhand.
  #[cfg(test)]
  pub(crate) fn make_all_computed(&mut self, sizing: &SizingContext) {
    self.make_computed(sizing, &LonghandId::ALL.into_iter().collect());
  }

  /// [`Self::make_computed`], writing a shared group only when its value changes.
  fn resolve_computed(&mut self, sizing: &SizingContext, set: &PropertyMask) {
    // `font-size` computed value is already resolved in `sizing.font_size`.
    // Keep it as css-px in style to avoid re-resolving descendant inheritance.
    let font_size = FontSize::Length(Length::Px(sizing.to_css(sizing.font_size)));

    if self.inherited_data.font_size != font_size {
      self.inherited_data_mut().font_size = font_size;
    }

    // A group still shared holds the values of the parent or the initial style.
    for longhand in set.iter() {
      if let Some(mut value) = self.owned_value_mut(longhand) {
        value.compute(sizing);
      }
    }

    // A `none` or `hidden` border is zero wide when used. `outline-width` keeps its value, as Blink's.
    macro_rules! resolve_border_widths {
      ($($side:ident),+) => {
        pastey::paste! {
          $(
            if !self.box_data.[<border_ $side _style>].is_rendered()
              && self.box_data.[<border_ $side _width>] != LineWidth::Length(Length::zero())
            {
              self.box_data_mut().[<border_ $side _width>] = LineWidth::Length(Length::zero());
            }
          )+
        }
      };
    }
    resolve_border_widths!(top, right, bottom, left);

    // `-webkit-legacy` collapses only in a vertical `-webkit-box`, Blink's
    // `IsDeprecatedWebkitBoxWithVerticalLineClamp`.
    if self.misc_data.r#continue == Continue::WebkitLegacy {
      let collapses = self.base_data.display.is_deprecated_webkit_box()
        && self.misc_data.box_orient == BoxOrient::Vertical;

      self.misc_data_mut().r#continue = if collapses {
        Continue::Collapse
      } else {
        Continue::Normal
      };
    }

    // Blink's `StyleAdjuster`: a vertical `-webkit-box` that clamps lays out as a block container.
    if self.misc_data.box_orient == BoxOrient::Vertical
      && self.misc_data.r#continue == Continue::Collapse
    {
      match self.base_data.display {
        Display::WebkitBox => self.base_data_mut().display = Display::FlowRoot,
        Display::WebkitInlineBox => self.base_data_mut().display = Display::InlineBlock,
        _ => {}
      }
    }

    self.original_display = self.base_data.display;

    // https://www.w3.org/TR/css-display-3/#transformations
    // Elements with position: absolute or fixed are blockified
    let base_data = &self.base_data;

    if (base_data.position.is_out_of_flow() || base_data.float != Float::None)
      && base_data.display != Display::Contents
      && base_data.display.as_blockified() != base_data.display
    {
      self.base_data_mut().display.blockify();
    }
  }

  /// Whether the element and everything inside it paint nothing: zero opacity or `display:none`.
  /// A `visibility: hidden` element still lets its visible descendants paint.
  pub fn is_invisible(&self) -> bool {
    self.svg_data.opacity.0 == 0.0 || self.base_data.display == Display::None
  }

  /// Whether the element paints its own box and content, which `visibility: hidden` stops.
  pub(crate) fn is_visible(&self) -> bool {
    self.inherited_data.visibility == Visibility::Visible
  }

  /// Whether `z-index` takes effect on this element.
  pub(crate) fn is_z_index_applicable(&self, is_flex_or_grid_item: bool) -> bool {
    !matches!(self.box_data.z_index, ZIndex::Auto)
      && (self.base_data.position.is_positioned() || is_flex_or_grid_item)
  }

  /// The effective paint-order z-index of a child with this style.
  pub(crate) fn paint_order_z(&self, is_flex_or_grid_item: bool) -> i32 {
    if self.participates_in_positioned_paint_bucket(is_flex_or_grid_item) {
      self.box_data.z_index.painting_order_value()
    } else {
      0
    }
  }

  /// Whether the element paints in the positioned/z-index bucket.
  pub(crate) fn participates_in_positioned_paint_bucket(&self, is_flex_or_grid_item: bool) -> bool {
    self.base_data.position.is_positioned() || self.is_z_index_applicable(is_flex_or_grid_item)
  }

  /// Blink's `CalculateIsStackingContextWithoutContainment` and `LayoutObject::IsStackingContext`.
  pub(crate) fn creates_stacking_context(&self, is_flex_or_grid_item: bool) -> bool {
    matches!(self.base_data.position, Position::Fixed | Position::Sticky)
      || self.misc_data.contain.contains(Contain::LAYOUT)
      || self.misc_data.contain.contains(Contain::PAINT)
      || self.is_z_index_applicable(is_flex_or_grid_item)
      || self.has_transform_related_property()
      || self.needs_offscreen_compositing()
  }

  /// Whether a `display: inline` element is a stacking context, by the properties that apply to
  /// a box that is not atomic: `transform` and `contain` do not.
  pub(crate) fn creates_inline_stacking_context(&self) -> bool {
    self.base_data.position == Position::Sticky
      || self.is_z_index_applicable(false)
      || self.needs_offscreen_compositing()
  }

  /// Whether a `display: inline` element paints as a layer of its own, as Blink gives its
  /// `LayoutInline` a self-painting `PaintLayer`.
  pub(crate) fn paints_inline_layer(&self) -> bool {
    self.base_data.position.is_positioned() || self.creates_inline_stacking_context()
  }

  /// Whether the element floats in a paint layer of its own, as Blink's floats with a
  /// self-painting layer do.
  pub(crate) fn floats_in_own_layer(&self, is_flex_or_grid_item: bool) -> bool {
    self.base_data.float != Float::None
      && !is_flex_or_grid_item
      && (self.base_data.position.is_positioned()
        || self.creates_stacking_context(is_flex_or_grid_item))
  }

  /// Blink's `ContainsStyle`: `contain: style`, or a `container-type`, which applies it.
  pub(crate) fn contains_style(&self) -> bool {
    self.misc_data.contain.contains(Contain::STYLE)
      || self.misc_data.container_type != ContainerType::Normal
  }

  /// Whether the box contains `fixed` descendants, as Blink's `ComputeIsFixedContainer`.
  pub fn contains_fixed_descendants(&self) -> bool {
    self.misc_data.contain.contains(Contain::LAYOUT)
      || self.misc_data.contain.contains(Contain::PAINT)
      || self.has_transform_related_property()
      || !self.misc1_data.filter.is_empty()
      || !self.misc1_data.backdrop_filter.is_empty()
  }

  /// Blink's `HasTransformRelatedProperty`, for the properties takumi has.
  pub(crate) fn has_transform_related_property(&self) -> bool {
    self
      .svg_data
      .transform
      .as_ref()
      .is_some_and(|t| !t.0.is_empty())
      || self.misc3_data.offset_path.is_some()
      || self.misc3_data.rotate.is_some()
      || self.misc4_data.translate.is_some()
      || self.misc3_data.scale.is_some()
      || {
        #[cfg(feature = "native-motion")]
        {
          crate::style::has_3d_transform_related_property(self)
        }
        #[cfg(not(feature = "native-motion"))]
        {
          false
        }
      }
  }

  /// Blink's `UpdateForPaintOffsetTranslation`; `local` is the box's transform.
  pub(crate) fn paint_offset_after_translation(
    &self,
    paint_offset: Point<f32>,
    local: Affine,
  ) -> Point<f32> {
    // Blink's `NeedsIsolationNodes`.
    let isolates = self.misc_data.contain.contains(Contain::PAINT)
      || (self.contains_style() && self.misc_data.contain.contains(Contain::LAYOUT));

    if isolates {
      return Point::ZERO;
    }
    if !self.has_transform_related_property() && self.misc1_data.backdrop_filter.is_empty() {
      return paint_offset;
    }

    // `ToRoundedVector2d` rounds as `LayoutUnit::Round` does, halves up.
    let subpixel = |offset: f32| offset - (offset + 0.5).floor();
    // Blink's `CanPropagateSubpixelAccumulation`.
    let (keep_x, keep_y) = if local.only_translation() {
      (true, true)
    } else if local.b == 0.0 && local.c == 0.0 {
      (local.a == 1.0, local.d == 1.0)
    } else {
      (false, false)
    };

    Point {
      x: if keep_x {
        subpixel(paint_offset.x)
      } else {
        0.0
      },
      y: if keep_y {
        subpixel(paint_offset.y)
      } else {
        0.0
      },
    }
  }

  /// Whether the element must render to an offscreen layer before compositing.
  pub fn needs_offscreen_compositing(&self) -> bool {
    self.needs_effect_group() || !self.misc1_data.filter.is_empty()
  }

  /// Whether opacity, blending, masking, or a backdrop needs an effect group.
  pub(crate) fn needs_effect_group(&self) -> bool {
    self.misc_data.isolation == Isolation::Isolate
      || *self.svg_data.opacity < 1.0
      || !self.misc1_data.backdrop_filter.is_empty()
      || self.misc_data.mix_blend_mode != BlendMode::Normal
      || self.has_shape_mask()
  }

  /// Whether `clip-path` or a non-empty `mask-image` shapes the element's
  /// visible area.
  pub fn has_shape_mask(&self) -> bool {
    self.misc1_data.clip_path.is_some()
      || self.misc2_data.mask_image.as_ref().is_some_and(|images| {
        images
          .iter()
          .any(|image| !matches!(image, BackgroundImage::None))
      })
  }

  /// Whether a `background-image` layer has anything to paint.
  pub(crate) fn has_background_image(&self) -> bool {
    self
      .background_data
      .background_image
      .as_deref()
      .is_some_and(|images| images.iter().any(BackgroundImage::paints))
  }

  /// Blink's `ShouldApplyAnyContainment`.
  pub(crate) fn has_containment(&self) -> bool {
    self.misc_data.contain != Contain::NONE || self.contains_style()
  }

  /// Makes `color` the computed `color`, leaving a shared group shared when it already is.
  pub(crate) fn set_current_color(&mut self, color: AbsoluteColor) {
    let color = ColorInput::Value(color);

    if self.inherited_data.color != color {
      self.inherited_data_mut().color = color;
    }
  }

  /// The computed [overflow pair](https://drafts.csswg.org/css-overflow-3/#overflow-properties),
  /// `contain: paint` clipping as Blink's `ComputeOverflowClipAxes`.
  pub fn resolve_overflows(&self) -> SpacePair<Overflow> {
    let (mut x, mut y) = match (self.base_data.overflow_x, self.base_data.overflow_y) {
      (Overflow::Visible, other) if !other.is_clip_or_visible() => (Overflow::Hidden, other),
      (other, Overflow::Visible) if !other.is_clip_or_visible() => (other, Overflow::Hidden),
      pair => pair,
    };

    if self.misc_data.contain.contains(Contain::PAINT) {
      if x == Overflow::Visible {
        x = Overflow::Clip;
      }
      if y == Overflow::Visible {
        y = Overflow::Clip;
      }
    }

    SpacePair::from_pair(x, y)
  }

  /// Whether overflowing content is clipped.
  pub fn clips_overflow(&self) -> bool {
    self.resolve_overflows().should_clip_content()
  }

  /// Blink's `ApplyTextTransform`: the case, then full-width forms, then full-size kana.
  /// `previous_character` ends the text before, which decides whether `capitalize` starts a word.
  pub(crate) fn apply_text_transform<'t>(
    &self,
    text: &'t str,
    previous_character: char,
  ) -> Cow<'t, str> {
    let transform = self.inherited_data.text_transform;
    let case_map = || CaseMap::new(self.lang.as_ref().map(Lang::as_str));
    let mut text = match transform.case {
      TextTransformCase::None => Cow::Borrowed(text),
      TextTransformCase::Capitalize => Cow::Owned(capitalize(text, previous_character)),
      // Fonts lack the Mtavruli letters, so Georgian stays in Mkhedruli. <https://crbug.com/865427>
      TextTransformCase::Uppercase => {
        let upper = case_map().to_upper(text);

        if upper.contains(is_modern_georgian_uppercase) {
          Cow::Owned(
            upper
              .chars()
              .map(|c| {
                if is_modern_georgian_uppercase(c) {
                  lowercase_modern_georgian_uppercase(c)
                } else {
                  c
                }
              })
              .collect(),
          )
        } else {
          upper
        }
      }
      TextTransformCase::Lowercase => case_map().to_lower(text),
    };

    if transform.full_width {
      // A space white space processing may collapse stays one, as in Blink.
      let preserves_spaces = self
        .inherited_data
        .white_space_collapse
        .should_preserve_white_spaces();

      text = Cow::Owned(
        text
          .chars()
          .map(|c| match c {
            ' ' if preserves_spaces => IDEOGRAPHIC_SPACE,
            c => full_width_variant(c),
          })
          .collect(),
      );
    }

    if transform.full_size_kana {
      text = Cow::Owned(text.chars().map(full_size_kana_variant).collect());
    }

    text
  }

  #[inline]
  /// The decoration thickness resolved to pixels or `from-font`.
  pub(crate) fn resolved_text_decoration_thickness(
    &self,
    zoom: f32,
    font_size: f32,
  ) -> SizedTextDecorationThickness {
    match &self.misc3_data.text_decoration_thickness {
      TextDecorationThickness::Length(Length::Auto) => SizedTextDecorationThickness::Auto,
      TextDecorationThickness::FromFont => SizedTextDecorationThickness::FromFont,
      TextDecorationThickness::Length(thickness) => {
        SizedTextDecorationThickness::Value(thickness.used_px(zoom, font_size))
      }
    }
  }

  /// Blink's `HasLineClamp`: the `max-lines` of a box whose `continue` collapses what follows them.
  pub(crate) fn line_clamp(&self) -> Option<MaxLines> {
    (self.misc_data.r#continue == Continue::Collapse).then_some(self.misc3_data.max_lines)
  }

  /// What font matching reads of this style at `font_size` device pixels, apart from the families.
  pub(crate) fn font_selection(&self, font_size: f32, zoom: f32) -> FontSelection {
    let inherited = &self.inherited_data;
    let mut selection = FontSelection::new(
      inherited.font_weight.value(),
      inherited.font_stretch.percentage() * 100.0,
      inherited.font_style.slope(),
    );

    selection.is_italic_keyword = inherited.font_style.is_italic();
    selection.synthetic_bold_allowed = inherited.font_synthesis_weight.is_allowed();
    selection.synthetic_italic_allowed = inherited.font_synthesis_style.is_allowed();
    selection.optical_size =
      (inherited.font_optical_sizing == FontOpticalSizing::Auto).then_some(font_size / zoom);
    selection.variation_settings = inherited
      .font_variation_settings
      .iter()
      .map(|variation| harfrust::font::Variation {
        tag: variation.tag.into_harfrust(),
        value: variation.value,
      })
      .collect();

    selection
  }

  /// The `font-variant-*` features, then `font-feature-settings`, which wins on conflicts.
  pub(crate) fn resolved_font_features(
    &self,
    letter_spacing: bool,
    caps: FontVariantCaps,
  ) -> Cow<'_, [FontFeature]> {
    let mut features = Vec::new();
    self
      .inherited_data
      .font_variant_ligatures
      .append_features(letter_spacing, &mut features);
    self
      .inherited_data
      .font_variant_numeric
      .append_features(&mut features);
    self
      .inherited_data
      .font_variant_east_asian
      .append_features(&mut features);
    caps.append_features(&mut features);
    self
      .inherited_data
      .font_variant_position
      .append_features(&mut features);
    self
      .inherited_data
      .font_kerning
      .append_features(&mut features);

    if features.is_empty() {
      return Cow::Borrowed(self.inherited_data.font_feature_settings.as_ref());
    }

    features.extend_from_slice(&self.inherited_data.font_feature_settings);
    Cow::Owned(features)
  }
}

thread_local! {
  /// Every longhand at its initial value made computed, which `initial` and `unset` copy from.
  pub(in crate::style) static INITIAL_STYLE: ComputedStyle = {
    let mut style = ComputedStyle::default();
    let sizing = initial_sizing();

    for longhand in LonghandId::ALL {
      if let Some(mut value) = style.value_mut(longhand) {
        value.compute(&sizing);
      }
    }
    style
  };
  /// [`INITIAL_STYLE`] as a box that sets nothing in a group shares it, with borders of no width as
  /// they have no style.
  pub(in crate::style) static COMPUTED_INITIAL_STYLE: ComputedStyle = {
    let mut style = INITIAL_STYLE.with(ComputedStyle::clone);

    style.resolve_computed(&initial_sizing(), &PropertyMask::new());
    style
  };
}

fn initial_sizing() -> SizingContext {
  SizingContext::builder()
    .viewport(Viewport::new((0, 0)))
    .build()
}

/// `group`, or the parent's or the initial one when it holds the same values.
pub(in crate::style) fn share_group<T: PartialEq>(
  group: T,
  parent: &Rc<Stamped<T>>,
  initial: &Rc<Stamped<T>>,
) -> Rc<Stamped<T>> {
  if group == ***parent {
    Rc::clone(parent)
  } else if group == ***initial {
    Rc::clone(initial)
  } else {
    Rc::new(Stamped::new(group))
  }
}

impl ComputedStyle {
  /// Copies each of `longhands` from `source`.
  pub(crate) fn copy_longhands(&mut self, longhands: &PropertyMask, source: &Self) {
    for longhand in longhands.iter() {
      self.copy_longhand(longhand, source);
    }
  }
}

impl ComputedStyle {
  /// Copies `property`'s value from `source`.
  pub(in crate::style) fn copy_longhand(&mut self, property: LonghandId, source: &Self) {
    self.copy_value(property, source.value(property));
  }

  /// Sets `property` to `source` without copying the group when it holds that already.
  pub(in crate::style) fn copy_value(
    &mut self,
    property: LonghandId,
    source: Option<PropertyRef<'_>>,
  ) {
    let (Some(source), Some(value)) = (source, self.value(property)) else {
      return;
    };

    if value.equals(source) {
      return;
    }
    if let Some(mut value) = self.value_mut(property) {
      value.copy_from(source);
    }
  }

  /// Whether `property` holds its initial value; a logical-axis longhand has no field of its
  /// own, so it always does.
  #[cfg(feature = "svg")]
  pub(crate) fn is_initial_longhand(&self, property: LonghandId) -> bool {
    INITIAL_STYLE.with(|initial| {
      self
        .value(property)
        .zip(initial.value(property))
        .is_none_or(|(value, initial)| value.equals(initial))
    })
  }

  /// Sets `property` back to its initial value.
  #[cfg(feature = "svg")]
  pub(crate) fn reset_longhand(&mut self, property: LonghandId) {
    INITIAL_STYLE.with(|initial| self.copy_longhand(property, initial));
  }
}
impl BoxStyle {
  #[cfg(feature = "native-motion")]
  pub(crate) fn offset_path_affine(
    &self,
    ox: f32,
    oy: f32,
    width: f32,
    height: f32,
  ) -> Option<Affine> {
    let style = &self.style;
    let zoom = self.zoom();
    let path = style.misc3_data.offset_path.as_ref()?;
    let (point, tangent) = path.sample(
      &style.misc3_data.offset_distance,
      &style.misc3_data.offset_position,
      zoom,
      self.offset_path_box(CoreSize { width, height }),
      self.resources.motion_paths(),
    )?;
    let mut motion = Affine::translation(point.x - ox, point.y - oy)
      * Affine::rotation(style.misc3_data.offset_rotate.resolve(tangent));
    if let Some((anchor_x, anchor_y)) = style.misc3_data.offset_anchor.resolve(zoom, width, height)
    {
      motion *= Affine::translation(ox - anchor_x, oy - anchor_y);
    }
    Some(motion)
  }

  /// The local transform of a box of `width` by `height`, in CSS Transforms 2 order around
  /// `transform-origin`.
  pub fn local_transform(&self, width: f32, height: f32) -> Affine {
    let style = &self.style;
    let zoom = self.zoom();
    let (origin_x, origin_y) = style
      .svg_data
      .transform_origin
      .to_point(zoom, width, height);
    let mut local = Affine::translation(origin_x, origin_y);

    if let Some(translate) = &style.misc4_data.translate {
      local *= Affine::translation(
        translate.x.used_px(zoom, width),
        translate.y.used_px(zoom, height),
      );
    }
    if let Some(rotate) = style.misc3_data.rotate {
      local *= Affine::rotation(rotate);
    }
    if let Some(scale) = style.misc3_data.scale {
      local *= Affine::scale(scale.x.0, scale.y.0);
    }
    if let Some(path) = &style.misc3_data.offset_path
      && let Some((point, tangent)) = path.sample(
        &style.misc3_data.offset_distance,
        &style.misc3_data.offset_position,
        zoom,
        self.offset_path_box(CoreSize { width, height }),
        self.resources.motion_paths(),
      )
    {
      local *= Affine::translation(point.x - origin_x, point.y - origin_y);
      local *= Affine::rotation(style.misc3_data.offset_rotate.resolve(tangent));
      if let Some((anchor_x, anchor_y)) =
        style.misc3_data.offset_anchor.resolve(zoom, width, height)
      {
        local *= Affine::translation(origin_x - anchor_x, origin_y - anchor_y);
      }
    }
    if let Some(node_transform) = &style.svg_data.transform {
      local *= Affine::from_transforms(node_transform.iter(), zoom, width, height);
    }
    local *= Affine::translation(-origin_x, -origin_y);
    local
  }
}
