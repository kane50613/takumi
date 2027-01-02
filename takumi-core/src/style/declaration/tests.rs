use std::{rc::Rc, str::FromStr};

use cssparser::Parser;
use serde_json::{from_value, json};

use crate::style::{
  CssWideKeyword, DeclarationOrigin, LonghandId, PropertyId, PropertyMask, ShorthandId,
  StyleDeclarationBlock, resolve_var_references,
};
use crate::{
  context::{BoxStyle, RenderResources},
  geometry::Size,
  resources::font::Fonts,
  style::{
    Angle, Color, ColorInput, ComputedStyle, CustomProperties, DeferredDeclaration, FromCssStr,
    IgnoredDeclaration, IgnoredReason, Length, ParseMode, PercentageNumber, SizingContext,
    SpacePair, Stamped, Style, StyleBaseData, StyleBoxData, StyleDeclaration, StyleSvgData, ToCss,
    properties::{Size as SizeValue, *},
    values::*,
  },
  viewport::Viewport,
};

fn sizing(font_size: f32) -> SizingContext {
  SizingContext::builder()
    .viewport(Viewport::new((1200, 630)))
    .font_size(font_size)
    .line_height(0.0)
    .ch(font_size / 2.0)
    .ex(font_size / 2.0)
    .build()
}

fn style_with(declarations: impl IntoIterator<Item = StyleDeclaration>) -> Style {
  let mut style = Style::default();
  for declaration in declarations {
    style.push(declaration, false);
  }
  style
}

fn parse_declarations(name: &str, css: &str) -> StyleDeclarationBlock {
  let mut parser = Parser::new(css);
  let declarations_result =
    StyleDeclarationBlock::parse(name, &mut parser, DeclarationOrigin::StyleSheet);
  assert!(declarations_result.is_ok());
  declarations_result.unwrap_or_default()
}

fn parse_declarations_is_err(name: &str, css: &str) -> bool {
  let mut parser = Parser::new(css);
  StyleDeclarationBlock::parse(name, &mut parser, DeclarationOrigin::StyleSheet).is_err()
}

/// `style` with the `style`-object declaration of `property` an invalid `value` dropped.
fn dropped(mut style: Style, property: &str, value: &str) -> Style {
  style.declarations.ignored.push(IgnoredDeclaration::new(
    property,
    value,
    IgnoredReason::InvalidValue,
    DeclarationOrigin::StyleObject,
  ));
  style
}

/// An invalid value drops its declaration, as a browser drops one in a `style` attribute, and the
/// rest of the object still applies.
#[test]
fn an_invalid_value_drops_only_its_declaration() {
  assert_eq!(
    from_value::<Style>(json!({ "width": "10px", "height": "-1.5%" })).ok(),
    Some(dropped(
      Style::default().width(Length::Px(10.0)),
      "height",
      "-1.5%"
    ))
  );
}

#[test]
fn deeply_nested_calc_keeps_the_previous_width() {
  let value = format!("calc({}20px{})", "(".repeat(75), ")".repeat(75));
  let block = StyleDeclarationBlock::parse_loosy(&format!("width: 10px; width: {value}"));
  assert_eq!(block.ignored.len(), 1);
  assert_eq!(block.ignored[0].reason, IgnoredReason::InvalidValue);
  assert_eq!(block.ignored[0].value, value);

  let mut style = Style::default();
  style.append_block(block);
  let computed = style.inherit(&ComputedStyle::default());
  assert_eq!(computed.box_data.width, SizeValue::Length(Length::Px(10.0)));
}

fn inherited_style_from_pairs(
  declarations: impl IntoIterator<Item = (&'static str, &'static str)>,
  parent: &ComputedStyle,
) -> ComputedStyle {
  let mut style = Style::default();
  for (name, value) in declarations {
    style.append_block(parse_declarations(name, value));
  }
  style.inherit(parent)
}

/// The style the declarations `pairs` compute to under the initial one.
fn computed(pairs: impl IntoIterator<Item = (&'static str, &'static str)>) -> ComputedStyle {
  inherited_style_from_pairs(pairs, &ComputedStyle::default())
}

fn resolve_var(
  specified_value: &str,
  custom_properties: impl IntoIterator<Item = (&'static str, &'static str)>,
) -> Option<String> {
  let mut properties = CustomProperties::default();

  for (name, value) in custom_properties {
    properties.set(name, value.to_owned());
  }

  resolve_var_references(specified_value, &properties)
}

#[test]
fn inline_declarations_override_tailwind() {
  let mut tw_style = style_with([
    StyleDeclaration::width(Length::Rem(10.0)),
    StyleDeclaration::height(Length::Rem(20.0)),
    StyleDeclaration::color(ColorInput::from(Color([255, 0, 0, 255]))),
  ]);
  let inline_style = style_with([StyleDeclaration::width(Length::Px(100.0))]);

  tw_style.append_block(inline_style.declarations);

  let resolved = tw_style.inherit(&ComputedStyle::default());
  assert_eq!(resolved.box_data.width, Length::Px(100.0).into());
  assert_eq!(resolved.box_data.height, Length::Rem(20.0).into());
  assert_eq!(
    resolved.inherited_data.color,
    ColorInput::from(Color([255, 0, 0, 255]))
  );
}

#[test]
fn test_deserialize_numeric_opacity_preserves_fraction() -> Result<(), serde_json::Error> {
  let style = from_value::<Style>(json!({ "opacity": 0.3 }))?;
  let computed = style.inherit(&ComputedStyle::default());

  assert_eq!(computed.svg_data.opacity, PercentageNumber(0.3));
  Ok(())
}

#[test]
fn a_unitless_length_is_px_only_in_a_style_object_or_an_svg_property()
-> Result<(), serde_json::Error> {
  let text = style_with(
    StyleDeclarationBlock::parse_loosy(
      "font-size: 20px; font-size: 12; text-indent: 5; margin-top: 0; stroke-width: 3",
    )
    .declarations,
  )
  .inherit(&ComputedStyle::default());
  let object = from_value::<Style>(json!({ "fontSize": 12, "lineHeight": 1.5, "textIndent": 5 }))?
    .inherit(&ComputedStyle::default());

  assert_eq!(
    text.inherited_data.font_size,
    FontSize::Length(Length::Px(20.0))
  );
  assert_eq!(text.misc_inherited1_data.text_indent.amount, Length::zero());
  assert_eq!(text.box_data.margin_top, Length::Px(0.0));
  assert_eq!(text.svg_stroke_data.stroke_width, Length::Px(3.0));
  assert_eq!(
    object.inherited_data.font_size,
    FontSize::Length(Length::Px(12.0))
  );
  assert_eq!(object.inherited_data.line_height, LineHeight::Unitless(1.5));
  assert_eq!(
    object.misc_inherited1_data.text_indent.amount,
    Length::Px(5.0)
  );
  Ok(())
}

fn computed_from_text(css: &str) -> ComputedStyle {
  style_with(StyleDeclarationBlock::parse_loosy(css).declarations)
    .inherit(&ComputedStyle::default())
}

#[test]
fn an_invalid_unitless_length_drops_the_whole_declaration() {
  let margins = computed_from_text("margin-inline: 1px 2px; margin-inline: 10px 20").box_data;

  assert_eq!(
    (margins.margin_left.clone(), margins.margin_right.clone()),
    (Length::Px(1.0), Length::Px(2.0))
  );
}

#[test]
fn a_gradient_stop_takes_no_unitless_number() {
  for css in [
    "background-image: linear-gradient(red 0.25, blue 100%)",
    "background-image: conic-gradient(red 0.25, blue)",
  ] {
    assert_eq!(
      computed_from_text(css).background_data.background_image,
      None,
      "{css}"
    );
  }

  for css in [
    "background-image: linear-gradient(red 0, blue 100%)",
    "background-image: linear-gradient(red 12px, blue 25%)",
    "background-image: conic-gradient(red 0, blue 90deg)",
  ] {
    assert_ne!(
      computed_from_text(css).background_data.background_image,
      None,
      "{css}"
    );
  }
}

#[test]
fn a_polygon_vertex_takes_both_coordinates() {
  for css in [
    "clip-path: polygon(0 10, 100% 0, 0 100%)",
    "clip-path: polygon(0, 100% 0, 0 100%)",
  ] {
    assert_eq!(computed_from_text(css).misc1_data.clip_path, None, "{css}");
  }

  assert_ne!(
    computed_from_text("clip-path: polygon(0 10px, 100% 0, 0 100%)")
      .misc1_data
      .clip_path,
    None
  );
}

/// The JSX presets ship these as a camel-case style object.
#[test]
fn test_deserialize_list_style_properties() -> Result<(), serde_json::Error> {
  let style = from_value::<Style>(json!({
    "display": "list-item",
    "listStyleType": "decimal",
    "listStylePosition": "inside",
  }))?;
  let computed = style.inherit(&ComputedStyle::default());

  assert_eq!(computed.base_data.display, Display::ListItem);
  assert_eq!(
    computed.misc_inherited1_data.list_style_type,
    ListStyleType::Decimal
  );
  assert_eq!(
    computed.inherited_data.list_style_position,
    ListStylePosition::Inside
  );
  Ok(())
}

/// Declaration counts on the two sides of `split_importance`, for a style
/// object deserialized the way a node's `style` field is.
fn importance_split(value: serde_json::Value) -> Result<(usize, usize), serde_json::Error> {
  let (normal, important) = from_value::<Style>(value)?.declarations.split_importance();

  Ok((normal.declarations.len(), important.declarations.len()))
}

/// A value the parser cannot read to its end drops its declaration rather than truncating it.
#[test]
fn an_inline_value_parses_entirely() {
  assert_eq!(
    from_value::<Style>(json!({ "width": "55px" })).ok(),
    Some(Style::default().width(Length::Px(55.0)))
  );
  assert_eq!(
    from_value::<Style>(json!({ "width": "55px zzz" })).ok(),
    Some(dropped(Style::default(), "width", "55px zzz"))
  );
  assert_eq!(
    from_value::<Style>(json!({ "width": "55px 99px" })).ok(),
    Some(dropped(Style::default(), "width", "55px 99px"))
  );
}

#[test]
fn inline_important_marks_the_declaration() -> Result<(), serde_json::Error> {
  assert_eq!(importance_split(json!({ "width": "55px" }))?, (1, 0));
  assert_eq!(
    importance_split(json!({ "width": "55px !important" }))?,
    (0, 1)
  );
  assert_eq!(
    importance_split(json!({ "width": "55px !IMPORTANT" }))?,
    (0, 1)
  );
  assert_eq!(
    importance_split(json!({ "--brand": "red !important" }))?,
    (0, 1)
  );
  assert_eq!(
    importance_split(json!({ "color": "inherit !important" }))?,
    (0, 1)
  );
  assert_eq!(
    importance_split(json!({ "width": "var(--w) !important" }))?,
    (0, 1)
  );
  Ok(())
}

#[test]
fn grid_shorthands_end_before_important() -> Result<(), serde_json::Error> {
  assert_eq!(
    importance_split(json!({ "grid": "10px / auto-flow 20px !important" }))?,
    (0, 6)
  );
  assert_eq!(
    importance_split(json!({ "gridTemplate": "\"a\" 10px / 20px !important" }))?,
    (0, 3)
  );
  assert_eq!(
    importance_split(json!({ "gridTemplateAreas": "\"a\" !important" }))?,
    (0, 1)
  );
  Ok(())
}

/// The bang is a token, so one inside a string belongs to the value.
#[test]
fn inline_important_reads_as_a_token() -> Result<(), serde_json::Error> {
  assert_eq!(
    importance_split(json!({ "content": "\"!important\"" }))?,
    (1, 0)
  );
  assert_eq!(
    importance_split(json!({ "content": "\"a\" !important" }))?,
    (0, 1)
  );
  assert_eq!(
    from_value::<Style>(json!({ "width": "55px !nope" })).ok(),
    Some(dropped(Style::default(), "width", "55px !nope"))
  );
  Ok(())
}

/// A `style` attribute reaches the engine through `parse_loosy`, and a `var()`
/// value defers instead of parsing, so the marker has to survive the scan that
/// spots the function.
#[test]
fn a_deferred_value_keeps_its_important_marker() {
  let block = StyleDeclarationBlock::parse_loosy("width: var(--w) !important");
  assert!(block.has_important());
  assert_eq!(
    block.declarations.as_slice(),
    [StyleDeclaration::Deferred(DeferredDeclaration {
      property: PropertyId::Longhand(LonghandId::Width),
      specified_value: "var(--w)".to_owned(),
    })],
  );

  let normal = StyleDeclarationBlock::parse_loosy("width: var(--w)");
  assert!(!normal.has_important());
}

