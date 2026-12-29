use std::{
  fmt,
  ops::DerefMut,
  rc::Rc,
  sync::{Arc, OnceLock},
};

use pastey::paste;
use smallvec::SmallVec;

use crate::style::{
  CssWideKeyword, CustomProperties, DeferredDeclaration, Lang, PropertyId, PropertyMask,
  SizingContext, Stamped, Style, TwVarRef,
  cascade::computed_style::{COMPUTED_INITIAL_STYLE, INITIAL_STYLE, share_group},
  declaration::{property_id::snake_to_css_name, property_value::AnyValue},
  properties::*,
  values::*,
};

/// Whether a longhand declared `where inherit = true` inherits.
macro_rules! longhand_inherits {
  ($inherit:tt) => {
    true
  };
  () => {
    false
  };
}

/// What an anonymous box takes from its box: inherited properties and the ones flagged `anonymous`.
macro_rules! define_anonymous_default {
  ($parent:expr, $default:expr, inherit $inherit:tt $(, anonymous $anonymous:tt)?) => {
    $parent.to_owned()
  };
  ($parent:expr, $default:expr, anonymous $anonymous:tt) => {
    $parent.to_owned()
  };
  ($parent:expr, $default:expr) => {
    $default
  };
}

/// Whether a style group's fields inherit; a group holds only inherited or only non-inherited
/// fields, like Blink's.
const fn group_inherits(fields: &[bool]) -> bool {
  let inherits = fields[0];
  let mut index = 1;

  while index < fields.len() {
    assert!(
      fields[index] == inherits,
      "a style group mixes inherited and non-inherited fields"
    );
    index += 1;
  }
  inherits
}

pub(crate) type ParsedDeclarations = SmallVec<[StyleDeclaration; 8]>;

/// Move each layer's fields into the longhand lists in a single pass.
macro_rules! split_layers {
  ($layers:ident => $($field:ident),+ $(,)?) => {
    $(let mut $field = Vec::with_capacity($layers.len());)+
    for layer in $layers {
      $($field.push(layer.$field);)+
    }
    $(let $field = $field.into_boxed_slice();)+
  };
}

macro_rules! expand_shorthand {
  ($value:ident, $target:ident, [$only:ident]) => {
    $target.push(StyleDeclaration::$only($value));
  };
  ($value:ident, $target:ident, [$x:ident, $y:ident]) => {
    $target.push(StyleDeclaration::$x($value.x));
    $target.push(StyleDeclaration::$y($value.y));
  };
  ($value:ident, $target:ident, [$width:ident, $style:ident, $color:ident]) => {
    $target.push(StyleDeclaration::$width($value.width));
    $target.push(StyleDeclaration::$style($value.style));
    $target.push(StyleDeclaration::$color($value.color));
  };
  ($value:ident, $target:ident, [$top:ident, $right:ident, $bottom:ident, $left:ident]) => {
    let [top, right, bottom, left] = $value.0;
    $target.push(StyleDeclaration::$top(top));
    $target.push(StyleDeclaration::$right(right));
    $target.push(StyleDeclaration::$bottom(bottom));
    $target.push(StyleDeclaration::$left(left));
  };
  ($value:ident, $target:ident, $ids:tt, |$input:ident, $output:ident| $body:block) => {{
    let ($input, $output) = ($value, $target);
    $body
  }};
}

/// Rejects negative literals on properties Blink parses in the `kNonNegative` range.
pub(super) fn restrict_to_range<'i>(
  declarations: ParsedDeclarations,
) -> ParseResult<'i, ParsedDeclarations> {
  declarations
    .into_iter()
    .map(StyleDeclaration::in_property_range)
    .collect::<Option<_>>()
    .ok_or_else(|| ValueError::invalid("a negative value is invalid here"))
}

/// Brings `value` into Blink's `kNonNegative` range, `false` for a negative literal.
fn restrict<T: NonNegative + Clone>(value: &mut T) -> bool {
  value
    .clone()
    .non_negative()
    .map(|restricted| *value = restricted)
    .is_some()
}

#[macro_use]
mod macros;

