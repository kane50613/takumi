use std::{
  fmt,
  mem::needs_drop,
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
  declaration::{
    property_id::snake_to_css_name,
    property_value::{PropertyMut, PropertyRef},
  },
  properties::*,
  values::*,
};

pub(crate) type ParsedDeclarations = SmallVec<[StyleDeclaration; 4]>;

#[inline(never)]
fn push_decl(target: &mut ParsedDeclarations, decl: StyleDeclaration) {
  target.push(decl);
}

#[inline]
fn clone_value<T: Clone>(value: &T) -> T {
  if needs_drop::<T>() {
    clone_owned(value)
  } else {
    value.clone()
  }
}

#[inline(never)]
fn clone_owned<T: Clone>(value: &T) -> T {
  value.clone()
}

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
  ($value:ident, $target:ident, [$($id:ident: $($field:tt).+),+]) => {
    $(push_decl($target, StyleDeclaration::$id($value.$($field).+));)+
  };
  ($value:ident, $target:ident, [$only:ident]) => {
    push_decl($target, StyleDeclaration::$only($value));
  };
  ($value:ident, $target:ident, [$x:ident, $y:ident]) => {
    push_decl($target, StyleDeclaration::$x($value.x));
    push_decl($target, StyleDeclaration::$y($value.y));
  };
  ($value:ident, $target:ident, [$width:ident, $style:ident, $color:ident]) => {
    push_decl($target, StyleDeclaration::$width($value.width));
    push_decl($target, StyleDeclaration::$style($value.style));
    push_decl($target, StyleDeclaration::$color($value.color));
  };
  ($value:ident, $target:ident, [$top:ident, $right:ident, $bottom:ident, $left:ident]) => {
    let [top, right, bottom, left] = $value.0;
    push_decl($target, StyleDeclaration::$top(top));
    push_decl($target, StyleDeclaration::$right(right));
    push_decl($target, StyleDeclaration::$bottom(bottom));
    push_decl($target, StyleDeclaration::$left(left));
  };
  ($value:ident, $target:ident, [$($id:ident = $expr:expr),+]) => {
    $(push_decl($target, StyleDeclaration::$id($expr));)+
  };
  ($value:ident, $target:ident, [$w1:ident,$w2:ident,$s1:ident,$s2:ident,$c1:ident,$c2:ident]) => {
    let width = SpacePair::from_single($value.width);
    let style = SpacePair::from_single($value.style);
    let color = SpacePair::from_single($value.color);
    expand_shorthand!(width, $target, [$w1,$w2]);
    expand_shorthand!(style, $target, [$s1,$s2]);
    expand_shorthand!(color, $target, [$c1,$c2]);
  };
  ($value:ident, $target:ident, [
    $wt:ident,$wr:ident,$wb:ident,$wl:ident,
    $st:ident,$sr:ident,$sb:ident,$sl:ident,
    $ct:ident,$cr:ident,$cb:ident,$cl:ident
  ]) => {
    let width = Sides::from($value.width);
    let style = Sides::from($value.style);
    let color = Sides::from($value.color);
    expand_shorthand!(width, $target, [$wt,$wr,$wb,$wl]);
    expand_shorthand!(style, $target, [$st,$sr,$sb,$sl]);
    expand_shorthand!(color, $target, [$ct,$cr,$cb,$cl]);
  };
}

impl PartialEq for StyleDeclaration {
  fn eq(&self, other: &Self) -> bool {
    match (self, other) {
      (Self::CustomProperty(name, value), Self::CustomProperty(other_name, other)) => {
        name == other_name && value == other
      }
      (Self::Deferred(deferred), Self::Deferred(other)) => deferred == other,
      (Self::VarRef(var_ref), Self::VarRef(other)) => var_ref == other,
      (Self::CssWideKeyword(longhand, keyword), Self::CssWideKeyword(other_longhand, other)) => {
        longhand == other_longhand && keyword == other
      }
      (Self::All(keyword), Self::All(other)) => keyword == other,
      _ => self
        .value()
        .zip(other.value())
        .is_some_and(|(value, other_value)| {
          self.longhand_id() == other.longhand_id() && value.equals(other_value)
        }),
    }
  }
}