#[test]
fn test_deserialize_skips_null_declarations() -> Result<(), serde_json::Error> {
  let style = from_value::<Style>(json!({ "color": null, "opacity": 0.3 }))?;
  let computed = style.inherit(&ComputedStyle::default());

  assert_eq!(computed.svg_data.opacity, PercentageNumber(0.3));
  assert_eq!(
    computed.inherited_data.color,
    ComputedStyle::default().inherited_data.color
  );
  Ok(())
}

fn feature_tags(style: &ComputedStyle, letter_spacing: bool) -> Vec<(String, u16)> {
  style
    .resolved_font_features(letter_spacing, style.inherited_data.font_variant_caps)
    .iter()
    .map(|feature| {
      (
        String::from_utf8_lossy(&feature.tag.to_bytes()).into_owned(),
        feature.value,
      )
    })
    .collect()
}

#[test]
fn font_variant_longhands_expand_to_features() {
  let style = computed([
    ("font-variant-numeric", "tabular-nums ordinal"),
    ("font-variant-caps", "all-small-caps"),
    ("font-variant-east-asian", "traditional ruby"),
    ("font-variant-position", "super"),
  ]);

  assert_eq!(
    feature_tags(&style, false),
    vec![
      ("tnum".into(), 1),
      ("ordn".into(), 1),
      ("trad".into(), 1),
      ("ruby".into(), 1),
      ("c2sc".into(), 1),
      ("smcp".into(), 1),
      ("sups".into(), 1),
    ],
  );
}

#[test]
fn font_variant_ligatures_none_disables_defaults() {
  let style = computed([("font-variant-ligatures", "none")]);

  assert_eq!(
    feature_tags(&style, false),
    vec![
      ("liga".into(), 0),
      ("clig".into(), 0),
      ("dlig".into(), 0),
      ("hlig".into(), 0),
      ("calt".into(), 0),
    ],
  );
}

#[test]
fn letter_spacing_disables_ligatures_but_not_feature_settings() {
  let style = computed([
    ("font-variant-ligatures", "common-ligatures contextual"),
    ("font-feature-settings", "\"calt\" 1"),
  ]);

  assert_eq!(
    feature_tags(&style, true),
    vec![
      ("liga".into(), 0),
      ("clig".into(), 0),
      ("dlig".into(), 0),
      ("hlig".into(), 0),
      ("calt".into(), 0),
      ("calt".into(), 1),
    ],
  );
}

#[test]
fn font_kerning_expands_to_kern_feature() {
  let auto = computed([("font-kerning", "auto")]);
  assert!(feature_tags(&auto, false).is_empty());

  let normal = computed([("font-kerning", "normal")]);
  assert_eq!(feature_tags(&normal, false), vec![("kern".into(), 1)],);

  let none = computed([("font-kerning", "none")]);
  assert_eq!(feature_tags(&none, false), vec![("kern".into(), 0)],);
}

#[test]
fn font_feature_settings_override_font_kerning() {
  let style = computed([
    ("font-kerning", "none"),
    ("font-feature-settings", "\"kern\" 1"),
  ]);

  assert_eq!(
    feature_tags(&style, false),
    vec![("kern".into(), 0), ("kern".into(), 1)],
  );
}

#[test]
fn font_variant_shorthand_distributes_and_settings_win() {
  let style = computed([
    ("font-variant", "common-ligatures tabular-nums small-caps"),
    // explicit feature-settings is appended last so it overrides the variant tag
    ("font-feature-settings", "\"tnum\" 0"),
  ]);

  let tags = feature_tags(&style, false);
  assert_eq!(tags.first(), Some(&("liga".to_string(), 1)));
  assert!(tags.contains(&("smcp".to_string(), 1)));
  // both tnum entries present; the last (settings) wins under swash's last-tag semantics
  assert_eq!(tags.last(), Some(&("tnum".to_string(), 0)));
}

#[test]
fn property_id_accepts_kebab_and_camel_case() {
  let padding_left_kebab = PropertyId::from_kebab_case("padding-left");
  let padding_left_camel = PropertyId::from_camel_case("paddingLeft");
  assert_ne!(padding_left_kebab, PropertyId::Ignored);
  assert_ne!(padding_left_camel, PropertyId::Ignored);
  assert_eq!(padding_left_kebab, padding_left_camel);

  let webkit_text_fill_color_kebab = PropertyId::from_kebab_case("-webkit-text-fill-color");
  let webkit_text_fill_color_camel = PropertyId::from_camel_case("WebkitTextFillColor");
  assert_ne!(webkit_text_fill_color_kebab, PropertyId::Ignored);
  assert_ne!(webkit_text_fill_color_camel, PropertyId::Ignored);
  assert_eq!(
    webkit_text_fill_color_kebab,
    PropertyId::Longhand(LonghandId::WebkitTextFillColor)
  );
  assert_eq!(
    webkit_text_fill_color_camel,
    PropertyId::Longhand(LonghandId::WebkitTextFillColor)
  );
}

#[test]
fn custom_properties_map_to_custom_property_id() {
  assert_eq!(
    PropertyId::from_kebab_case("--padding-left"),
    PropertyId::Custom
  );
  assert_eq!(
    PropertyId::from_kebab_case("--webkit-mask-image"),
    PropertyId::Custom
  );
}

#[test]
fn property_id_accepts_webkit_aliases() {
  let line_clamp = PropertyId::Shorthand(ShorthandId::LineClamp);

  assert_eq!(PropertyId::from_kebab_case("line-clamp"), line_clamp);
  assert_eq!(PropertyId::from_camel_case("lineClamp"), line_clamp);
  assert_eq!(
    PropertyId::from_kebab_case("-webkit-line-clamp"),
    PropertyId::Shorthand(ShorthandId::WebkitLineClamp)
  );
  assert_eq!(
    PropertyId::from_camel_case("WebkitLineClamp"),
    PropertyId::Shorthand(ShorthandId::WebkitLineClamp)
  );
  assert_eq!(
    PropertyId::from_kebab_case("-webkit-text-fill-color"),
    PropertyId::Longhand(LonghandId::WebkitTextFillColor)
  );
  assert_eq!(
    PropertyId::from_kebab_case("-webkit-text-stroke-color"),
    PropertyId::Longhand(LonghandId::WebkitTextStrokeColor)
  );
  assert_eq!(
    PropertyId::from_camel_case("WebkitTextStroke"),
    PropertyId::Shorthand(ShorthandId::WebkitTextStroke)
  );
  assert_eq!(
    PropertyId::from_kebab_case("-webkit-mask-image"),
    PropertyId::Longhand(LonghandId::MaskImage)
  );
}

/// `-webkit-line-clamp` collapses lines only in a vertical legacy box.
#[test]
fn webkit_line_clamp_needs_a_vertical_webkit_box() {
  let style = |declarations: &[(&str, &str)]| {
    let mut style = Style::default();

    for (name, value) in declarations {
      style.append_block(parse_declarations(name, value));
    }

    let mut computed = style.inherit(&ComputedStyle::default());

    computed.make_all_computed(&sizing(16.0));
    computed
  };

  let legacy = style(&[
    ("display", "-webkit-box"),
    ("-webkit-box-orient", "vertical"),
    ("-webkit-line-clamp", "2"),
  ]);
  let bare = style(&[("-webkit-line-clamp", "2")]);
  let flex_column = style(&[
    ("display", "flex"),
    ("flex-direction", "column"),
    ("-webkit-line-clamp", "2"),
  ]);
  let horizontal = style(&[("display", "-webkit-box"), ("-webkit-line-clamp", "2")]);
  let overridden = style(&[("line-clamp", "4"), ("-webkit-line-clamp", "4")]);

  assert_eq!(legacy.line_clamp(), Some(MaxLines::from(2)));
  assert_eq!(legacy.base_data.display, Display::FlowRoot);
  assert_eq!(bare.line_clamp(), None);
  assert_eq!(flex_column.line_clamp(), None);
  assert_eq!(horizontal.line_clamp(), None);
  assert_eq!(overridden.line_clamp(), None);
}

#[test]
fn parse_webkit_line_clamp_matches_line_clamp() {
  let mut line_clamp = Style::default();
  line_clamp.append_block(parse_declarations("line-clamp", "2"));

  let mut webkit_line_clamp = Style::default();
  webkit_line_clamp.append_block(parse_declarations("-webkit-line-clamp", "2"));

  let webkit = webkit_line_clamp.inherit(&ComputedStyle::default());
  let plain = line_clamp.inherit(&ComputedStyle::default());
  assert_eq!(webkit.misc3_data.max_lines, MaxLines::from(2));
  assert_eq!(webkit.misc3_data.max_lines, plain.misc3_data.max_lines);
  assert_eq!(
    webkit.misc_inherited1_data.block_ellipsis,
    plain.misc_inherited1_data.block_ellipsis
  );
}