define_style! {
  groups {
    /// Non-inherited fields Blink keeps on `ComputedStyleBase` itself rather than in a group.
    base_data: StyleBaseData {
      display: Display,
      position: Position,
      overflow_x: Overflow,
      overflow_y: Overflow,
      float: Float,
      clear: Clear,
      table_layout: TableLayout,
      vertical_align: VerticalAlign,
    }
    /// Blink's `box` field group: sizes, margins, padding, and border widths and styles.
    box_data: StyleBoxData {
      box_sizing: BoxSizing,
      width: Size where builder = manual where non_negative = true,
      height: Size where builder = manual where non_negative = true,
      max_width: MaxSize where non_negative = true,
      max_height: MaxSize where non_negative = true,
      min_width: Size where builder = manual where non_negative = true,
      min_height: Size where builder = manual where non_negative = true,
      padding_top: Length where non_negative = true = Length::zero(),
      padding_right: Length where non_negative = true = Length::zero(),
      padding_bottom: Length where non_negative = true = Length::zero(),
      padding_left: Length where non_negative = true = Length::zero(),
      margin_top: Length = Length::zero(),
      margin_right: Length = Length::zero(),
      margin_bottom: Length = Length::zero(),
      margin_left: Length = Length::zero(),
      justify_content: JustifyContent,
      align_items: AlignItems,
      z_index: ZIndex,
      border_top_width: LineWidth where non_negative = true,
      border_right_width: LineWidth where non_negative = true,
      border_bottom_width: LineWidth where non_negative = true,
      border_left_width: LineWidth where non_negative = true,
      border_top_style: BorderStyle,
      border_right_style: BorderStyle,
      border_bottom_style: BorderStyle,
      border_left_style: BorderStyle,
      box_decoration_break: BoxDecorationBreak,
      baseline_source: BaselineSource,
    }
    /// Blink's `surround` field group: insets, corner radii, and border colors.
    surround_data: StyleSurroundData {
      aspect_ratio: AspectRatio,
      top: Length,
      right: Length,
      bottom: Length,
      left: Length,
      border_top_left_radius: SpacePair<Length> where anonymous = true where non_negative = true = SpacePair::from_single(Length::zero()),
      border_top_right_radius: SpacePair<Length> where anonymous = true where non_negative = true = SpacePair::from_single(Length::zero()),
      border_bottom_right_radius: SpacePair<Length> where anonymous = true where non_negative = true = SpacePair::from_single(Length::zero()),
      border_bottom_left_radius: SpacePair<Length> where anonymous = true where non_negative = true = SpacePair::from_single(Length::zero()),
      corner_top_left_shape: Superellipse where anonymous = true,
      corner_top_right_shape: Superellipse where anonymous = true,
      corner_bottom_right_shape: Superellipse where anonymous = true,
      corner_bottom_left_shape: Superellipse where anonymous = true,
      border_top_color: ColorInput,
      border_right_color: ColorInput,
      border_bottom_color: ColorInput,
      border_left_color: ColorInput,
    }
    /// Blink's `background` field group.
    background_data: StyleBackgroundData {
      background_image: Option<BackgroundImages> where anonymous = true,
      background_position: PositionValues where anonymous = true,
      background_size: BackgroundSizes where anonymous = true,
      background_repeat: BackgroundRepeats where anonymous = true,
      background_blend_mode: BlendModes where anonymous = true,
      background_color: ColorInput where anonymous = true = ColorInput::transparent(),
      background_clip: BackgroundClip where anonymous = true,
      background_origin: BackgroundOrigin,
    }
    /// Blink's `visual` field group.
    visual_data: StyleVisualData {
      text_decoration_line: Option<TextDecorationLines>,
    }
    /// Blink's `svg` field group, where it keeps `opacity` and `transform` for SVG to read.
    svg_data: StyleSvgData {
      opacity: PercentageNumber,
      transform: Option<Transforms>,
      transform_origin: PositionValue
        where parse = PositionValue::parse_origin
        = PositionValue::center(),
      alignment_baseline: AlignmentBaseline,
      mask_type: MaskType,
      vector_effect: VectorEffect,
    }
    /// Blink's `svg->geometry` field group: the lengths and path SVG shapes are laid out from.
    svg_geometry_data: StyleSvgGeometryData {
      x: Length where mode = SvgAttribute = Length::zero(),
      y: Length where mode = SvgAttribute = Length::zero(),
      cx: Length where mode = SvgAttribute = Length::zero(),
      cy: Length where mode = SvgAttribute = Length::zero(),
      r: Length where non_negative = true where mode = SvgAttribute = Length::zero(),
      rx: Length where non_negative = true where mode = SvgAttribute = Length::Auto,
      ry: Length where non_negative = true where mode = SvgAttribute = Length::Auto,
      d: SvgPath,
    }
    /// Blink's `svg->stop` field group.
    svg_stop_data: StyleSvgStopData {
      stop_color: ColorInput = ColorInput::Value(AbsoluteColor::BLACK),
      stop_opacity: PercentageNumber,
    }
    /// Blink's `svg->svgmisc` field group.
    svg_misc_data: StyleSvgMiscData {
      baseline_shift: BaselineShift,
      flood_color: ColorInput = ColorInput::Value(AbsoluteColor::BLACK),
      flood_opacity: PercentageNumber,
      lighting_color: ColorInput = ColorInput::Value(AbsoluteColor::WHITE),
    }
    /// Blink's `misc` field group: its rarely set non-inherited fields under eight bits.
    misc_data: StyleMiscData {
      flex_direction: FlexDirection,
      box_orient: BoxOrient,
      justify_self: AlignItems,
      align_content: JustifyContent,
      justify_items: AlignItems,
      align_self: AlignItems,
      flex_wrap: FlexWrap,
      outline_style: BorderStyle,
      object_fit: ObjectFit where anonymous = true,
      r#continue: Continue where anonymous = true,
      unicode_bidi: UnicodeBidi,
      text_decoration_style: TextDecorationStyle,
      break_before: BreakBetween,
      break_after: BreakBetween,
      break_inside: BreakInside,
      contain: Contain,
      container_type: ContainerType,
      container_name: ContainerName,
      isolation: Isolation,
      mix_blend_mode: BlendMode,
    }
    /// Blink's `misc->misc1` field group, which Blink nests in `misc`.
    misc1_data: StyleMisc1Data {
      animation_delay: AnimationDurations,
      animation_direction: AnimationDirections,
      animation_duration: AnimationDurations where non_negative = true,
      animation_fill_mode: AnimationFillModes,
      animation_iteration_count: AnimationIterationCounts,
      animation_name: AnimationNames,
      animation_play_state: AnimationPlayStates,
      animation_timing_function: AnimationTimingFunctions,
      backdrop_filter: Filters,
      box_shadow: Option<BoxShadows>,
      clip_path: Option<BasicShape>,
      column_gap: Gap,
      content: ContentValue,
      counter_increment: CounterIncrement,
      counter_reset: CounterReset,
      counter_set: CounterSet,
      filter: Filters,
      flex_basis: Option<FlexBasis>,
      flex_grow: Option<FlexGrow>,
      page: PageName,
    }
    /// Blink's `misc->misc2` field group, which Blink nests in `misc`.
    misc2_data: StyleMisc2Data {
      flex_line_count: FlexLineCount,
      flex_shrink: Option<FlexGrow>,
      grid_auto_columns: Option<GridTrackSizes>,
      grid_auto_flow: GridAutoFlow,
      grid_auto_rows: Option<GridTrackSizes>,
      grid_column_end: GridPlacement,
      grid_column_start: GridPlacement,
      grid_row_end: GridPlacement,
      grid_row_start: GridPlacement,
      grid_template_areas: Option<GridTemplateAreas>,
      grid_template_columns: Option<GridTemplateComponents>,
      grid_template_rows: Option<GridTemplateComponents>,
      mask_clip: MaskBoxes,
      mask_composite: CompositeOperators,
      mask_image: Option<BackgroundImages>,
      mask_origin: MaskBoxes,
      mask_position: PositionValues,
      mask_repeat: BackgroundRepeats,
      mask_size: BackgroundSizes,
    }
    /// Blink's `misc->misc3` field group, which Blink nests in `misc`.
    misc3_data: StyleMisc3Data {
      appearance: Appearance,
      max_lines: MaxLines where anonymous = true,
      object_position: PositionValue where anonymous = true = PositionValue::center(),
      offset_anchor: OffsetAnchor,
      offset_distance: Length,
      offset_path: Option<OffsetPath>,
      offset_position: OffsetPosition,
      offset_rotate: OffsetRotate,
      order: Order,
      outline_color: ColorInput,
      outline_offset: Length,
      outline_width: LineWidth where non_negative = true,
      rotate: Option<Angle>,
      row_gap: Gap,
      scale: Option<SpacePair<PercentageNumber>>,
      text_decoration_color: ColorInput,
      text_decoration_inset: TextDecorationInset,
      text_decoration_thickness: TextDecorationThickness,
    }
    /// Blink's `misc->misc4` field group, which Blink nests in `misc`.
    misc4_data: StyleMisc4Data {
      text_overflow: TextOverflow where anonymous = true,
      translate: Option<SpacePair<Length>> where parse = parse_translate_property,
    }
    /// Blink's `inherited` field group, plus the inherited fields Blink keeps on `ComputedStyleBase` itself.
    inherited_data: StyleInheritedData {
      text_transform: TextTransform where inherit = true,
      font_style: FontStyle where inherit = true,
      font_stretch: FontStretch where inherit = true,
      color: ColorInput where inherit = true,
      color_scheme: ColorSchemes where inherit = true,
      font_size: FontSize where inherit = true where non_negative = true,
      font_family: FontFamily where inherit = true,
      line_height: LineHeight where inherit = true where non_negative = true,
      font_weight: FontWeight where inherit = true,
      font_variation_settings: FontVariationSettings where inherit = true,
      font_feature_settings: FontFeatureSettings where inherit = true,
      font_variant_ligatures: FontVariantLigatures where inherit = true,
      font_variant_numeric: FontVariantNumeric where inherit = true,
      font_variant_east_asian: FontVariantEastAsian where inherit = true,
      font_variant_caps: FontVariantCaps where inherit = true,
      font_variant_position: FontVariantPosition where inherit = true,
      font_kerning: FontKerning where inherit = true,
      font_optical_sizing: FontOpticalSizing where inherit = true,
      font_language_override: FontLanguageOverride where inherit = true,
      font_synthesis_weight: FontSynthesic where inherit = true,
      font_synthesis_style: FontSynthesic where inherit = true,
      font_synthesis_small_caps: FontSynthesic where inherit = true,
      text_align: TextAlign where inherit = true,
      text_align_last: TextAlignLast where inherit = true,
      letter_spacing: Length where inherit = true where parse = Length::parse_spacing,
      word_spacing: Length where inherit = true where parse = Length::parse_spacing,
      white_space_collapse: WhiteSpaceCollapse where inherit = true,
      text_wrap_mode: TextWrapMode where inherit = true,
      text_wrap_style: TextWrapStyle where inherit = true,
      direction: Direction where inherit = true,
      visibility: Visibility where inherit = true,
      caption_side: CaptionSide where inherit = true,
      border_collapse: BorderCollapse where inherit = true,
      empty_cells: EmptyCells where inherit = true,
      border_spacing: BorderSpacing where inherit = true,
      list_style_position: ListStylePosition where inherit = true,
    }
    /// Blink's `misc-inherited` field group: its rarely set inherited fields under eight bits.
    misc_inherited_data: StyleMiscInheritedData {
      accent_color: AccentColor where inherit = true,
      stroke_linejoin: LineJoin where inherit = true,
      text_underline_position: TextUnderlinePosition where inherit = true,
      text_decoration_skip_ink: TextDecorationSkipInk where inherit = true,
      image_rendering: ImageScalingAlgorithm where inherit = true,
      overflow_wrap: OverflowWrap where inherit = true,
      word_break: WordBreak where inherit = true,
      line_break: LineBreak where inherit = true,
      hyphens: Hyphens where inherit = true,
      text_justify: TextJustify where inherit = true,
      clip_rule: FillRule where inherit = true,
    }
    /// Blink's `misc-inherited->misc-inherited1` field group, which Blink nests in `misc-inherited`.
    misc_inherited1_data: StyleMiscInherited1Data {
      block_ellipsis: BlockEllipsis where inherit = true,
      hyphenate_character: HyphenateCharacter where inherit = true,
      list_style_image: ListStyleImage where inherit = true,
      list_style_type: ListStyleType where inherit = true,
      orphans: MinLines where inherit = true,
      tab_size: TabSize where inherit = true,
      text_fit: TextFit where inherit = true,
      text_indent: TextIndent where inherit = true,
      text_shadow: Option<TextShadows> where inherit = true,
      text_underline_offset: TextUnderlineOffset where inherit = true,
      webkit_text_fill_color: Option<ColorInput> where inherit = true,
      webkit_text_stroke_color: Option<ColorInput> where inherit = true,
      webkit_text_stroke_width: Option<Length>
        where inherit = true
        where non_negative = true
        where parse = parse_line_width_length,
      widows: MinLines where inherit = true,
    }
    /// Blink's `svginherited` field group.
    svg_inherited_data: StyleSvgInheritedData {
      color_interpolation: ColorInterpolation where inherit = true,
      color_interpolation_filters: ColorInterpolation where inherit = true = ColorInterpolation::LinearRgb,
      dominant_baseline: DominantBaseline where inherit = true,
      fill_rule: FillRule where inherit = true,
      paint_order: PaintOrder where inherit = true,
      shape_rendering: ShapeRendering where inherit = true,
      text_anchor: TextAnchor where inherit = true,
    }
    /// Blink's `svginherited->fill` field group.
    svg_fill_data: StyleSvgFillData {
      fill: SvgPaint where inherit = true = SvgPaint::Color(ColorInput::Value(AbsoluteColor::BLACK)),
      fill_opacity: PercentageNumber where inherit = true,
    }
    /// Blink's `svginherited->stroke` field group, but for `stroke-linejoin`, which `misc_inherited_data` keeps.
    svg_stroke_data: StyleSvgStrokeData {
      stroke: SvgPaint where inherit = true = SvgPaint::None,
      stroke_width: Length where inherit = true where non_negative = true where mode = SvgAttribute = Length::Px(1.0),
      stroke_opacity: PercentageNumber where inherit = true,
      stroke_dasharray: Option<StrokeDasharray> where inherit = true,
      stroke_dashoffset: Length where inherit = true where mode = SvgAttribute = Length::zero(),
      stroke_linecap: LineCap where inherit = true,
      stroke_miterlimit: StrokeMiterlimit where inherit = true,
    }
    /// Blink's `svginherited->resources` field group.
    svg_resources_data: StyleSvgResourcesData {
      marker_start: Option<SvgResource> where inherit = true,
      marker_mid: Option<SvgResource> where inherit = true,
      marker_end: Option<SvgResource> where inherit = true,
    }
  }
  transient_longhands {
    margin_inline_start: Length => (box_data.margin_left, box_data.margin_right),
    margin_inline_end: Length => (box_data.margin_right, box_data.margin_left),
    padding_inline_start: Length where non_negative = true => (box_data.padding_left, box_data.padding_right),
    padding_inline_end: Length where non_negative = true => (box_data.padding_right, box_data.padding_left),
    inset_inline_start: Length => (surround_data.left, surround_data.right),
    inset_inline_end: Length => (surround_data.right, surround_data.left),
    border_inline_start_width: LineWidth where non_negative = true => (box_data.border_left_width, box_data.border_right_width),
    border_inline_end_width: LineWidth where non_negative = true => (box_data.border_right_width, box_data.border_left_width),
    border_inline_start_style: BorderStyle => (box_data.border_left_style, box_data.border_right_style),
    border_inline_end_style: BorderStyle => (box_data.border_right_style, box_data.border_left_style),
    border_inline_start_color: ColorInput => (surround_data.border_left_color, surround_data.border_right_color),
    border_inline_end_color: ColorInput => (surround_data.border_right_color, surround_data.border_left_color),
    border_start_start_radius: SpacePair<Length> where non_negative = true => (surround_data.border_top_left_radius, surround_data.border_top_right_radius),
    border_start_end_radius: SpacePair<Length> where non_negative = true => (surround_data.border_top_right_radius, surround_data.border_top_left_radius),
    border_end_start_radius: SpacePair<Length> where non_negative = true => (surround_data.border_bottom_left_radius, surround_data.border_bottom_right_radius),
    border_end_end_radius: SpacePair<Length> where non_negative = true => (surround_data.border_bottom_right_radius, surround_data.border_bottom_left_radius),
  }
  shorthands {
    list_style: ListStyleShorthand => [ListStyleType, ListStylePosition, ListStyleImage] |value, target| {
      target.push(StyleDeclaration::list_style_type(value.style_type));
      target.push(StyleDeclaration::list_style_position(value.position));
      target.push(StyleDeclaration::list_style_image(value.image));
    },
    marker: Option<SvgResource> => [MarkerStart, MarkerMid, MarkerEnd] |value, target| {
      target.push(StyleDeclaration::marker_start(value.clone()));
      target.push(StyleDeclaration::marker_mid(value.clone()));
      target.push(StyleDeclaration::marker_end(value));
    },
    offset: OffsetShorthand => [OffsetPosition, OffsetPath, OffsetDistance, OffsetRotate, OffsetAnchor] |value, target| {
      target.push(StyleDeclaration::offset_position(value.position));
      target.push(StyleDeclaration::offset_path(value.path));
      target.push(StyleDeclaration::offset_distance(value.distance));
      target.push(StyleDeclaration::offset_rotate(value.rotate));
      target.push(StyleDeclaration::offset_anchor(value.anchor));
    },
    animation: Animations => [AnimationName, AnimationDuration, AnimationDelay, AnimationTimingFunction, AnimationIterationCount, AnimationDirection, AnimationFillMode, AnimationPlayState] |value, target| {
      split_layers!(value => duration, delay, timing_function, iteration_count, direction, fill_mode, play_state, name);
      target.push(StyleDeclaration::animation_duration(duration));
      target.push(StyleDeclaration::animation_delay(delay));
      target.push(StyleDeclaration::animation_timing_function(timing_function));
      target.push(StyleDeclaration::animation_iteration_count(iteration_count));
      target.push(StyleDeclaration::animation_direction(direction));
      target.push(StyleDeclaration::animation_fill_mode(fill_mode));
      target.push(StyleDeclaration::animation_play_state(play_state));
      target.push(StyleDeclaration::animation_name(name));
    },
    padding: Sides<Length> => [PaddingTop, PaddingRight, PaddingBottom, PaddingLeft],
    padding_inline: SpacePair<Length> => [PaddingInlineStart, PaddingInlineEnd],
    padding_block: SpacePair<Length> => [PaddingTop, PaddingBottom],
    // The block-axis and size logical properties map as in `writing-mode: horizontal-tb`, the
    // only writing mode takumi lays out.
    padding_block_start: Length => [PaddingTop],
    padding_block_end: Length => [PaddingBottom],
    margin: Sides<Length> => [MarginTop, MarginRight, MarginBottom, MarginLeft],
    margin_inline: SpacePair<Length> => [MarginInlineStart, MarginInlineEnd],
    margin_block: SpacePair<Length> => [MarginTop, MarginBottom],
    margin_block_start: Length => [MarginTop],
    margin_block_end: Length => [MarginBottom],
    inset: Sides<Length> => [Top, Right, Bottom, Left],
    inset_inline: SpacePair<Length> => [InsetInlineStart, InsetInlineEnd],
    inset_block: SpacePair<Length> => [Top, Bottom],
    inset_block_start: Length => [Top],
    inset_block_end: Length => [Bottom],
    inline_size: Size => [Width],
    block_size: Size => [Height],
    min_inline_size: Size => [MinWidth],
    min_block_size: Size => [MinHeight],
    max_inline_size: MaxSize => [MaxWidth],
    max_block_size: MaxSize => [MaxHeight],
    mask: MaskLayers => [MaskImage, MaskPosition, MaskSize, MaskRepeat, MaskClip, MaskOrigin, MaskComposite] |value, target| {
      split_layers!(value => clip, origin, composite, position, size, repeat, image);
      target.push(StyleDeclaration::mask_clip(clip));
      target.push(StyleDeclaration::mask_origin(origin));
      target.push(StyleDeclaration::mask_composite(composite));
      target.push(StyleDeclaration::mask_position(position));
      target.push(StyleDeclaration::mask_size(size));
      target.push(StyleDeclaration::mask_repeat(repeat));
      target.push(StyleDeclaration::mask_image(Some(image)));
    },
    gap: SpacePair<Gap> => [RowGap, ColumnGap],
    container: Container => [ContainerName, ContainerType] |value, target| {
      target.push(StyleDeclaration::container_name(value.name));
      target.push(StyleDeclaration::container_type(value.container_type));
    },
    flex_flow: FlexFlow => [FlexDirection, FlexWrap] |value, target| {
      target.push(StyleDeclaration::flex_direction(value.direction));
      target.push(StyleDeclaration::flex_wrap(value.wrap));
    },
    box_pack: BoxPack => [JustifyContent] |value, target| {
      target.push(StyleDeclaration::justify_content(value.into()));
    },
    box_align: BoxAlign => [AlignItems] |value, target| {
      target.push(StyleDeclaration::align_items(value.into()));
    },
    flex: Flex => [FlexGrow, FlexShrink, FlexBasis] |value, target| {
      target.push(StyleDeclaration::flex_grow(Some(FlexGrow(value.grow))));
      target.push(StyleDeclaration::flex_shrink(Some(FlexGrow(value.shrink))));
      target.push(StyleDeclaration::flex_basis(Some(value.basis)));
    },
    place_items: PlaceItems => [AlignItems, JustifyItems] |value, target| {
      target.push(StyleDeclaration::align_items(value.align));
      target.push(StyleDeclaration::justify_items(value.justify));
    },
    place_content: PlaceContent => [AlignContent, JustifyContent] |value, target| {
      target.push(StyleDeclaration::align_content(value.align));
      target.push(StyleDeclaration::justify_content(value.justify));
    },
    place_self: PlaceSelf => [AlignSelf, JustifySelf] |value, target| {
      target.push(StyleDeclaration::align_self(value.align));
      target.push(StyleDeclaration::justify_self(value.justify));
    },
    grid_column: GridLine => [GridColumnStart, GridColumnEnd] |value, target| {
      target.push(StyleDeclaration::grid_column_start(value.start));
      target.push(StyleDeclaration::grid_column_end(value.end));
    },
    grid_row: GridLine => [GridRowStart, GridRowEnd] |value, target| {
      target.push(StyleDeclaration::grid_row_start(value.start));
      target.push(StyleDeclaration::grid_row_end(value.end));
    },
    grid_template: GridTemplate => [GridTemplateRows, GridTemplateColumns, GridTemplateAreas] |value, target| {
      target.push(StyleDeclaration::grid_template_rows(value.rows));
      target.push(StyleDeclaration::grid_template_columns(value.columns));
      target.push(StyleDeclaration::grid_template_areas(value.areas));
    },
    grid: Grid => [GridTemplateRows, GridTemplateColumns, GridTemplateAreas, GridAutoFlow, GridAutoRows, GridAutoColumns] |value, target| {
      target.push(StyleDeclaration::grid_template_rows(value.template.rows));
      target.push(StyleDeclaration::grid_template_columns(value.template.columns));
      target.push(StyleDeclaration::grid_template_areas(value.template.areas));
      target.push(StyleDeclaration::grid_auto_flow(value.auto_flow));
      target.push(StyleDeclaration::grid_auto_rows(value.auto_rows));
      target.push(StyleDeclaration::grid_auto_columns(value.auto_columns));
    },
    grid_area: GridArea => [GridRowStart, GridColumnStart, GridRowEnd, GridColumnEnd] |value, target| {
      target.push(StyleDeclaration::grid_row_start(value.row_start));
      target.push(StyleDeclaration::grid_column_start(value.column_start));
      target.push(StyleDeclaration::grid_row_end(value.row_end));
      target.push(StyleDeclaration::grid_column_end(value.column_end));
    },
    border_radius: BorderRadius => [BorderTopLeftRadius, BorderTopRightRadius, BorderBottomRightRadius, BorderBottomLeftRadius] |value, target| {
      let radii = value.0;
      expand_shorthand!(radii, target, [BorderTopLeftRadius, BorderTopRightRadius, BorderBottomRightRadius, BorderBottomLeftRadius]);
    },
    corner_shape: Sides<Superellipse> => [CornerTopLeftShape, CornerTopRightShape, CornerBottomRightShape, CornerBottomLeftShape],
    border_width: Sides<LineWidth> => [BorderTopWidth, BorderRightWidth, BorderBottomWidth, BorderLeftWidth],
    border_inline_width: SpacePair<LineWidth> => [BorderInlineStartWidth, BorderInlineEndWidth],
    border_inline_style: SpacePair<BorderStyle> => [BorderInlineStartStyle, BorderInlineEndStyle],
    border_inline_color: SpacePair<ColorInput> => [BorderInlineStartColor, BorderInlineEndColor],
    border_block_style: SpacePair<BorderStyle> => [BorderTopStyle, BorderBottomStyle],
    border_block_color: SpacePair<ColorInput> => [BorderTopColor, BorderBottomColor],
    border_block_start_width: LineWidth => [BorderTopWidth],
    border_block_end_width: LineWidth => [BorderBottomWidth],
    border_block_start_style: BorderStyle => [BorderTopStyle],
    border_block_end_style: BorderStyle => [BorderBottomStyle],
    border_block_start_color: ColorInput => [BorderTopColor],
    border_block_end_color: ColorInput => [BorderBottomColor],
    border_block_width: SpacePair<LineWidth> => [BorderTopWidth, BorderBottomWidth],
    border: Border => [BorderTopWidth, BorderRightWidth, BorderBottomWidth, BorderLeftWidth, BorderTopStyle, BorderRightStyle, BorderBottomStyle, BorderLeftStyle, BorderTopColor, BorderRightColor, BorderBottomColor, BorderLeftColor] |value, target| {
      target.push(StyleDeclaration::border_top_width(value.width.clone()));
      target.push(StyleDeclaration::border_right_width(value.width.clone()));
      target.push(StyleDeclaration::border_bottom_width(value.width.clone()));
      target.push(StyleDeclaration::border_left_width(value.width));
      target.push(StyleDeclaration::border_top_style(value.style));
      target.push(StyleDeclaration::border_right_style(value.style));
      target.push(StyleDeclaration::border_bottom_style(value.style));
      target.push(StyleDeclaration::border_left_style(value.style));
      target.push(StyleDeclaration::border_top_color(value.color.clone()));
      target.push(StyleDeclaration::border_right_color(value.color.clone()));
      target.push(StyleDeclaration::border_bottom_color(value.color.clone()));
      target.push(StyleDeclaration::border_left_color(value.color));
    },
    border_top: Border => [BorderTopWidth, BorderTopStyle, BorderTopColor],
    border_right: Border => [BorderRightWidth, BorderRightStyle, BorderRightColor],
    border_bottom: Border => [BorderBottomWidth, BorderBottomStyle, BorderBottomColor],
    border_left: Border => [BorderLeftWidth, BorderLeftStyle, BorderLeftColor],
    border_inline: Border => [BorderInlineStartWidth, BorderInlineEndWidth, BorderInlineStartStyle, BorderInlineEndStyle, BorderInlineStartColor, BorderInlineEndColor] |value, target| {
      target.push(StyleDeclaration::border_inline_start_width(value.width.clone()));
      target.push(StyleDeclaration::border_inline_end_width(value.width));
      target.push(StyleDeclaration::border_inline_start_style(value.style));
      target.push(StyleDeclaration::border_inline_end_style(value.style));
      target.push(StyleDeclaration::border_inline_start_color(value.color.clone()));
      target.push(StyleDeclaration::border_inline_end_color(value.color));
    },
    border_inline_start: Border => [BorderInlineStartWidth, BorderInlineStartStyle, BorderInlineStartColor],
    border_inline_end: Border => [BorderInlineEndWidth, BorderInlineEndStyle, BorderInlineEndColor],
    border_block: Border => [BorderTopWidth, BorderBottomWidth, BorderTopStyle, BorderBottomStyle, BorderTopColor, BorderBottomColor] |value, target| {
      target.push(StyleDeclaration::border_top_width(value.width.clone()));
      target.push(StyleDeclaration::border_bottom_width(value.width));
      target.push(StyleDeclaration::border_top_style(value.style));
      target.push(StyleDeclaration::border_bottom_style(value.style));
      target.push(StyleDeclaration::border_top_color(value.color.clone()));
      target.push(StyleDeclaration::border_bottom_color(value.color));
    },
    border_block_start: Border => [BorderTopWidth, BorderTopStyle, BorderTopColor],
    border_block_end: Border => [BorderBottomWidth, BorderBottomStyle, BorderBottomColor],
    border_style: Sides<BorderStyle> => [BorderTopStyle, BorderRightStyle, BorderBottomStyle, BorderLeftStyle],
    border_color: Sides<ColorInput> => [BorderTopColor, BorderRightColor, BorderBottomColor, BorderLeftColor],
    outline: Border => [OutlineWidth, OutlineStyle, OutlineColor],
    overflow: SpacePair<Overflow> => [OverflowX, OverflowY],
    overflow_inline: Overflow => [OverflowX],
    overflow_block: Overflow => [OverflowY],
    background: Backgrounds => [BackgroundImage, BackgroundPosition, BackgroundSize, BackgroundRepeat, BackgroundColor, BackgroundClip, BackgroundOrigin] |value, target| {
      let mut value = value;
      let color = value.iter_mut().rev().find_map(|layer| layer.color.take()).unwrap_or_else(ColorInput::transparent);
      let clip = value.last().map(|layer| layer.clip).unwrap_or_default();
      let origin = value.last().map(|layer| layer.origin).unwrap_or_default();
      split_layers!(value => position, size, repeat, image);
      target.push(StyleDeclaration::background_position(position));
      target.push(StyleDeclaration::background_size(size));
      target.push(StyleDeclaration::background_repeat(repeat));
      target.push(StyleDeclaration::background_color(color));
      target.push(StyleDeclaration::background_clip(clip));
      target.push(StyleDeclaration::background_origin(origin));
      target.push(StyleDeclaration::background_image(Some(image)));
    },
    font_synthesis: FontSynthesis => [FontSynthesisWeight, FontSynthesisStyle, FontSynthesisSmallCaps] |value, target| {
      target.push(StyleDeclaration::font_synthesis_weight(value.weight));
      target.push(StyleDeclaration::font_synthesis_style(value.style));
      target.push(StyleDeclaration::font_synthesis_small_caps(value.small_caps));
    },
    font: FontShorthand => [FontStyle, FontVariantLigatures, FontVariantCaps, FontVariantNumeric, FontVariantEastAsian, FontVariantPosition, FontWeight, FontStretch, FontSize, LineHeight, FontFamily, FontOpticalSizing, FontKerning, FontFeatureSettings, FontVariationSettings, FontLanguageOverride] |value, target| {
      target.push(StyleDeclaration::font_style(value.style));
      target.push(StyleDeclaration::font_variant_ligatures(FontVariantLigatures::default()));
      target.push(StyleDeclaration::font_variant_caps(value.caps));
      target.push(StyleDeclaration::font_variant_numeric(FontVariantNumeric::default()));
      target.push(StyleDeclaration::font_variant_east_asian(FontVariantEastAsian::default()));
      target.push(StyleDeclaration::font_variant_position(FontVariantPosition::default()));
      target.push(StyleDeclaration::font_weight(value.weight));
      target.push(StyleDeclaration::font_stretch(value.stretch));
      target.push(StyleDeclaration::font_size(value.size));
      target.push(StyleDeclaration::line_height(value.line_height));
      target.push(StyleDeclaration::font_family(value.family));
      target.push(StyleDeclaration::font_optical_sizing(FontOpticalSizing::default()));
      target.push(StyleDeclaration::font_kerning(FontKerning::default()));
      target.push(StyleDeclaration::font_feature_settings(FontFeatureSettings::default()));
      target.push(StyleDeclaration::font_variation_settings(FontVariationSettings::default()));
      target.push(StyleDeclaration::font_language_override(FontLanguageOverride::default()));
    },
    font_variant: FontVariant => [FontVariantLigatures, FontVariantNumeric, FontVariantEastAsian, FontVariantCaps, FontVariantPosition] |value, target| {
      target.push(StyleDeclaration::font_variant_ligatures(value.ligatures));
      target.push(StyleDeclaration::font_variant_numeric(value.numeric));
      target.push(StyleDeclaration::font_variant_east_asian(value.east_asian));
      target.push(StyleDeclaration::font_variant_caps(value.caps));
      target.push(StyleDeclaration::font_variant_position(value.position));
    },
    webkit_text_stroke: Option<TextStroke> => [WebkitTextStrokeWidth, WebkitTextStrokeColor] |value, target| {
      target.push(StyleDeclaration::webkit_text_stroke_width(
        value.as_ref().map(|value| value.width.clone()),
      ));
      target.push(StyleDeclaration::webkit_text_stroke_color(
        value.and_then(|value| value.color),
      ));
    },
    text_decoration: TextDecoration => [TextDecorationLine, TextDecorationStyle, TextDecorationColor, TextDecorationThickness] |value, target| {
      target.push(StyleDeclaration::text_decoration_line(Some(value.line)));
      target.push(StyleDeclaration::text_decoration_style(value.style));
      target.push(StyleDeclaration::text_decoration_color(value.color));
      target.push(StyleDeclaration::text_decoration_thickness(value.thickness));
    },
    white_space: WhiteSpace => [TextWrapMode, WhiteSpaceCollapse] |value, target| {
      target.push(StyleDeclaration::text_wrap_mode(value.text_wrap_mode));
      target.push(StyleDeclaration::white_space_collapse(
        value.white_space_collapse,
      ));
    },
    text_wrap: TextWrap => [TextWrapMode, TextWrapStyle] |value, target| {
      target.push(StyleDeclaration::text_wrap_mode(value.mode));
      target.push(StyleDeclaration::text_wrap_style(value.style));
    },
    line_clamp: LineClamp => [MaxLines, BlockEllipsis, Continue] |value, target| {
      target.push(StyleDeclaration::max_lines(value.max_lines));
      target.push(StyleDeclaration::block_ellipsis(value.block_ellipsis));
      target.push(StyleDeclaration::r#continue(value.line_continue));
    },
    webkit_line_clamp: WebkitLineClamp => [MaxLines, BlockEllipsis, Continue] |value, target| {
      target.push(StyleDeclaration::max_lines(value.0.max_lines));
      target.push(StyleDeclaration::block_ellipsis(value.0.block_ellipsis));
      target.push(StyleDeclaration::r#continue(value.0.line_continue));
    },
  }
}

// Hand-written so that a `Length` still reaches the sizing longhands, which the
// CSS Sizing keywords moved off `Length`.
impl StyleDeclaration {
  /// Returns a declaration for this property.
  pub fn width(value: impl Into<Size>) -> Self {
    Self::Width(value.into())
  }

  /// Returns a declaration for this property.
  pub fn height(value: impl Into<Size>) -> Self {
    Self::Height(value.into())
  }

  /// Returns a declaration for this property.
  pub fn min_width(value: impl Into<Size>) -> Self {
    Self::MinWidth(value.into())
  }

  /// Returns a declaration for this property.
  pub fn min_height(value: impl Into<Size>) -> Self {
    Self::MinHeight(value.into())
  }
}