#[macro_use]
mod macros;

define_style! {
  groups {
    /// Non-inherited fields Blink keeps on `ComputedStyleBase` itself rather than in a group.
    base_data: StyleBaseData {
      display: Display,
      position: Position where priority = First,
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
      justify_self: AlignItems where parse = AlignItems::parse_self,
      align_content: JustifyContent where parse = JustifyContent::parse_align_content,
      justify_items: AlignItems,
      align_self: AlignItems where parse = AlignItems::parse_self,
      flex_wrap: FlexWrap,
      outline_style: BorderStyle,
      object_fit: ObjectFit where anonymous = true,
      r#continue: Continue where alias = "continue",
      unicode_bidi: UnicodeBidi,
      text_decoration_style: TextDecorationStyle,
      break_before: BreakBetween where alias = "page_break_before",
      break_after: BreakBetween where alias = "page_break_after",
      break_inside: BreakInside where alias = "page_break_inside",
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
      clip: Clip,
      clip_path: Option<BasicShape>,
      column_gap: Gap where alias = "grid_column_gap",
      content: ContentValue,
      counter_increment: CounterIncrement,
      counter_reset: CounterReset,
      counter_set: CounterSet,
      filter: Filters,
      flex_basis: Option<FlexBasis>,
      flex_grow: Option<FlexGrow> where missing = (FlexGrow(0.0)),
      page: PageName,
    }
    /// Blink's `misc->misc2` field group, which Blink nests in `misc`.
    misc2_data: StyleMisc2Data {
      flex_line_count: FlexLineCount,
      flex_shrink: Option<FlexGrow> where missing = (FlexGrow(1.0)),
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
      outline_offset: Length where parse = Length::parse_fixed,
      outline_width: LineWidth where non_negative = true,
      rotate: Option<Angle>,
      row_gap: Gap where alias = "grid_row_gap",
      scale: Option<SpacePair<PercentageNumber>> where parse = parse_scale_property,
      text_box_trim: TextBoxTrim,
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
    inherited_data: StyleInheritedData [inherited] {
      text_transform: TextTransform,
      font_style: FontStyle where priority = Font,
      font_stretch: FontStretch where priority = Font,
      color: ColorInput where priority = Font,
      color_scheme: ColorSchemes where priority = First,
      font_size: FontSize where priority = Font where non_negative = true,
      font_family: FontFamily where priority = Font,
      line_height: LineHeight where non_negative = true,
      font_weight: FontWeight where priority = Font,
      font_variation_settings: FontVariationSettings where priority = Font,
      font_feature_settings: FontFeatureSettings where priority = Font,
      font_variant_ligatures: FontVariantLigatures where priority = Font,
      font_variant_numeric: FontVariantNumeric where priority = Font,
      font_variant_east_asian: FontVariantEastAsian where priority = Font,
      font_variant_caps: FontVariantCaps where priority = Font,
      font_variant_position: FontVariantPosition where priority = Font,
      font_kerning: FontKerning where priority = Font,
      font_optical_sizing: FontOpticalSizing where priority = Font,
      font_language_override: FontLanguageOverride where priority = Font,
      font_synthesis_weight: FontSynthesic where priority = Font,
      font_synthesis_style: FontSynthesic where priority = Font,
      font_synthesis_small_caps: FontSynthesic where priority = Font,
      text_align: TextAlign,
      text_align_last: TextAlignLast,
      letter_spacing: Length where parse = Length::parse_spacing,
      word_spacing: Length where parse = Length::parse_spacing,
      white_space_collapse: WhiteSpaceCollapse,
      text_wrap_mode: TextWrapMode,
      text_wrap_style: TextWrapStyle,
      direction: Direction where priority = Font,
      visibility: Visibility,
      caption_side: CaptionSide,
      border_collapse: BorderCollapse,
      empty_cells: EmptyCells,
      border_spacing: BorderSpacing,
      list_style_position: ListStylePosition,
    }
    /// Blink's `misc-inherited` field group: its rarely set inherited fields under eight bits.
    misc_inherited_data: StyleMiscInheritedData [inherited] {
      accent_color: AccentColor,
      stroke_linejoin: LineJoin,
      text_underline_position: TextUnderlinePosition,
      text_decoration_skip_ink: TextDecorationSkipInk,
      image_rendering: ImageScalingAlgorithm,
      overflow_wrap: OverflowWrap where alias = "word_wrap",
      word_break: WordBreak,
      line_break: LineBreak,
      hyphens: Hyphens,
      text_justify: TextJustify,
      clip_rule: FillRule,
    }
    /// Blink's `misc-inherited->misc-inherited1` field group, which Blink nests in `misc-inherited`.
    misc_inherited1_data: StyleMiscInherited1Data [inherited] {
      block_ellipsis: BlockEllipsis,
      hyphenate_character: HyphenateCharacter,
      list_style_image: ListStyleImage,
      list_style_type: ListStyleType,
      orphans: MinLines,
      tab_size: TabSize,
      text_box_edge: TextBoxEdge,
      text_fit: TextFit,
      text_indent: TextIndent,
      text_shadow: Option<TextShadows>,
      text_underline_offset: TextUnderlineOffset,
      webkit_text_fill_color: Option<ColorInput> where missing = current_color,
      webkit_text_stroke_color: Option<ColorInput> where missing = (ColorInput::CurrentColor),
      webkit_text_stroke_width: Option<Length>
        where non_negative = true
        where parse = parse_line_width_length,
      widows: MinLines,
    }
    /// Blink's `svginherited` field group.
    svg_inherited_data: StyleSvgInheritedData [inherited] {
      color_interpolation: ColorInterpolation,
      color_interpolation_filters: ColorInterpolation = ColorInterpolation::LinearRgb,
      dominant_baseline: DominantBaseline,
      fill_rule: FillRule,
      paint_order: PaintOrder,
      shape_rendering: ShapeRendering,
      text_anchor: TextAnchor,
    }
    /// Blink's `svginherited->fill` field group.
    svg_fill_data: StyleSvgFillData [inherited] {
      fill: SvgPaint = SvgPaint::Color(ColorInput::Value(AbsoluteColor::BLACK)),
      fill_opacity: PercentageNumber,
    }
    /// Blink's `svginherited->stroke` field group, but for `stroke-linejoin`, which `misc_inherited_data` keeps.
    svg_stroke_data: StyleSvgStrokeData [inherited] {
      stroke: SvgPaint = SvgPaint::None,
      stroke_width: Length where non_negative = true where mode = SvgAttribute = Length::Px(1.0),
      stroke_opacity: PercentageNumber,
      stroke_dasharray: Option<StrokeDasharray>,
      stroke_dashoffset: Length where mode = SvgAttribute = Length::zero(),
      stroke_linecap: LineCap,
      stroke_miterlimit: StrokeMiterlimit,
    }
    /// Blink's `svginherited->resources` field group.
    svg_resources_data: StyleSvgResourcesData [inherited] {
      marker_start: Option<SvgResource>,
      marker_mid: Option<SvgResource>,
      marker_end: Option<SvgResource>,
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
    list_style: ListStyleShorthand => [ListStyleType: style_type, ListStylePosition: position, ListStyleImage: image],
    marker: Option<SvgResource> => |value| [
      MarkerStart = value.clone(),
      MarkerMid = value.clone(),
      MarkerEnd = value,
    ],
    offset: OffsetShorthand => [OffsetPosition: position, OffsetPath: path, OffsetDistance: distance, OffsetRotate: rotate, OffsetAnchor: anchor],
    animation: Animations => |value| {
      split_layers!(value => duration, delay, timing_function, iteration_count, direction, fill_mode, play_state, name);
    } [
      AnimationDuration = duration,
      AnimationDelay = delay,
      AnimationTimingFunction = timing_function,
      AnimationIterationCount = iteration_count,
      AnimationDirection = direction,
      AnimationFillMode = fill_mode,
      AnimationPlayState = play_state,
      AnimationName = name,
    ],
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
    mask: MaskLayers => |value| {
      split_layers!(value => clip, origin, composite, position, size, repeat, image);
    } [
      MaskClip = clip,
      MaskOrigin = origin,
      MaskComposite = composite,
      MaskPosition = position,
      MaskSize = size,
      MaskRepeat = repeat,
      MaskImage = Some(image),
    ],
    gap: SpacePair<Gap> where alias = "grid_gap" => [RowGap, ColumnGap],
    container: Container => [ContainerName: name, ContainerType: container_type],
    flex_flow: FlexFlow => [FlexDirection: direction, FlexWrap: wrap],
    box_pack: BoxPack => |value| [
      JustifyContent = value.into(),
    ],
    box_align: BoxAlign => |value| [
      AlignItems = value.into(),
    ],
    flex: Flex => |value| [
      FlexGrow = Some(FlexGrow(value.grow)),
      FlexShrink = Some(FlexGrow(value.shrink)),
      FlexBasis = Some(value.basis),
    ],
    place_items: PlaceItems => [AlignItems: align, JustifyItems: justify],
    place_content: PlaceContent where parse = PlaceContent::parse_place_content => [AlignContent: align, JustifyContent: justify],
    place_self: PlaceSelf where parse = PlaceSelf::parse_self => [AlignSelf: align, JustifySelf: justify],
    grid_column: GridLine => [GridColumnStart: start, GridColumnEnd: end],
    grid_row: GridLine => [GridRowStart: start, GridRowEnd: end],
    grid_template: GridTemplate => [GridTemplateRows: rows, GridTemplateColumns: columns, GridTemplateAreas: areas],
    grid: Grid => [GridTemplateRows: template.rows, GridTemplateColumns: template.columns, GridTemplateAreas: template.areas, GridAutoFlow: auto_flow, GridAutoRows: auto_rows, GridAutoColumns: auto_columns],
    grid_area: GridArea => [GridRowStart: row_start, GridColumnStart: column_start, GridRowEnd: row_end, GridColumnEnd: column_end],
    border_radius: BorderRadius => |value| { let [tl, tr, br, bl] = value.0.0; } [BorderTopLeftRadius = tl, BorderTopRightRadius = tr, BorderBottomRightRadius = br, BorderBottomLeftRadius = bl],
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
    border: Border => [BorderTopWidth, BorderRightWidth, BorderBottomWidth, BorderLeftWidth, BorderTopStyle, BorderRightStyle, BorderBottomStyle, BorderLeftStyle, BorderTopColor, BorderRightColor, BorderBottomColor, BorderLeftColor],
    border_top: Border => [BorderTopWidth, BorderTopStyle, BorderTopColor],
    border_right: Border => [BorderRightWidth, BorderRightStyle, BorderRightColor],
    border_bottom: Border => [BorderBottomWidth, BorderBottomStyle, BorderBottomColor],
    border_left: Border => [BorderLeftWidth, BorderLeftStyle, BorderLeftColor],
    border_inline: Border => [BorderInlineStartWidth, BorderInlineEndWidth, BorderInlineStartStyle, BorderInlineEndStyle, BorderInlineStartColor, BorderInlineEndColor],
    border_inline_start: Border => [BorderInlineStartWidth, BorderInlineStartStyle, BorderInlineStartColor],
    border_inline_end: Border => [BorderInlineEndWidth, BorderInlineEndStyle, BorderInlineEndColor],
    border_block: Border => [BorderTopWidth, BorderBottomWidth, BorderTopStyle, BorderBottomStyle, BorderTopColor, BorderBottomColor],
    border_block_start: Border => [BorderTopWidth, BorderTopStyle, BorderTopColor],
    border_block_end: Border => [BorderBottomWidth, BorderBottomStyle, BorderBottomColor],
    border_style: Sides<BorderStyle> => [BorderTopStyle, BorderRightStyle, BorderBottomStyle, BorderLeftStyle],
    border_color: Sides<ColorInput> => [BorderTopColor, BorderRightColor, BorderBottomColor, BorderLeftColor],
    outline: Border => [OutlineWidth, OutlineStyle, OutlineColor],
    overflow: SpacePair<Overflow> => [OverflowX, OverflowY],
    overflow_inline: Overflow => [OverflowX],
    overflow_block: Overflow => [OverflowY],
    background: Backgrounds => |value| {
      let mut value = value;
      let color = value.iter_mut().rev().find_map(|layer| layer.color.take()).unwrap_or_else(ColorInput::transparent);
      let clip = value.last().map(|layer| layer.clip).unwrap_or_default();
      let origin = value.last().map(|layer| layer.origin).unwrap_or_default();
      split_layers!(value => position, size, repeat, image);
    } [
      BackgroundPosition = position,
      BackgroundSize = size,
      BackgroundRepeat = repeat,
      BackgroundColor = color,
      BackgroundClip = clip,
      BackgroundOrigin = origin,
      BackgroundImage = Some(image),
    ],
    font_synthesis: FontSynthesis => [FontSynthesisWeight: weight, FontSynthesisStyle: style, FontSynthesisSmallCaps: small_caps],
    font: FontShorthand => |value| [
      FontStyle = value.style,
      FontVariantLigatures = Default::default(),
      FontVariantCaps = value.caps,
      FontVariantNumeric = Default::default(),
      FontVariantEastAsian = Default::default(),
      FontVariantPosition = Default::default(),
      FontWeight = value.weight,
      FontStretch = value.stretch,
      FontSize = value.size,
      LineHeight = value.line_height,
      FontFamily = value.family,
      FontOpticalSizing = Default::default(),
      FontKerning = Default::default(),
      FontFeatureSettings = Default::default(),
      FontVariationSettings = Default::default(),
      FontLanguageOverride = Default::default(),
    ],
    font_variant: FontVariant => [FontVariantLigatures: ligatures, FontVariantNumeric: numeric, FontVariantEastAsian: east_asian, FontVariantCaps: caps, FontVariantPosition: position],
    webkit_text_stroke: Option<TextStroke> => |value| {
      let (width, color) = value.map_or((None, None), |stroke| (Some(stroke.width), stroke.color));
    } [
      WebkitTextStrokeWidth = width,
      WebkitTextStrokeColor = color,
    ],
    text_box: TextBox => [TextBoxTrim: trim, TextBoxEdge: edge],
    text_decoration: TextDecoration => |value| [
      TextDecorationLine = Some(value.line),
      TextDecorationStyle = value.style,
      TextDecorationColor = value.color,
      TextDecorationThickness = value.thickness,
    ],
    white_space: WhiteSpace => [TextWrapMode: text_wrap_mode, WhiteSpaceCollapse: white_space_collapse],
    text_wrap: TextWrap => [TextWrapMode: mode, TextWrapStyle: style],
    line_clamp: LineClamp => [MaxLines: max_lines, BlockEllipsis: block_ellipsis, Continue: line_continue],
    webkit_line_clamp: WebkitLineClamp => [MaxLines: 0.max_lines, BlockEllipsis: 0.block_ellipsis, Continue: 0.line_continue],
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