#[test]
fn line_clamp_shorthand_expands_to_longhands() {
  let mut parent = Style::default();
  parent.append_block(parse_declarations("line-clamp", "3 \"...\""));
  let parent = parent.inherit(&ComputedStyle::default());

  assert_eq!(parent.misc3_data.max_lines, MaxLines::from(3));
  assert_eq!(
    parent.misc_inherited1_data.block_ellipsis,
    BlockEllipsis::String("...".to_owned())
  );
  assert_eq!(parent.misc_data.r#continue, Continue::Collapse);

  // Only `block-ellipsis` inherits; `max-lines` and `continue` do not.
  let child = Style::default().inherit(&parent);
  assert_eq!(child.misc3_data.max_lines, MaxLines::AUTO);
  assert_eq!(child.misc_data.r#continue, Continue::Normal);
  assert_eq!(
    child.misc_inherited1_data.block_ellipsis,
    BlockEllipsis::String("...".to_owned())
  );
}

#[test]
fn continue_property_resolves_by_name() {
  let continue_id = PropertyId::Longhand(LonghandId::Continue);
  assert_eq!(PropertyId::from_kebab_case("continue"), continue_id);
  assert_eq!(PropertyId::from_camel_case("continue"), continue_id);
}

#[test]
fn property_id_accepts_legacy_page_break_aliases() {
  assert_eq!(
    PropertyId::from_kebab_case("page-break-before"),
    PropertyId::Longhand(LonghandId::BreakBefore)
  );
  assert_eq!(
    PropertyId::from_camel_case("pageBreakAfter"),
    PropertyId::Longhand(LonghandId::BreakAfter)
  );
  assert_eq!(
    PropertyId::from_kebab_case("page-break-inside"),
    PropertyId::Longhand(LonghandId::BreakInside)
  );
}

#[test]
fn property_id_accepts_legacy_gap_aliases() {
  assert_eq!(
    PropertyId::from_kebab_case("grid-gap"),
    PropertyId::Shorthand(ShorthandId::Gap)
  );
  assert_eq!(
    PropertyId::from_camel_case("gridGap"),
    PropertyId::Shorthand(ShorthandId::Gap)
  );
  assert_eq!(
    PropertyId::from_kebab_case("grid-row-gap"),
    PropertyId::Longhand(LonghandId::RowGap)
  );
  assert_eq!(
    PropertyId::from_camel_case("gridColumnGap"),
    PropertyId::Longhand(LonghandId::ColumnGap)
  );
}

#[test]
fn parse_text_fit_values() {
  let cases = [
    (
      "none",
      TextFit {
        mode: TextFitMode::None,
        target: TextFitTarget::Consistent,
        limit: None,
      },
    ),
    (
      "grow",
      TextFit {
        mode: TextFitMode::Grow,
        target: TextFitTarget::Consistent,
        limit: None,
      },
    ),
    (
      "shrink",
      TextFit {
        mode: TextFitMode::Shrink,
        target: TextFitTarget::Consistent,
        limit: None,
      },
    ),
    (
      "grow per-line 200%",
      TextFit {
        mode: TextFitMode::Grow,
        target: TextFitTarget::PerLine,
        limit: Some(2.0),
      },
    ),
    (
      "shrink consistent 50%",
      TextFit {
        mode: TextFitMode::Shrink,
        target: TextFitTarget::Consistent,
        limit: Some(0.5),
      },
    ),
  ];

  for (input, expected) in cases {
    let declarations = parse_declarations("text-fit", input);
    assert_eq!(
      declarations.iter().collect::<Vec<_>>(),
      vec![&StyleDeclaration::text_fit(expected)]
    );
  }
}

#[test]
fn parse_text_fit_rejects_duplicate_components() {
  for input in ["grow shrink", "grow per-line consistent", "grow 120% 140%"] {
    assert!(parse_declarations_is_err("text-fit", input));
  }
}

#[test]
fn parse_style_declaration_parses_z_index_values() {
  let numeric = parse_declarations("z-index", "8");
  assert_eq!(
    numeric.iter().collect::<Vec<_>>(),
    vec![&StyleDeclaration::z_index(ZIndex::Integer(8))]
  );

  let auto = parse_declarations("z-index", "auto");
  assert_eq!(
    auto.iter().collect::<Vec<_>>(),
    vec![&StyleDeclaration::z_index(ZIndex::Auto)]
  );
}

#[test]
fn parse_style_declaration_expands_shorthands_in_order() {
  let declarations = parse_declarations("padding", "1px 2px");

  assert_eq!(
    declarations.iter().collect::<Vec<_>>(),
    vec![
      &StyleDeclaration::padding_top(Length::Px(1.0)),
      &StyleDeclaration::padding_right(Length::Px(2.0)),
      &StyleDeclaration::padding_bottom(Length::Px(1.0)),
      &StyleDeclaration::padding_left(Length::Px(2.0)),
    ]
  );
}

#[test]
fn unordered_components_keep_their_grammar_order() {
  for (property, first, second) in [
    ("list-style", "inside none", "none inside"),
    ("border", "solid red 2px", "2px solid red"),
    (
      "text-decoration",
      "underline red overline",
      "red underline overline",
    ),
    (
      "text-indent",
      "hanging 2em each-line",
      "2em each-line hanging",
    ),
    ("flex-flow", "wrap row-reverse", "row-reverse wrap"),
    ("white-space", "nowrap preserve", "pre"),
    ("text-wrap", "balance nowrap", "nowrap balance"),
  ] {
    assert!(
      parse_declarations(property, first)
        .iter()
        .eq(parse_declarations(property, second).iter()),
      "{property}: {first}"
    );
  }
  for (property, invalid) in [
    ("text-indent", "each-line each-line 2em"),
    ("flex-flow", "column row"),
    ("list-style", "inside outside"),
    ("text-transform", "uppercase lowercase"),
  ] {
    assert!(
      parse_declarations_is_err(property, invalid),
      "{property}: {invalid}"
    );
  }
}

#[test]
fn parse_style_declaration_expands_flex_flow() {
  let declarations = parse_declarations("flex-flow", "wrap row-reverse");

  assert_eq!(
    declarations.iter().collect::<Vec<_>>(),
    vec![
      &StyleDeclaration::flex_direction(FlexDirection::RowReverse),
      &StyleDeclaration::flex_wrap(FlexWrap::Wrap),
    ]
  );
}

#[test]
fn parse_style_declaration_expands_place_items() {
  let declarations = parse_declarations("place-items", "center stretch");

  assert_eq!(
    declarations.iter().collect::<Vec<_>>(),
    vec![
      &StyleDeclaration::align_items(AlignItems::Center),
      &StyleDeclaration::justify_items(AlignItems::Stretch),
    ]
  );
}

#[test]
fn parse_style_declaration_expands_place_content() {
  let declarations = parse_declarations("place-content", "space-between center");

  assert_eq!(
    declarations.iter().collect::<Vec<_>>(),
    vec![
      &StyleDeclaration::align_content(JustifyContent::SpaceBetween),
      &StyleDeclaration::justify_content(JustifyContent::Center),
    ]
  );
}

#[test]
fn parse_style_declaration_expands_place_self() {
  let declarations = parse_declarations("place-self", "end stretch");

  assert_eq!(
    declarations.iter().collect::<Vec<_>>(),
    vec![
      &StyleDeclaration::align_self(AlignItems::End),
      &StyleDeclaration::justify_self(AlignItems::Stretch),
    ]
  );
}

#[test]
fn parse_align_items_safe_keywords() {
  assert_eq!(
    parse_declarations("align-items", "safe center")
      .iter()
      .collect::<Vec<_>>(),
    vec![&StyleDeclaration::align_items(AlignItems::SafeCenter)]
  );
  assert_eq!(
    parse_declarations("align-items", "unsafe flex-end")
      .iter()
      .collect::<Vec<_>>(),
    vec![&StyleDeclaration::align_items(AlignItems::FlexEnd)]
  );
  assert!(parse_declarations_is_err("align-items", "safe stretch"));
  assert!(parse_declarations_is_err("align-items", "safe"));
}

#[test]
fn parse_justify_content_safe_keywords() {
  assert_eq!(
    parse_declarations("justify-content", "safe flex-start")
      .iter()
      .collect::<Vec<_>>(),
    vec![&StyleDeclaration::justify_content(
      JustifyContent::SafeFlexStart
    )]
  );
  assert!(parse_declarations_is_err(
    "justify-content",
    "safe space-between"
  ));
}

#[test]
fn parse_place_items_safe_keywords() {
  assert_eq!(
    parse_declarations("place-items", "safe start safe end")
      .iter()
      .collect::<Vec<_>>(),
    vec![
      &StyleDeclaration::align_items(AlignItems::SafeStart),
      &StyleDeclaration::justify_items(AlignItems::SafeEnd),
    ]
  );
}

#[test]
fn parse_style_declaration_expands_grid_row_shorthand() {
  let declarations = parse_declarations("grid-row", "span 2 / 5");

  assert_eq!(
    declarations.iter().collect::<Vec<_>>(),
    vec![
      &StyleDeclaration::grid_row_start(GridPlacement::span(2)),
      &StyleDeclaration::grid_row_end(GridPlacement::Line(5)),
    ]
  );
}

#[test]
fn omitted_grid_lines_repeat_only_bare_names() {
  for (short, full) in [
    ("header", "header / header / header / header"),
    ("2 / nav", "2 / nav / auto / nav"),
    ("span 2 / 3 / main", "span 2 / 3 / main / auto"),
  ] {
    assert!(
      parse_declarations("grid-area", short)
        .iter()
        .eq(parse_declarations("grid-area", full).iter()),
      "{short}"
    );
  }
  for property in ["grid-row", "grid-column", "grid-area", "container"] {
    assert!(parse_declarations_is_err(property, "main /"), "{property}");
  }
}

#[test]
fn parse_style_declaration_expands_grid_area_shorthand() {
  let declarations = parse_declarations("grid-area", "header / sidebar");

  assert_eq!(
    declarations.iter().collect::<Vec<_>>(),
    vec![
      &StyleDeclaration::grid_row_start(GridPlacement::Named("header".to_string())),
      &StyleDeclaration::grid_column_start(GridPlacement::Named("sidebar".to_string())),
      &StyleDeclaration::grid_row_end(GridPlacement::Named("header".to_string())),
      &StyleDeclaration::grid_column_end(GridPlacement::Named("sidebar".to_string())),
    ]
  );
}

#[test]
fn parse_style_declaration_supports_legacy_grid_gap_aliases() {
  let row_gap = parse_declarations("grid-row-gap", "4px");
  assert_eq!(
    row_gap.iter().collect::<Vec<_>>(),
    vec![&StyleDeclaration::row_gap(Gap::Length(Length::Px(4.0)))]
  );

  let column_gap = parse_declarations("grid-column-gap", "3px");
  assert_eq!(
    column_gap.iter().collect::<Vec<_>>(),
    vec![&StyleDeclaration::column_gap(Gap::Length(Length::Px(3.0)))]
  );

  let gap = parse_declarations("grid-gap", "1px 2px");
  assert_eq!(
    gap.iter().collect::<Vec<_>>(),
    vec![
      &StyleDeclaration::row_gap(Gap::Length(Length::Px(1.0))),
      &StyleDeclaration::column_gap(Gap::Length(Length::Px(2.0))),
    ]
  );
}

#[test]
fn parse_legacy_box_properties_lower_to_flex() {
  let orient = parse_declarations("-webkit-box-orient", "vertical");
  assert_eq!(
    orient.iter().collect::<Vec<_>>(),
    vec![&StyleDeclaration::box_orient(BoxOrient::Vertical)]
  );

  let inline_axis = parse_declarations("-webkit-box-orient", "inline-axis");
  assert_eq!(
    inline_axis.iter().collect::<Vec<_>>(),
    vec![&StyleDeclaration::box_orient(BoxOrient::Horizontal)]
  );

  let pack = parse_declarations("-webkit-box-pack", "justify");
  assert_eq!(
    pack.iter().collect::<Vec<_>>(),
    vec![&StyleDeclaration::justify_content(
      JustifyContent::SpaceBetween
    )]
  );

  let align = parse_declarations("-webkit-box-align", "center");
  assert_eq!(
    align.iter().collect::<Vec<_>>(),
    vec![&StyleDeclaration::align_items(AlignItems::Center)]
  );
}

#[test]
fn parse_style_declaration_expands_border_side_shorthands() {
  let border_top = parse_declarations("border-top", "2px solid red");
  assert_eq!(
    border_top.iter().collect::<Vec<_>>(),
    vec![
      &StyleDeclaration::border_top_width(LineWidth::Length(Length::Px(2.0))),
      &StyleDeclaration::border_top_style(BorderStyle::Solid),
      &StyleDeclaration::border_top_color(ColorInput::named("red")),
    ]
  );

  let border_left = parse_declarations("border-left", "solid #00ff00");
  assert_eq!(
    border_left.iter().collect::<Vec<_>>(),
    vec![
      &StyleDeclaration::border_left_width(LineWidth::default()),
      &StyleDeclaration::border_left_style(BorderStyle::Solid),
      &StyleDeclaration::border_left_color(ColorInput::from(Color([0, 255, 0, 255]))),
    ]
  );
}

#[test]
fn color_scheme_inherits_and_rejects_an_invalid_value() {
  let parent = computed([("color-scheme", "dark")]);
  let child = inherited_style_from_pairs([], &parent);

  assert!(parse_declarations_is_err("color-scheme", "light 1px"));
  for important in ["dark !important", "light dark only !important"] {
    let style = computed([("color-scheme", important)]);

    assert_eq!(
      style.inherited_data.color_scheme.to_css_string(),
      important.trim_end_matches(" !important"),
      "{important}"
    );
  }
  assert_eq!(child.inherited_data.color_scheme.to_css_string(), "dark");
}

#[test]
fn a_shorthand_takes_light_dark() {
  let style = computed([
    ("--c", "light-dark(red, blue)"),
    ("border", "1px solid var(--c)"),
  ]);

  assert_eq!(
    style.box_data.border_top_width,
    LineWidth::Length(Length::Px(1.0))
  );
  assert_eq!(style.box_data.border_top_style, BorderStyle::Solid);
  assert_eq!(
    Ok(style.surround_data.border_top_color.clone()),
    ColorInput::from_css_str("light-dark(red, blue)")
  );
}

#[test]
fn parse_style_declaration_expands_border_style_and_color_shorthands() {
  let border_style = parse_declarations("border-style", "dashed hidden");
  assert_eq!(
    border_style.iter().collect::<Vec<_>>(),
    vec![
      &StyleDeclaration::border_top_style(BorderStyle::Dashed),
      &StyleDeclaration::border_right_style(BorderStyle::Hidden),
      &StyleDeclaration::border_bottom_style(BorderStyle::Dashed),
      &StyleDeclaration::border_left_style(BorderStyle::Hidden),
    ]
  );

  let border_color = parse_declarations("border-color", "red green blue yellow");
  assert_eq!(
    border_color.iter().collect::<Vec<_>>(),
    vec![
      &StyleDeclaration::border_top_color(ColorInput::named("red")),
      &StyleDeclaration::border_right_color(ColorInput::named("green")),
      &StyleDeclaration::border_bottom_color(ColorInput::named("blue")),
      &StyleDeclaration::border_left_color(ColorInput::named("yellow")),
    ]
  );
}

#[test]
fn parse_style_declaration_ignores_unknown_properties() {
  let declarations = parse_declarations("not-a-real-property", "123");

  assert!(declarations.iter().next().is_none());
}

#[test]
fn style_declaration_block_from_str_parses_multiple_declarations() {
  let declarations = StyleDeclarationBlock::from_str("color: #ff0000; padding: 1px 2px;")
    .expect("declarations should parse");

  assert_eq!(
    declarations.iter().collect::<Vec<_>>(),
    vec![
      &StyleDeclaration::color(ColorInput::from(Color([255, 0, 0, 255]))),
      &StyleDeclaration::padding_top(Length::Px(1.0)),
      &StyleDeclaration::padding_right(Length::Px(2.0)),
      &StyleDeclaration::padding_bottom(Length::Px(1.0)),
      &StyleDeclaration::padding_left(Length::Px(2.0)),
    ]
  );
}

#[test]
fn style_declaration_block_from_str_tracks_important_declarations() {
  let declarations = StyleDeclarationBlock::from_str("color: inherit !important;")
    .expect("declarations should parse");

  assert_eq!(
    declarations.iter().collect::<Vec<_>>(),
    vec![&StyleDeclaration::CssWideKeyword(
      LonghandId::Color,
      CssWideKeyword::Inherit,
    )]
  );
  assert!(
    declarations
      .important_longhands()
      .contains(&LonghandId::Color)
  );
}

#[test]
fn style_attribute_important_after_multi_token_values() {
  let block = StyleDeclarationBlock::parse_loosy(
    "background: red !important; border-bottom: 8px solid red !important",
  );
  let ignored = &block.ignored;

  assert!(
    ignored.is_empty(),
    "no declaration should be dropped: {ignored:?}"
  );
  for longhand in [LonghandId::BackgroundColor, LonghandId::BorderBottomColor] {
    assert!(
      block.important_longhands().contains(&longhand),
      "{longhand:?} should be important"
    );
  }
}

#[test]
fn style_declaration_block_collect_style_fetch_tasks_collects_url_images() {
  let background_url = "https://placehold.co/80x80/22c55e/white";
  let mask_url = "https://placehold.co/40x40/000000/white";
  let declarations = StyleDeclarationBlock::from(style_with([
    StyleDeclaration::background_image(Some(
      [
        BackgroundImage::Url(background_url.into()),
        BackgroundImage::None,
      ]
      .into(),
    )),
    StyleDeclaration::mask_image(Some([BackgroundImage::Url(mask_url.into())].into())),
  ]));

  assert_eq!(
    declarations.image_urls().collect::<Vec<_>>(),
    vec![background_url, mask_url]
  );
}

#[test]
fn test_needs_offscreen_compositing_for_clip_path_and_mask_image() {
  let mut style = ComputedStyle::default();
  assert!(!style.needs_offscreen_compositing());

  style.misc1_data_mut().clip_path = BasicShape::from_css_str("inset(10px)").ok();
  assert!(style.needs_offscreen_compositing());

  style.misc1_data_mut().clip_path = None;
  style.misc2_data_mut().mask_image =
    Some([BackgroundImage::Url("https://example.com/mask.png".into())].into());
  assert!(style.needs_offscreen_compositing());
}

#[test]
fn test_is_z_index_applicable_matches_supported_scope() {
  let mut style = ComputedStyle {
    box_data: Rc::new(Stamped::new(StyleBoxData {
      z_index: ZIndex::Integer(2),
      ..Default::default()
    })),
    base_data: Rc::new(Stamped::new(StyleBaseData {
      position: Position::Relative,
      ..Default::default()
    })),
    ..Default::default()
  };
  assert!(style.is_z_index_applicable(false));

  style.base_data_mut().position = Position::Absolute;
  assert!(style.is_z_index_applicable(false));

  // `z-index` does not apply to a static element.
  style.base_data_mut().position = Position::Static;
  assert!(!style.is_z_index_applicable(false));

  style.base_data_mut().position = Position::Relative;
  style.box_data_mut().z_index = ZIndex::Auto;
  assert!(!style.is_z_index_applicable(false));
}

#[test]
fn test_creates_stacking_context_from_z_index_scope() {
  let mut style = ComputedStyle {
    base_data: Rc::new(Stamped::new(StyleBaseData {
      position: Position::Relative,
      ..Default::default()
    })),
    box_data: Rc::new(Stamped::new(StyleBoxData {
      z_index: ZIndex::Integer(1),
      ..Default::default()
    })),
    ..Default::default()
  };

  assert!(style.creates_stacking_context(false));

  style.base_data_mut().position = Position::Absolute;
  assert!(style.creates_stacking_context(false));
}

#[test]
fn test_offset_properties_parse_from_css() {
  let style = computed([
    ("offset-path", "path('M 0 0 L 100 0')"),
    ("offset-distance", "25%"),
    ("offset-rotate", "reverse 30deg"),
  ]);

  assert!(matches!(
    style.misc3_data.offset_path,
    Some(OffsetPath::Shape(BasicShape::Path(_)))
  ));
  assert_eq!(style.misc3_data.offset_distance, Length::Percentage(25.0));
  assert_eq!(
    style.misc3_data.offset_rotate,
    OffsetRotate::Reverse(Angle::new(30.0))
  );
}

#[test]
fn test_offset_shorthand_expands() {
  let style = computed([("offset", "ray(45deg closest-side) 10px auto / 100% 0%")]);

  assert!(matches!(
    style.misc3_data.offset_path,
    Some(OffsetPath::Ray(_))
  ));
  assert_eq!(style.misc3_data.offset_distance, Length::Px(10.0));
  assert_eq!(
    style.misc3_data.offset_rotate,
    OffsetRotate::Auto(Angle::zero())
  );
  assert!(matches!(
    style.misc3_data.offset_anchor,
    OffsetAnchor::Position(_)
  ));
}

#[test]
fn test_offset_path_moves_element_onto_path_and_creates_stacking_context() {
  let mut style = ComputedStyle::default();
  let sizing = sizing(16.0);
  let border_box = Size {
    width: 100.0,
    height: 40.0,
  };

  style.misc3_data_mut().offset_path = OffsetPath::from_css_str("path('M 0 0 L 100 0')").ok();
  style.misc3_data_mut().offset_distance = Length::Percentage(50.0);

  assert!(style.creates_stacking_context(false));

  // The default offset-anchor is transform-origin (the box center). At 50% the
  // anchor lands on the path midpoint (50, 0).
  let context = BoxStyle::root(
    RenderResources::builder()
      .fonts(Fonts::default().snapshot())
      .build(),
    sizing,
  )
  .with_style(style);
  let local = context.local_transform(border_box.width, border_box.height);
  let (placed_x, placed_y) = local.transform_point(50.0, 20.0);
  assert!((placed_x - 50.0).abs() < 0.5, "x = {}", placed_x);
  assert!(placed_y.abs() < 0.5, "y = {}", placed_y);
}

#[test]
fn test_relative_position_participates_in_positioned_paint_bucket() {
  let style = ComputedStyle {
    base_data: Rc::new(Stamped::new(StyleBaseData {
      position: Position::Relative,
      ..Default::default()
    })),
    ..Default::default()
  };
  assert!(style.participates_in_positioned_paint_bucket(false));
}

#[test]
fn test_transform_related_property_creates_stacking_context() {
  let mut style = ComputedStyle::default();

  assert!(!style.creates_stacking_context(false));

  style.svg_data_mut().transform = Some([Transform::Rotate(Angle::new(0.0))].into());
  assert!(style.creates_stacking_context(false));

  style.svg_data_mut().transform = None;
  style.base_data_mut().position = Position::Fixed;
  assert!(style.creates_stacking_context(false));
}

#[test]
fn test_transform_creates_stacking_context_without_offscreen_compositing() {
  let style = ComputedStyle {
    svg_data: Rc::new(Stamped::new(StyleSvgData {
      transform: Some([Transform::Rotate(Angle::new(10.0))].into()),
      ..Default::default()
    })),
    ..Default::default()
  };

  assert!(style.creates_stacking_context(false));
  assert!(!style.needs_offscreen_compositing());
}

#[test]
fn test_position_absolute_blockifies_inline_display() {
  let mut style = style_with([
    StyleDeclaration::display(Display::Inline),
    StyleDeclaration::position(Position::Absolute),
  ])
  .inherit(&ComputedStyle::default());

  let sizing = sizing(16.0);

  style.make_all_computed(&sizing);

  assert_eq!(style.base_data.display, Display::Block);
}

#[test]
fn test_outline_style_alone_keeps_the_initial_outline_width() {
  let mut style = style_with([StyleDeclaration::outline_style(BorderStyle::Solid)])
    .inherit(&ComputedStyle::default());

  let sizing = sizing(16.0);

  style.make_all_computed(&sizing);

  assert_ne!(
    style.misc3_data.outline_width,
    LineWidth::Length(Length::zero())
  );
}

#[test]
fn test_inherited_em_text_lengths_are_computed_once() {
  let mut parent = style_with([
    StyleDeclaration::font_size(Length::Em(2.0).into()),
    StyleDeclaration::letter_spacing(Length::Em(1.0)),
    StyleDeclaration::line_height(LineHeight::Length(Length::Em(1.5))),
  ])
  .inherit(&ComputedStyle::default());
  parent.make_all_computed(&sizing(32.0));

  let inherited_child = Style::default().inherit(&parent);
  let inherited_child_sizing = sizing(32.0);
  let inherited_font_size = inherited_child
    .inherited_data
    .font_size
    .to_px(&inherited_child_sizing, inherited_child_sizing.font_size);
  assert_eq!(inherited_font_size, 32.0);

  let child_with_own_font_size =
    style_with([StyleDeclaration::font_size(Length::Px(10.0).into())]).inherit(&parent);
  let child_sizing = sizing(10.0);

  let inherited_letter_spacing = child_with_own_font_size
    .inherited_data
    .letter_spacing
    .to_px(&child_sizing, child_sizing.font_size);
  assert_eq!(inherited_letter_spacing, 32.0);

  let inherited_line_height = match &child_with_own_font_size.inherited_data.line_height {
    LineHeight::Length(length) => length.to_px(&child_sizing, child_sizing.font_size),
    _ => 0.0,
  };
  assert_eq!(inherited_line_height, 48.0);
}

#[test]
fn a_width_takes_what_its_variables_substitute() {
  type Pairs = &'static [(&'static str, &'static str)];
  let cases: &[(Pairs, Length)] = &[
    // `var()` resolves local custom property.
    (
      &[("--size", "24px"), ("width", "var(--size)")],
      Length::Px(24.0),
    ),
    // `var()` uses fallback when missing.
    (&[("width", "var(--missing, 18px)")], Length::Px(18.0)),
    // `var()` resolves custom property declared later on same element.
    (
      &[("width", "var(--card-width)"), ("--card-width", "24px")],
      Length::Px(24.0),
    ),
    // `var()` does not parse an unused invalid fallback.
    (
      &[("--ok", "10px"), ("width", "var(--ok, var(--missing))")],
      Length::Px(10.0),
    ),
    // `var()` cycle members are invalid but dependent fallbacks resolve.
    (
      &[
        ("--a", "var(--a, 10px)"),
        ("--b", "var(--a, 30px)"),
        ("width", "var(--b, 20px)"),
      ],
      Length::Px(30.0),
    ),
    // `var()` does not evaluate fallback references when primary is valid.
    (
      &[
        ("--b", "10px"),
        ("--a", "var(--b, var(--a))"),
        ("width", "var(--a, 20px)"),
      ],
      Length::Px(10.0),
    ),
    // `var()` drops invalid declaration without fallback.
    (&[("width", "var(--missing)")], Length::Auto),
    // `var()` uses fallback for cycles.
    (
      &[
        ("--a", "var(--b)"),
        ("--b", "var(--a)"),
        ("width", "var(--a, 14px)"),
      ],
      Length::Px(14.0),
    ),
    // `var()` rejects non custom property name.
    (&[("width", "var(size, 18px)")], Length::Auto),
    // A substituted value is syntax-checked as a whole, so `24px 10px` is invalid
    // at computed-value time rather than a `24px` the trailing tokens follow.
    //
    // Ref: https://drafts.csswg.org/css-variables-1/#invalid-variables
    (
      &[("--size", "24px"), ("width", "var(--size) 10px")],
      Length::Auto,
    ),
    // `var()` rejects missing separator in function.
    (
      &[("--size", "24px"), ("width", "var(--size 18px)")],
      Length::Auto,
    ),
    // `var()` supports nested fallback chains.
    (
      &[
        ("--backup", "22px"),
        ("width", "var(--missing, var(--backup, 14px))"),
      ],
      Length::Px(22.0),
    ),
    // `var()` drops declaration when substitution stays invalid.
    (&[("--size", "red"), ("width", "var(--size)")], Length::Auto),
  ];

  for (pairs, width) in cases {
    let style = computed(pairs.iter().copied());

    assert_eq!(style.box_data.width, width.clone().into(), "{pairs:?}");
  }
}

#[test]
fn test_var_supports_nested_custom_properties() {
  let style = computed([
    ("--space-base", "12px"),
    ("--space", "var(--space-base)"),
    ("padding-left", "var(--space)"),
  ]);

  assert_eq!(style.box_data.padding_left, Length::Px(12.0));
}

#[test]
fn text_fit_inherits_from_the_parent() {
  let parent = computed([("text-fit", "shrink")]);
  let child = inherited_style_from_pairs([], &parent);

  assert_eq!(
    child.misc_inherited1_data.text_fit.mode,
    TextFitMode::Shrink
  );
}

#[test]
fn test_var_inherits_custom_properties_from_parent() {
  let parent = computed([("--card-width", "320px")]);
  let child = inherited_style_from_pairs([("width", "var(--card-width)")], &parent);

  assert_eq!(child.box_data.width, Length::Px(320.0).into());
}

/// Chromium computes custom properties on the declaring element before inheritance.
#[test]
fn test_var_alias_inherits_the_parent_computed_value() {
  let root = computed([
    ("--background", "10px"),
    ("--panel-width", "var(--background)"),
  ]);
  let dark = inherited_style_from_pairs([("--background", "20px")], &root);
  let child = inherited_style_from_pairs([("width", "var(--panel-width)")], &dark);

  assert_eq!(child.box_data.width, Length::Px(10.0).into());
}

#[test]
fn test_var_substitution_preserves_adjacent_token_boundaries() {
  let resolved = resolve_var("var(--n)px", [("--n", "10")]);

  assert_eq!(resolved.as_deref(), Some("10/**/px"));
  let style = computed([("--n", "10"), ("width", "var(--n)px")]);
  assert_eq!(style.box_data.width, Length::Auto.into());
}

#[test]
fn test_var_resolves_inside_shorthand() {
  let style = computed([
    ("--block", "6px"),
    ("--inline", "10px"),
    ("padding", "var(--block) var(--inline)"),
  ]);

  assert_eq!(style.box_data.padding_top, Length::Px(6.0));
  assert_eq!(style.box_data.padding_right, Length::Px(10.0));
  assert_eq!(style.box_data.padding_bottom, Length::Px(6.0));
  assert_eq!(style.box_data.padding_left, Length::Px(10.0));
}

#[test]
fn test_var_resolves_inside_nested_functions() {
  let resolved = resolve_var("calc(var(--space) + 2px)", [("--space", "8px")]);

  assert_eq!(resolved.as_deref(), Some("calc(8px + 2px)"));
}

#[test]
fn test_var_resolves_inside_nested_blocks() {
  let resolved = resolve_var(
    "(var(--x)) [var(--y)] {var(--z)}",
    [("--x", "1px"), ("--y", "2px"), ("--z", "3px")],
  );

  assert_eq!(resolved.as_deref(), Some("(1px) [2px] {3px}"));
}

#[test]
fn test_var_gives_up_on_exponential_fan_out() {
  let mut custom_properties = CustomProperties::default();
  custom_properties.set("--l0", "x".to_owned());
  for level in 1..=24 {
    custom_properties.set(
      &format!("--l{level}"),
      format!("var(--l{prev})var(--l{prev})", prev = level - 1),
    );
  }

  let resolved = resolve_var_references("var(--l24)", &custom_properties);

  assert_eq!(resolved, None);
}

#[test]
fn test_var_gives_up_on_deeply_nested_blocks() {
  let specified_value = format!("{}1px{}", "(".repeat(200), ")".repeat(200));
  let resolved = resolve_var_references(&specified_value, &CustomProperties::default());

  assert_eq!(resolved, None);
}

#[test]
fn test_property_mask_iter_yields_only_set_bits_in_order() {
  let mut mask = PropertyMask::new();
  mask.insert(LonghandId::Width);
  mask.insert(LonghandId::Color);
  mask.insert(LonghandId::ALL[LonghandId::COUNT - 1]);

  let collected: Vec<_> = mask.iter().collect();
  let mut expected = [
    LonghandId::Width,
    LonghandId::Color,
    LonghandId::ALL[LonghandId::COUNT - 1],
  ];
  expected.sort_by_key(|id| id.index());

  assert_eq!(collected, expected);
  assert_eq!(PropertyMask::new().iter().count(), 0);
}

#[test]
fn test_var_defers_when_property_parser_accepts_a_prefix() {
  // https://github.com/kane50613/takumi/issues/712
  let style = computed([
    ("--onefifty", "150px"),
    ("background-position", "0 var(--onefifty)"),
  ]);

  assert_eq!(
    style.background_data.background_position.as_ref(),
    [PositionValue(SpacePair::from_pair(
      PositionComponent::Length(Length::Px(0.0)),
      PositionComponent::Length(Length::Px(150.0)),
    ))]
    .as_slice(),
  );
}

#[test]
fn test_border_radius_calc_infinity_parses_from_stylesheet_declaration() {
  let style = computed([("border-radius", "calc(infinity * 1px)")]);
  let sizing = sizing(16.0);
  let radius = style.surround_data.border_top_left_radius.x.to_px(
    &sizing,
    sizing.viewport.size.width.unwrap_or_default() as f32,
  );

  assert_eq!(
    radius,
    i32::MAX as f32,
    "parsed={:?}",
    style.surround_data.border_top_left_radius.x
  );
}

#[test]
fn overflow_visible_paired_with_hidden_computes_to_hidden() {
  let mixed = computed([("overflow-x", "hidden"), ("overflow-y", "visible")]);
  assert_eq!(
    mixed.resolve_overflows(),
    SpacePair::from_pair(Overflow::Hidden, Overflow::Hidden)
  );

  let mirrored = computed([("overflow-x", "visible"), ("overflow-y", "hidden")]);
  assert_eq!(
    mirrored.resolve_overflows(),
    SpacePair::from_pair(Overflow::Hidden, Overflow::Hidden)
  );
}

#[test]
fn overflow_visible_paired_with_clip_stays_mixed() {
  let style = computed([("overflow-x", "clip"), ("overflow-y", "visible")]);

  assert_eq!(
    style.resolve_overflows(),
    SpacePair::from_pair(Overflow::Clip, Overflow::Visible)
  );
}

#[test]
fn paint_containment_clips_both_axes() {
  let style = computed([("contain", "paint")]);

  assert_eq!(
    style.resolve_overflows(),
    SpacePair::from_pair(Overflow::Clip, Overflow::Clip)
  );
}

#[test]
fn paint_containment_keeps_hidden_axis() {
  let style = computed([("contain", "paint"), ("overflow-y", "hidden")]);

  assert_eq!(
    style.resolve_overflows(),
    SpacePair::from_pair(Overflow::Hidden, Overflow::Hidden)
  );
}

#[test]
fn identity_scale_and_translate_create_a_stacking_context() {
  for (name, css, expected) in [
    ("scale", "1", true),
    ("scale", "1 1", true),
    ("translate", "0", true),
    ("translate", "0 0", true),
    ("scale", "none", false),
  ] {
    let style = computed([(name, css)]);

    assert_eq!(
      style.creates_stacking_context(false),
      expected,
      "{name}: {css}"
    );
  }
}

#[test]
fn layout_containment_creates_a_stacking_context() {
  for (css, expected) in [
    ("none", false),
    ("layout", true),
    ("paint", true),
    ("content", true),
  ] {
    let style = computed([("contain", css)]);

    assert_eq!(
      style.creates_stacking_context(false),
      expected,
      "contain: {css}"
    );
  }
}

#[test]
fn shorthands_take_css_wide_keywords() {
  let block = StyleDeclarationBlock::from_str("margin: inherit; overflow: initial").unwrap();

  assert_eq!(
    block.declarations.as_slice(),
    &[
      StyleDeclaration::CssWideKeyword(LonghandId::MarginTop, CssWideKeyword::Inherit),
      StyleDeclaration::CssWideKeyword(LonghandId::MarginRight, CssWideKeyword::Inherit),
      StyleDeclaration::CssWideKeyword(LonghandId::MarginBottom, CssWideKeyword::Inherit),
      StyleDeclaration::CssWideKeyword(LonghandId::MarginLeft, CssWideKeyword::Inherit),
      StyleDeclaration::CssWideKeyword(LonghandId::OverflowX, CssWideKeyword::Initial),
      StyleDeclaration::CssWideKeyword(LonghandId::OverflowY, CssWideKeyword::Initial),
    ]
  );
}

/// Inline-start and inline-end properties follow `direction`; the rest map as in `horizontal-tb`.
#[test]
fn logical_properties_map_to_physical_sides() {
  let style = style_with(
    StyleDeclarationBlock::parse_loosy(
      "direction: rtl; inset-inline-start: 10px; border-inline-end-width: 3px; \
       border-start-start-radius: 4px; margin-block-start: 5px; inline-size: 20px; \
       border-block-end: 2px solid red; overflow-inline: hidden; overflow-block: clip",
    )
    .declarations,
  )
  .inherit(&ComputedStyle::default());

  assert_eq!(style.surround_data.right, Length::Px(10.0));
  assert_eq!(
    style.box_data.border_left_width,
    LineWidth::Length(Length::Px(3.0))
  );
  assert_eq!(
    style.surround_data.border_top_right_radius,
    SpacePair::from_single(Length::Px(4.0))
  );
  assert_eq!(style.box_data.margin_top, Length::Px(5.0));
  assert_eq!(style.box_data.width, Length::Px(20.0).into());
  assert_eq!(
    style.box_data.border_bottom_width,
    LineWidth::Length(Length::Px(2.0))
  );
  assert_eq!(style.base_data.overflow_x, Overflow::Hidden);
  assert_eq!(style.base_data.overflow_y, Overflow::Clip);
}

/// Padding and sizes reject a negative value, which leaves the earlier declaration in place, while
/// margins and offsets still take one.
#[test]
fn negative_padding_and_sizes_are_invalid() {
  for css in [
    "padding-top: -1px",
    "padding: 8px -8px",
    "padding-inline-start: -1px",
    "padding-block: -1px",
    "width: -10px",
    "height: -1%",
    "min-width: -1px",
    "max-height: -1em",
    "inline-size: -1px",
    "border-bottom-width: -1ex",
    "border-left-width: -1px",
  ] {
    assert!(
      StyleDeclarationBlock::parse_loosy(css).is_empty(),
      "{css} parsed as valid"
    );
  }

  for css in ["margin-top: -1px", "top: -1px", "width: 0", "padding: 0"] {
    assert!(
      !StyleDeclarationBlock::parse_loosy(css).is_empty(),
      "{css} parsed as invalid"
    );
  }

  let style = style_with(
    StyleDeclarationBlock::parse_loosy("padding-top: 8px; padding-top: -8px").declarations,
  )
  .inherit(&ComputedStyle::default());

  assert_eq!(style.box_data.padding_top, Length::Px(8.0));
}

#[test]
fn all_sets_every_longhand_but_direction_and_unicode_bidi() {
  let block = StyleDeclarationBlock::from_str("all: unset").unwrap();
  let longhands = block.longhands();

  // One declaration, however many longhands it sets.
  assert_eq!(block.len(), 1);
  assert!(longhands.contains(&LonghandId::Color));
  assert!(longhands.contains(&LonghandId::MarginLeft));
  assert!(!longhands.contains(&LonghandId::Direction));
  assert!(!longhands.contains(&LonghandId::UnicodeBidi));
  assert!(!longhands.contains(&LonghandId::MarginInlineStart));

  let from_object: Style = from_value(json!({ "all": "unset" })).unwrap();

  assert_eq!(from_object.declarations.declarations, block.declarations);
}

#[test]
fn all_takes_only_a_css_wide_keyword() {
  for css in ["all: red", "all: unset red", "all: none"] {
    assert!(
      StyleDeclarationBlock::parse_loosy(css).is_empty(),
      "{css} parsed as valid"
    );
  }
}

#[test]
fn all_unset_inherits_inherited_longhands_and_resets_the_rest() {
  let parent = computed([("color", "red"), ("direction", "rtl"), ("width", "10px")]);
  let style = inherited_style_from_pairs([("margin-top", "5px"), ("all", "unset")], &parent);

  assert_eq!(style.inherited_data.color, parent.inherited_data.color);
  assert_eq!(style.inherited_data.direction, Direction::Rtl);
  assert_eq!(
    style.box_data.margin_top,
    ComputedStyle::default().box_data.margin_top
  );
  assert_eq!(
    style.box_data.width,
    ComputedStyle::default().box_data.width
  );
}

#[test]
fn all_initial_resets_inherited_longhands_but_direction() {
  let parent = computed([("color", "red"), ("direction", "rtl")]);
  let style = inherited_style_from_pairs([("all", "initial")], &parent);

  assert_eq!(
    style.inherited_data.color,
    ComputedStyle::default().inherited_data.color
  );
  assert_eq!(style.inherited_data.direction, Direction::Rtl);
}

#[test]
fn all_inherit_copies_non_inherited_longhands() {
  let parent = computed([("width", "10px")]);
  let style = inherited_style_from_pairs([("all", "inherit"), ("height", "4px")], &parent);

  assert_eq!(style.box_data.width, parent.box_data.width);
  assert_eq!(style.box_data.height, Length::Px(4.0).into());
}

#[test]
fn a_var_that_substitutes_to_nothing_unsets_the_property() {
  let parent = computed([("color", "red")]);
  let style = inherited_style_from_pairs(
    [
      ("width", "10px"),
      ("width", "var(--missing)"),
      ("color", "blue"),
      ("color", "var(--missing)"),
      ("margin", "4px"),
      ("margin", "var(--missing)"),
    ],
    &parent,
  );

  assert_eq!(
    style.box_data.width,
    ComputedStyle::default().box_data.width
  );
  assert_eq!(style.inherited_data.color, parent.inherited_data.color);
  assert_eq!(
    style.box_data.margin_top,
    ComputedStyle::default().box_data.margin_top
  );
}

#[test]
fn a_css_wide_keyword_a_var_substitutes_into_a_custom_property_applies() {
  let parent = computed([("--a", "red")]);

  for (value, expected) in [
    ("var(--none, inherit)", Some("red")),
    ("var(--none, initial)", None),
    ("var(--none, unset)", Some("red")),
  ] {
    let style = inherited_style_from_pairs([("--a", value)], &parent);

    assert_eq!(
      style.custom_properties.get("--a").as_deref(),
      expected,
      "{value}"
    );
  }
}

#[test]
fn a_property_reading_a_substituted_keyword_reads_what_it_resolves_to() {
  let parent = computed([("--a", "1"), ("--b", "2")]);
  let style = inherited_style_from_pairs(
    [
      ("--a", "var(--x, inherit)"),
      ("--b", "var(--a)"),
      ("--c", "x var(--a) y"),
    ],
    &parent,
  );

  assert_eq!(style.custom_properties.get("--a").as_deref(), Some("1"));
  assert_eq!(style.custom_properties.get("--b").as_deref(), Some("1"));
  assert_eq!(style.custom_properties.get("--c").as_deref(), Some("x 1 y"));
}

#[test]
fn font_size_rejects_a_negative_length_and_auto() {
  let size = |css: &str| {
    style_with(StyleDeclarationBlock::parse_loosy(css).declarations)
      .inherit(&ComputedStyle::default())
      .inherited_data
      .font_size
      .clone()
  };
  let twenty = FontSize::from(Length::Px(20.0));

  for css in [
    "font-size: 20px; font-size: -10px",
    "font-size: 20px; font-size: -1em",
    "font-size: 20px; font-size: auto",
    "font-size: 20px; font: -10px serif",
    "font-size: 20px; font: auto serif",
  ] {
    assert_eq!(size(css), twenty, "{css}");
  }
  assert_eq!(
    size("font-size: -webkit-xxx-large"),
    FontSize::Keyword(FontSizeKeyword::XXXLarge)
  );
}

#[test]
fn line_height_rejects_a_negative_value() {
  let line_height = |css: &str| {
    style_with(StyleDeclarationBlock::parse_loosy(css).declarations)
      .inherit(&ComputedStyle::default())
      .inherited_data
      .line_height
      .clone()
  };

  for css in [
    "line-height: 2; line-height: -1",
    "line-height: 2; line-height: -10px",
    "line-height: 2; line-height: -50%",
    "line-height: 2; font: 16px/-1 serif",
  ] {
    assert_eq!(line_height(css), LineHeight::Unitless(2.0), "{css}");
  }
}

#[test]
fn spacing_takes_normal_as_zero_and_rejects_auto() {
  let style = |css: &str| {
    style_with(StyleDeclarationBlock::parse_loosy(css).declarations)
      .inherit(&ComputedStyle::default())
  };

  for (css, spacing) in [
    (
      "letter-spacing: 2px; letter-spacing: normal; word-spacing: 2px; word-spacing: normal",
      Length::zero(),
    ),
    (
      "letter-spacing: 2px; letter-spacing: auto; word-spacing: 2px; word-spacing: auto",
      Length::Px(2.0),
    ),
  ] {
    let style = style(css);

    assert_eq!(style.inherited_data.letter_spacing, spacing, "{css}");
    assert_eq!(style.inherited_data.word_spacing, spacing, "{css}");
  }
  assert_eq!(
    style("text-indent: 2px; text-indent: auto")
      .misc_inherited1_data
      .text_indent
      .amount,
    Length::Px(2.0)
  );
}

#[test]
fn a_var_that_substitutes_to_an_invalid_value_unsets_the_property() {
  let style = computed([
    ("--size", "red"),
    ("width", "10px"),
    ("width", "var(--size)"),
  ]);

  assert_eq!(
    style.box_data.width,
    ComputedStyle::default().box_data.width
  );
}

#[test]
fn a_var_fallback_still_applies() {
  let style = computed([("width", "10px"), ("width", "var(--missing, 6px)")]);

  assert_eq!(style.box_data.width, Length::Px(6.0).into());
}

/// `vertical-align` resets an earlier `baseline-source`, as Chrome treats it as the shorthand it is
/// to become, while a later `baseline-source` still applies.
#[test]
fn vertical_align_resets_an_earlier_baseline_source() {
  let baseline_source = |css: &str| {
    style_with(StyleDeclarationBlock::parse_loosy(css).declarations)
      .inherit(&ComputedStyle::default())
      .box_data
      .baseline_source
  };

  for (css, expected) in [
    (
      "baseline-source: first; vertical-align: baseline",
      BaselineSource::Auto,
    ),
    (
      "vertical-align: middle; baseline-source: last",
      BaselineSource::Last,
    ),
    (
      "baseline-source: last; vertical-align: inherit",
      BaselineSource::Auto,
    ),
  ] {
    assert_eq!(baseline_source(css), expected, "{css}");
  }
}

#[test]
fn builder_methods_match_declarations() {
  assert_eq!(
    Style::default().font_size(32.0.px()),
    Style::default().with(StyleDeclaration::font_size(Length::Px(32.0).into())),
  );
  assert_eq!(
    Style::default().width(50.0.percent()).height(8.0.px()),
    Style::default()
      .with(StyleDeclaration::width(Length::Percentage(50.0)))
      .with(StyleDeclaration::height(Length::Px(8.0))),
  );
  assert_eq!(
    Style::default().margin_inline_start(4.0.px()),
    Style::default().with(StyleDeclaration::margin_inline_start(Length::Px(4.0))),
  );
  assert_eq!(
    Style::default().padding_block_start(4.0.px()),
    Style::default().with(StyleDeclaration::padding_top(Length::Px(4.0))),
  );
}

#[test]
fn length_unit_returns_matching_lengths() {
  assert_eq!(1.0.px(), Length::Px(1.0));
  assert_eq!(2.0.percent(), Length::Percentage(2.0));
  assert_eq!(3.0.em(), Length::Em(3.0));
  assert_eq!(4.0.rem(), Length::Rem(4.0));
  assert_eq!(5.0.vw(), Length::Vw(5.0));
  assert_eq!(6.0.vh(), Length::Vh(6.0));
}

fn svg_style(name: &'static str, value: &'static str) -> ComputedStyle {
  computed([(name, value)])
}

#[test]
fn svg_properties_start_at_their_initial_values() {
  let style = ComputedStyle::default();

  assert_eq!(
    style.svg_fill_data.fill,
    SvgPaint::Color(ColorInput::from(Color::black()))
  );
  assert_eq!(style.svg_stroke_data.stroke, SvgPaint::None);
  assert_eq!(style.svg_stroke_data.stroke_width, Length::Px(1.0));
  assert_eq!(
    style.svg_stroke_data.stroke_miterlimit,
    StrokeMiterlimit::new(4.0)
  );
  assert_eq!(style.svg_stroke_data.stroke_linecap, LineCap::Butt);
  assert_eq!(style.svg_geometry_data.rx, Length::Auto);
  assert!(style.svg_geometry_data.d.is_empty());
  assert_eq!(
    style.svg_inherited_data.color_interpolation_filters,
    ColorInterpolation::LinearRgb
  );
  assert_eq!(
    style.svg_inherited_data.color_interpolation,
    ColorInterpolation::Srgb
  );
  assert_eq!(
    style.svg_stop_data.stop_color,
    ColorInput::from(Color::black())
  );
  assert_eq!(
    style.svg_misc_data.lighting_color,
    ColorInput::from(Color::white())
  );
  assert_eq!(style.svg_misc_data.baseline_shift, BaselineShift::default());
}

#[test]
fn svg_paint_parses_urls_with_fallbacks_and_context_keywords() {
  let red = ColorInput::named("red");

  assert_eq!(
    svg_style("fill", "url(#g) red").svg_fill_data.fill,
    SvgPaint::Url(SvgResource::new("#g"), Some(red))
  );
  assert_eq!(
    svg_style("fill", "url(#g) none").svg_fill_data.fill,
    SvgPaint::Url(SvgResource::new("#g"), None)
  );
  assert_eq!(
    svg_style("stroke", "context-stroke").svg_stroke_data.stroke,
    SvgPaint::ContextStroke
  );
  assert_eq!(
    svg_style("stroke", "currentcolor").svg_stroke_data.stroke,
    SvgPaint::Color(ColorInput::CurrentColor)
  );
  assert_eq!(SvgResource::new("#g").fragment(), Some("g"));
}

#[test]
fn svg_paint_serializes_back_to_css() {
  for css in ["none", "context-fill", "url(\"#g\") rgb(255, 0, 0)"] {
    let parsed = SvgPaint::from_css_str(css);

    assert_eq!(
      parsed.map(|paint| paint.to_css_string()),
      Ok(css.to_owned()),
      "{css}"
    );
  }
}

#[test]
fn stroke_dasharray_takes_commas_and_spaces_but_no_negatives() {
  let style = svg_style("stroke-dasharray", "1, 2 3");
  let dashes = style
    .svg_stroke_data
    .stroke_dasharray
    .as_ref()
    .map(|dasharray| dasharray.lengths().len());

  assert_eq!(dashes, Some(3));
  assert!(parse_declarations_is_err("stroke-dasharray", "-1"));
  assert!(
    PropertyId::from_kebab_case("stroke-dasharray")
      .parse_text("1,", ParseMode::Css)
      .is_err()
  );
  assert!(parse_declarations_is_err("stroke-width", "-1"));
  assert!(parse_declarations_is_err("stroke-miterlimit", "-1"));
}

#[test]
fn paint_order_completes_the_phases_it_names() {
  assert_eq!(
    svg_style("paint-order", "stroke")
      .svg_inherited_data
      .paint_order,
    PaintOrder::StrokeFillMarkers
  );
  assert_eq!(
    svg_style("paint-order", "markers fill")
      .svg_inherited_data
      .paint_order,
    PaintOrder::MarkersFillStroke
  );
  assert!(parse_declarations_is_err("paint-order", "fill fill"));
  assert_eq!(PaintOrder::StrokeFillMarkers.to_css_string(), "stroke");
  assert_eq!(PaintOrder::MarkersFillStroke.to_css_string(), "markers");
  assert_eq!(
    PaintOrder::FillMarkersStroke.to_css_string(),
    "fill markers"
  );
  assert_eq!(
    PaintOrder::StrokeMarkersFill.to_css_string(),
    "stroke markers"
  );
  assert_eq!(
    PaintOrder::MarkersFillStroke.phases(),
    [PaintPhase::Markers, PaintPhase::Fill, PaintPhase::Stroke]
  );
}

#[test]
fn d_takes_complete_path_data_only() {
  let style = svg_style("d", "path(\"M0 0 L 10 10\")");

  assert_eq!(style.svg_geometry_data.d.commands().len(), 2);
  assert!(parse_declarations_is_err("d", "path(\"M0 0 X\")"));
  assert!(svg_style("d", "none").svg_geometry_data.d.is_empty());
  assert!(svg_style("d", "path(\"\")").svg_geometry_data.d.is_empty());
  assert_eq!(
    SvgPath::from_css_str("path(\"M0 0 L 10 10 Z\")").map(|path| path.to_css_string()),
    Ok("path(\"M 0 0 L 10 10 Z\")".to_owned())
  );
}

#[test]
fn marker_sets_the_three_longhands() {
  let style = svg_style("marker", "url(#m)");
  let marker = Some(SvgResource::new("#m"));

  assert_eq!(style.svg_resources_data.marker_start, marker);
  assert_eq!(style.svg_resources_data.marker_mid, marker);
  assert_eq!(style.svg_resources_data.marker_end, marker);
}

#[test]
fn baseline_shift_takes_keywords_and_lengths() {
  assert_eq!(
    svg_style("baseline-shift", "super")
      .svg_misc_data
      .baseline_shift,
    BaselineShift::Super
  );
  assert_eq!(
    svg_style("baseline-shift", "baseline")
      .svg_misc_data
      .baseline_shift,
    BaselineShift::default()
  );
  assert_eq!(
    svg_style("baseline-shift", "3px")
      .svg_misc_data
      .baseline_shift,
    BaselineShift::Length(Length::Px(3.0))
  );
}

#[test]
fn inherited_svg_properties_pass_down_and_the_rest_do_not() {
  let parent = svg_style("fill", "red");
  let child = inherited_style_from_pairs([], &parent);

  assert_eq!(child.svg_fill_data.fill, parent.svg_fill_data.fill);

  let stopped = svg_style("stop-color", "red");
  let child = inherited_style_from_pairs([], &stopped);

  assert_eq!(
    child.svg_stop_data.stop_color,
    ColorInput::from(Color::black())
  );
}

fn round_trip<T: FromCssStr + ToCss>(css: &str) -> Option<String> {
  T::from_css_str(css).ok().map(|value| value.to_css_string())
}

#[test]
fn svg_keywords_round_trip() {
  assert_eq!(
    round_trip::<ShapeRendering>("crispedges").as_deref(),
    Some("crispEdges")
  );
  assert_eq!(
    round_trip::<ColorInterpolation>("LINEARRGB").as_deref(),
    Some("linearRGB")
  );
  assert_eq!(
    round_trip::<TextAnchor>("middle").as_deref(),
    Some("middle")
  );
  assert_eq!(
    round_trip::<DominantBaseline>("text-after-edge").as_deref(),
    Some("text-after-edge")
  );
  assert_eq!(
    round_trip::<AlignmentBaseline>("before-edge").as_deref(),
    Some("before-edge")
  );
  assert_eq!(
    round_trip::<VectorEffect>("non-scaling-stroke").as_deref(),
    Some("non-scaling-stroke")
  );
  assert_eq!(round_trip::<MaskType>("alpha").as_deref(), Some("alpha"));
  assert_eq!(round_trip::<LineCap>("square").as_deref(), Some("square"));
  assert_eq!(
    round_trip::<StrokeDasharray>("1px, 2px 3px").as_deref(),
    Some("1px, 2px, 3px")
  );
}

#[test]
fn clip_path_with_incomplete_path_data_is_invalid() {
  assert!(parse_declarations_is_err("clip-path", "path('M0 0 X')"));
  assert!(!parse_declarations_is_err(
    "clip-path",
    "path('M0 0 L 10 10')"
  ));
}

/// A CSS-wide keyword is one only as the whole value, as Blink's `ConsumeCSSWideKeyword` reads it,
/// so a family name that starts with one stays a family name.
#[test]
fn a_css_wide_keyword_is_one_only_as_the_whole_value() {
  let declarations = |css: &str| {
    StyleDeclarationBlock::parse_loosy(css)
      .iter()
      .cloned()
      .collect::<Vec<_>>()
  };

  assert!(matches!(
    declarations("font-family: revert-rule Display")[..],
    [StyleDeclaration::FontFamily(_)]
  ));
  for (css, expected) in [
    ("width: revert-rule extra", &[][..]),
    ("font-family: default", &[]),
    ("font-family: serif inherit", &[]),
    (
      "width: revert-rule !important",
      &[StyleDeclaration::CssWideKeyword(
        LonghandId::Width,
        CssWideKeyword::RevertRule,
      )],
    ),
    (
      "font-family: inherit",
      &[StyleDeclaration::CssWideKeyword(
        LonghandId::FontFamily,
        CssWideKeyword::Inherit,
      )],
    ),
  ] {
    assert_eq!(declarations(css), expected, "{css}");
  }
}

/// A math function computes into the range of the property it sets, as Chrome 158 computes
/// `width: calc(1px * -infinity)` to `0px` and `margin-left: calc(-5px)` to `-5px`.
#[test]
fn a_math_function_computes_into_its_property_range() {
  let mut style = computed_from_text(
    "width: calc(1px * -infinity); min-width: calc(-5px); padding-left: calc(10% - 100px); \
     padding-right: calc(-10%); border-left-width: calc(-5px); margin-left: calc(-5px)",
  );
  let sizing = sizing(16.0);

  style.make_all_computed(&sizing);

  assert_eq!(style.box_data.width, SizeValue::Length(Length::Px(0.0)));
  assert_eq!(style.box_data.min_width, SizeValue::Length(Length::Px(0.0)));
  assert!(matches!(style.box_data.padding_left, Length::Calculated(_)));
  assert_eq!(style.box_data.padding_left.to_px(&sizing, 200.0), 0.0);
  assert_eq!(style.box_data.padding_right, Length::Percentage(0.0));
  assert_eq!(
    style.box_data.border_left_width,
    LineWidth::Length(Length::Px(0.0))
  );
  assert_eq!(style.box_data.margin_left, Length::Px(-5.0));
}

/// A negative literal is invalid in a property Blink keeps non-negative, as Chrome 158 drops each
/// of these declarations, and a math function is kept to that range instead.
#[test]
fn a_non_negative_property_rejects_a_negative_literal() {
  for (name, value) in [
    ("row-gap", "-1px"),
    ("column-gap", "-1px"),
    ("gap", "-1px"),
    ("border-top-left-radius", "-1px"),
    ("border-start-end-radius", "1px -1px"),
    ("border-radius", "1px / -1px"),
    ("flex-basis", "-1px"),
    ("flex", "1 1 -1px"),
    ("outline-width", "-1px"),
    ("outline", "-1px solid"),
    ("border-inline-start-width", "-1px"),
    ("-webkit-text-stroke-width", "-1px"),
    ("background-size", "-1px"),
    ("background-size", "1px -1px"),
    ("mask-size", "-1px"),
    ("box-shadow", "1px 1px -1px red"),
    ("text-shadow", "1px 1px -1px red"),
    ("filter", "blur(-1px)"),
    ("backdrop-filter", "blur(-1px)"),
    ("filter", "drop-shadow(1px 1px -1px red)"),
    ("clip-path", "circle(-1px)"),
    ("clip-path", "ellipse(1px -1px)"),
    ("clip-path", "inset(1px round -1px)"),
  ] {
    assert!(
      StyleDeclarationBlock::parse_loosy(&format!("{name}: {value}"))
        .declarations
        .is_empty(),
      "{name}: {value}"
    );
  }

  for (name, value) in [
    ("row-gap", "calc(-1px)"),
    ("border-top-left-radius", "calc(-1px)"),
    ("flex-basis", "calc(-1px)"),
    ("box-shadow", "1px 1px 0 -1px red"),
    ("margin-left", "-1px"),
  ] {
    assert!(
      !StyleDeclarationBlock::parse_loosy(&format!("{name}: {value}"))
        .declarations
        .is_empty(),
      "{name}: {value}"
    );
  }
}

/// `animation-duration` takes no negative literal, so the `animation` shorthand gives one to
/// `animation-delay`, and a math function in it computes to 0 or more, as in Chromium 158.
#[test]
fn an_animation_duration_is_never_negative() {
  assert!(parse_declarations_is_err("animation-duration", "-1s"));

  let sizing = SizingContext::builder()
    .viewport(Viewport::new((100, 100)))
    .build();

  for (name, value, chromium) in [
    ("animation", "-1s foo", (0.0, -1000.0)),
    ("animation", "-1s 2s foo", (2000.0, -1000.0)),
    ("animation", "1s -2s foo", (1000.0, -2000.0)),
    ("animation", "calc(-1s) foo", (0.0, 0.0)),
    ("animation-duration", "calc(-1s)", (0.0, 0.0)),
    ("animation-delay", "calc(-1s)", (0.0, -1000.0)),
  ] {
    let mut style = computed([(name, value)]);

    style.make_all_computed(&sizing);

    let animation = &style.misc1_data;
    let first =
      |times: &AnimationDurations| times.first().map_or(0.0, |time| time.milliseconds(&sizing));

    assert_eq!(
      (
        first(&animation.animation_duration),
        first(&animation.animation_delay)
      ),
      chromium,
      "{name}: {value}"
    );
  }
}

/// Blink maps Mtavruli back whether or not the text changed.
#[test]
fn uppercase_keeps_georgian_in_mkhedruli() {
  let style = computed([("text-transform", "uppercase")]);

  for (text, expected) in [
    ("\u{10D0}", "\u{10D0}"),
    ("\u{1C90}", "\u{10D0}"),
    ("a\u{1C90}", "A\u{10D0}"),
  ] {
    assert_eq!(style.apply_text_transform(text, ' '), expected, "{text}");
  }
}

#[test]
fn style_object_unknown_property_warns_once_and_skips_inert_or_prefixed() {
  use crate::{
    diagnostics::Warnings,
    style::{StyleEntries, unsupported_property},
  };

  let parse = |json: &str| {
    let entries: StyleEntries = serde_json::from_str(json).unwrap();
    entries.into_style(PropertyId::parse_input)
  };
  let typo = parse(r#"{"bakgroundColor":"red"}"#);
  let sheet_warning = unsupported_property(
    "bakground-color",
    "red",
    cssparser::SourceLocation { line: 0, column: 1 },
  )
  .unwrap();
  assert_eq!(
    typo.declarations.warnings[0].code(),
    crate::diagnostics::Warning::from(sheet_warning).code()
  );
  let msgs: Vec<String> = typo
    .declarations
    .warnings
    .iter()
    .map(ToString::to_string)
    .collect();
  assert_eq!(
    msgs,
    vec![
      "ignored the property `bakgroundColor` in a `style` object, since takumi does not support it. Check its spelling."
    ]
  );

  let known_sheet = unsupported_property(
    "writing-mode",
    "vertical-rl",
    cssparser::SourceLocation { line: 0, column: 1 },
  )
  .unwrap()
  .to_string();
  assert!(known_sheet.ends_with("since takumi does not support it."));
  assert!(!known_sheet.contains("Check its spelling."));

  for value in ["0px", "initial"] {
    assert!(
      unsupported_property(
        "background-position-x",
        value,
        cssparser::SourceLocation { line: 0, column: 1 },
      )
      .is_some_and(|warning| !warning.to_string().contains("spelling")),
      "{value}"
    );
  }

  let known_obj = parse(r#"{"writingMode":"vertical-rl"}"#);
  assert_eq!(
    known_obj
      .declarations
      .warnings
      .iter()
      .map(ToString::to_string)
      .collect::<Vec<_>>(),
    vec![
      "ignored the property `writingMode` in a `style` object, since takumi does not support it."
    ]
  );

  for (name, value) in [
    ("border-image", "none"),
    ("border-image", "none !important"),
    ("will-change", "auto"),
    ("writing-mode", "horizontal-tb"),
    ("backface-visibility", "visible"),
    ("zoom", "1"),
    ("background-attachment", "scroll"),
    ("background-attachment", "local"),
    ("background-attachment", "scroll /* not fixed */ !important"),
    ("text-rendering", "optimizeLegibility"),
    ("text-rendering", "geometricPrecision"),
    ("text-rendering", "auto"),
    ("scrollbar-color", "auto"),
    ("scrollbar-color", "red blue"),
  ] {
    assert!(
      unsupported_property(
        name,
        value,
        cssparser::SourceLocation { line: 0, column: 1 }
      )
      .is_none(),
      "expected no warning for {name}: {value}"
    );
  }
  for (name, value) in [
    ("background-attachment", "fixed"),
    ("text-rendering", "optimizeSpeed"),
  ] {
    let warning = unsupported_property(
      name,
      value,
      cssparser::SourceLocation { line: 0, column: 1 },
    )
    .expect("expected warning")
    .to_string();
    assert!(
      warning.ends_with("since takumi does not support it."),
      "{warning}"
    );
    assert!(!warning.contains("Check its spelling."), "{warning}");
  }
  assert!(
    parse(r#"{"borderImage":"none","backgroundAttachment":"scroll","willChange":"auto","writingMode":"horizontal-tb","textRendering":"optimizeLegibility","scrollbarColor":"red blue"}"#)
      .declarations
      .warnings
      .is_empty()
  );
  assert_eq!(
    parse(r#"{"backgroundAttachment":"fixed"}"#)
      .declarations
      .warnings
      .len(),
    1
  );

  let ((), replayed) = Warnings::collect(|warnings| {
    warnings.replay(&typo.declarations.warnings);
    warnings.replay(&typo.declarations.warnings);
  });
  assert_eq!(replayed.len(), 1);

  assert_eq!(
    parse(r#"{"msg":"10px","msize":"4px","msrgin":8}"#)
      .declarations
      .warnings
      .len(),
    3
  );
  for name in ["msg", "mspacing", "foo"] {
    assert!(
      unsupported_property(name, "1", cssparser::SourceLocation { line: 0, column: 1 }).is_some()
    );
  }

  for ignored in [
    r#"{"WebkitMaskImage":"none"}"#,
    r#"{"MozAppearance":"none"}"#,
    r#"{"msFlex":"1"}"#,
    r#"{"-webkit-font-smoothing":"antialiased","-moz-osx-font-smoothing":"grayscale","-ms-overflow-style":"none","-o-transition":"all 0.2s"}"#,
    r#"{"webkitFontSmoothing":"antialiased","mozOsxFontSmoothing":"grayscale","OTransition":"all 0.2s","oTransition":"all 0.2s"}"#,
    r#"{"bakgroundColor":"","scrollbarGutter":false,"backgrondColor":false}"#,
    r#"{"cursor":"pointer"}"#,
    r#"{"pointerEvents":"none"}"#,
    r#"{"userSelect":"none"}"#,
  ] {
    assert!(
      parse(ignored).declarations.warnings.is_empty(),
      "expected no warning for {ignored}"
    );
  }
}

#[test]
fn property_value_tags_match_table_types() {
  let mut style = ComputedStyle::default();
  let other = ComputedStyle::default();
  let sizing = SizingContext::for_media(crate::viewport::Viewport::new((1000, 800)));
  let interp = InterpolationContext {
    progress: 0.5,
    sizing: &sizing,
    current_color: Color::black().into(),
  };

  for id in LonghandId::ALL {
    let expected = id.debug_expected_type_id();
    let decl = id.default_declaration();
    let decl_ref = decl
      .value()
      .expect("every longhand declaration carries a value");
    assert_eq!(decl_ref.id(), id);
    assert_eq!(decl_ref.debug_type_id(), expected);

    let ltr = id.physical(false);
    let rtl = id.physical(true);
    if ltr == id && rtl == id {
      let val_ref = style
        .value(id)
        .expect("physical longhand has a ComputedStyle field");
      assert_eq!(val_ref.id(), id);
      assert_eq!(val_ref.debug_type_id(), expected);
      assert!(val_ref.equals(decl_ref));

      let mut val_mut = style
        .value_mut(id)
        .expect("physical longhand has a mutable field");
      assert_eq!(val_mut.id(), id);
      assert_eq!(val_mut.debug_type_id(), expected);
      val_mut.copy_from(decl_ref);
      val_mut.compute(&sizing);
      val_mut.set_between(other.value(id).unwrap(), other.value(id).unwrap(), &interp);
    } else {
      assert!(style.value(id).is_none());
      assert!(style.value_mut(id).is_none());
      assert!(id.shares_value_type(ltr));
      assert!(id.shares_value_type(rtl));
      assert!(ltr.shares_value_type(rtl));
      assert_eq!(style.value(ltr).unwrap().debug_type_id(), expected);
      assert_eq!(style.value(rtl).unwrap().debug_type_id(), expected);
      style.value_mut(ltr).unwrap().copy_from(decl_ref);
      style.value_mut(rtl).unwrap().copy_from(decl_ref);
      assert!(style.value(ltr).unwrap().equals(decl_ref));
      assert!(style.value(rtl).unwrap().equals(decl_ref));
    }
  }
}

#[test]
fn shares_value_type_matches_define_style_table() {
  let logical_groups: Vec<[LonghandId; 3]> = LonghandId::ALL
    .iter()
    .copied()
    .filter(|id| id.physical(false) != *id)
    .map(|id| [id, id.physical(false), id.physical(true)])
    .collect();

  let canonical: Vec<LonghandId> = LonghandId::ALL
    .iter()
    .copied()
    .map(|id| {
      logical_groups
        .iter()
        .find(|group| group.contains(&id))
        .map_or(id, |group| group[1].min(group[2]))
    })
    .collect();
  let expected_types: Vec<std::any::TypeId> = LonghandId::ALL
    .iter()
    .map(|id| id.debug_expected_type_id())
    .collect();

  // Verify every LonghandId maps to the exact canonical ID derived from `physical(false/true)`.
  for (i, &id) in LonghandId::ALL.iter().enumerate() {
    assert!(id.shares_value_type(id));
    assert!(id.shares_value_type(canonical[i]));
    assert!(canonical[i].shares_value_type(id));
    assert_eq!(expected_types[i], canonical[i].debug_expected_type_id());
  }

  // Verify across all pairs that `shares_value_type` matches the table equivalence classes exactly.
  for (i, &a) in LonghandId::ALL.iter().enumerate() {
    for (j, &b) in LonghandId::ALL.iter().enumerate() {
      let expected_same = canonical[i] == canonical[j];
      assert_eq!(
        a.shares_value_type(b),
        expected_same,
        "shares_value_type({a:?}, {b:?}) drifted from define_style! logical-axis table"
      );
      if expected_same {
        assert_eq!(expected_types[i], expected_types[j]);
      }
    }
  }
}

#[test]
fn css_values_minimal_repros_parse_without_warnings() {
  use crate::style::{
    AlignItems, Direction, JustifyContent, LinearGradient, Position, Size, StyleDeclaration,
    StyleSheet,
  };

  let css = r#"
    @charset "UTF-8";
    .a {
      align-self: auto;
      justify-self: auto;
      place-self: auto first baseline;
      align-items: first baseline;
      justify-content: left;
      height: -webkit-max-content;
      width: -moz-fit-content;
      min-width: -webkit-calc(10px + 20px);
      position: -webkit-sticky;
      background-image: linear-gradient(to right bottom, red, blue);
    }
    .b {
      justify-content: right;
    }
  "#;
  let sheet = StyleSheet::parse_loosy(css);

  assert!(
    sheet.ignored_declarations().is_empty(),
    "{:?}",
    sheet.ignored_declarations()
  );
  assert_eq!(sheet.rules().len(), 2);

  let a = &sheet.rules()[0].normal_declarations;
  assert!(
    a.iter()
      .any(|d| d == &StyleDeclaration::align_self(AlignItems::Normal))
  );
  assert!(
    a.iter()
      .any(|d| d == &StyleDeclaration::justify_self(AlignItems::Normal))
  );
  assert!(
    a.iter()
      .any(|d| d == &StyleDeclaration::align_items(AlignItems::Baseline))
  );
  assert!(
    a.iter()
      .any(|d| d == &StyleDeclaration::justify_content(JustifyContent::Left))
  );
  assert!(
    a.iter()
      .any(|d| d == &StyleDeclaration::height(Size::MaxContent))
  );
  assert!(
    a.iter()
      .any(|d| d == &StyleDeclaration::width(Size::FitContent))
  );
  assert!(
    a.iter()
      .any(|d| d == &StyleDeclaration::position(Position::Sticky))
  );

  // Invalid cases stay rejected.
  let bad = StyleSheet::parse_loosy(
    ".x { align-items: auto; align-items: last baseline; align-content: left; place-content: right; }",
  );
  assert_eq!(bad.ignored_declarations().len(), 4);

  // `to right bottom` equals `to bottom right`.
  let lr = LinearGradient::from_css_str("linear-gradient(to right bottom, red, blue)").unwrap();
  let rl = LinearGradient::from_css_str("linear-gradient(to bottom right, red, blue)").unwrap();
  assert_eq!(lr, rl);
  // Physical `left`/`right` resolves by direction on horizontal axes and falls back to `start` on vertical.
  assert_eq!(
    JustifyContent::Left.resolve_physical(true, Direction::Ltr),
    JustifyContent::Start
  );
  assert_eq!(
    JustifyContent::Right.resolve_physical(true, Direction::Ltr),
    JustifyContent::End
  );
  assert_eq!(
    JustifyContent::Left.resolve_physical(true, Direction::Rtl),
    JustifyContent::End
  );
  assert_eq!(
    JustifyContent::Right.resolve_physical(true, Direction::Rtl),
    JustifyContent::Start
  );
  assert_eq!(
    JustifyContent::Right.resolve_physical(false, Direction::Ltr),
    JustifyContent::Start
  );
}

#[test]
fn unsupported_property_with_multibyte_utf8_value_does_not_panic() {
  let warnings = crate::style::StyleSheet::parse(
    r#"q { quotes: "“" "”" "‘" "’"; } a { quotes: "‘" "’" !important; }"#,
  )
  .unwrap()
  .warnings()
  .to_vec();
  assert!(
    warnings
      .iter()
      .any(|w| w.to_string().ends_with("since takumi does not support it.")),
    "{warnings:?}"
  );
}

#[test]
fn charset_nested_and_malformed_recover_without_failing_sheet() {
  use crate::style::{Length, Size, StyleDeclaration, StyleSheet};

  // Nested well-formed @charset is ignored without rejecting the sheet or sibling declarations.
  let nested = StyleSheet::parse(r#".card { @charset "utf-8"; width: 100px; }"#)
    .expect("nested @charset must not reject strict parse");
  assert_eq!(nested.rules().len(), 1);
  assert!(
    nested.rules()[0]
      .normal_declarations
      .declarations
      .contains(&StyleDeclaration::width(Size::Length(Length::Px(100.0))))
  );
  assert!(nested.ignored_declarations().is_empty());

  // Malformed @charset as the first rule is skipped by cssparser without failing strict parse.
  let leading = StyleSheet::parse("@charset utf-8; .a { width: 10px; }")
    .expect("leading malformed @charset must not reject strict parse");
  assert_eq!(leading.rules().len(), 1);

  // Well-formed trailing @charset (e.g. concatenated bundles) is silently ignored.
  let trailing_ok = StyleSheet::parse(r#".a { width: 10px; } @charset "utf-8";"#)
    .expect("trailing @charset must not reject strict parse");
  assert_eq!(trailing_ok.rules().len(), 1);
  assert!(trailing_ok.ignored_declarations().is_empty());

  // Malformed non-leading or nested @charset is recorded as an ignored at-rule and does not reject the sheet.
  for malformed in [
    ".a { width: 10px; } @charset utf-8;",
    r#".a { width: 10px; } @charset "utf-8" extra;"#,
    ".card { @charset utf-8; width: 100px; }",
  ] {
    let sheet = StyleSheet::parse(malformed)
      .unwrap_or_else(|err| panic!("malformed @charset failed strict parse: {err:?}"));
    assert_eq!(sheet.rules().len(), 1, "{malformed}");
    assert_eq!(sheet.ignored_declarations().len(), 1, "{malformed}");
    assert_eq!(
      sheet.ignored_declarations()[0].property,
      "@charset",
      "{malformed}"
    );
  }
}
