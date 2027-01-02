mod oracle;

use std::{collections::HashMap, ptr, sync::Arc};

use super::*;
use crate::{
  Cache,
  fonts::shaping::testing::GEIST,
  layout::{inline::testing::render_root, node::Node},
  style::{ComputedStyle, LonghandId, PropertyRule, Stamped, Style, properties::BackgroundImage},
  viewport::{ColorScheme, MediaTarget},
};

/// The rule of a class that compiles to one, or `None` for no utility.
fn only_rule(class: &str) -> Option<TwRule> {
  TwRule::parse(class).pop()
}

/// `value` rem as `calc()` computes it, which theme lengths are written in.
fn rem(value: f32) -> Length {
  Length::from_css_str(&format!("calc({value}rem)")).expect("a length")
}

fn color(css: &str) -> ColorInput {
  ColorInput::from_css_str(css).expect("a colour")
}

/// A theme colour at the full opacity Tailwind mixes a shadow's in.
fn opaque(color: &str) -> ColorInput {
  let mixed = format!("color-mix(in oklab, {color} 100%, transparent)");

  ColorInput::from_css_str(&mixed).expect("a colour")
}

const RED_500: &str = "#fb2c36";
const BLUE_500: &str = "#2b7fff";

impl TailwindValues {
  /// The declarations of the utilities active at the viewport, in the order the cascade applies
  /// them.
  fn into_declaration_block(
    self,
    viewport: Viewport,
    breakpoints: &BreakpointOverrides,
  ) -> StyleDeclarationBlock {
    cascaded_block(
      self
        .rules(None)
        .iter()
        .map(Arc::as_ref)
        .filter(|rule| rule.is_active(viewport, breakpoints)),
    )
  }
}

#[test]
fn test_decode_arbitrary_value() {
  assert_eq!(decode_arbitrary_value("3_1_auto"), "3 1 auto");
  assert_eq!(decode_arbitrary_value("10px"), "10px");
  assert_eq!(decode_arbitrary_value(r"foo\_bar"), "foo_bar");
  assert_eq!(
    decode_arbitrary_value("url('https://example.com/my_logo.svg')"),
    "url('https://example.com/my_logo.svg')"
  );
  // var()/theme(): first argument keeps underscores, later args don't.
  assert_eq!(decode_arbitrary_value("var(--my_color)"), "var(--my_color)");
  assert_eq!(
    decode_arbitrary_value("theme(--spacing_4)"),
    "theme(--spacing_4)"
  );
  assert_eq!(decode_arbitrary_value("var(--x,_a_b)"), "var(--x, a b)");
  assert_eq!(decode_arbitrary_value("calc(1_+_2)"), "calc(1 + 2)");
}

#[test]
fn test_grid_row_end_emits_only_end_longhand() {
  let values = TailwindValues::from_str("row-end-3").expect("tailwind values should parse");
  let declarations = values.into_declaration_block(Viewport::new((100, 100)), &Default::default());

  assert_eq!(
    declarations.iter().collect::<Vec<_>>(),
    vec![&StyleDeclaration::grid_row_end(GridPlacement::Line(3))]
  );
}

#[test]
fn test_grid_longhand_importance_is_tracked_per_side() {
  let values =
    TailwindValues::from_str("col-end-3 !col-start-2").expect("tailwind values should parse");
  let declarations = values.into_declaration_block(Viewport::new((100, 100)), &Default::default());

  assert_eq!(
    declarations.iter().collect::<Vec<_>>(),
    vec![
      &StyleDeclaration::grid_column_end(GridPlacement::Line(3)),
      &StyleDeclaration::grid_column_start(GridPlacement::Line(2)),
    ]
  );
  assert!(
    declarations
      .important_longhands()
      .contains(&LonghandId::GridColumnStart)
  );
  assert!(
    !declarations
      .important_longhands()
      .contains(&LonghandId::GridColumnEnd)
  );
}

#[test]
fn test_breakpoint_matches() {
  let viewport = Viewport::new((1000, 1000));

  assert!(Breakpoint::parse("sm").is_some_and(|bp| bp.matches(viewport, &Default::default())));
}

#[test]
fn test_breakpoint_does_not_match() {
  let viewport = Viewport::new((1000, 1000));

  // 80 * 16 = 1280 > 1000
  assert!(Breakpoint::parse("xl").is_some_and(|bp| !bp.matches(viewport, &Default::default())));
}

/// A breakpoint matches as the `@media (width >= …)` or `(width < …)` query it compiles to, so it
/// takes every `<length>` a media query takes.
#[test]
fn a_breakpoint_resolves_its_width_as_a_media_query() {
  let matches = |token: &str, width: u32| {
    Breakpoint::parse(token).is_some_and(|breakpoint| {
      breakpoint.matches(Viewport::new((width, 300)), &Default::default())
    })
  };

  // 10cm is 377.95px.
  assert!(matches("min-[10cm]", 378));
  assert!(!matches("min-[10cm]", 377));
  assert!(matches("max-[10cm]", 377));
  assert!(matches("min-[50dvw]", 400));
  assert!(!matches("max-[100svw]", 400));
  assert!(matches("max-[calc(10rem_+_1px)]", 160));
  assert!(Breakpoint::parse("min-[50%]").is_none());
}

#[test]
fn test_filters_append() {
  use crate::style::properties::Filter;

  let values = TailwindValues::from_str("blur-sm brightness-150 contrast-125")
    .expect("tailwind values should parse");
  let viewport = Viewport::new((100, 100));

  let style = Style::from(values.into_declaration_block(viewport, &Default::default()))
    .inherit(&ComputedStyle::default());

  assert_eq!(
    style.misc1_data.filter,
    vec![
      Filter::Blur(Length::Px(8.0)),
      Filter::Brightness(PercentageNumber(1.5)),
      Filter::Contrast(PercentageNumber(1.25))
    ]
  )
}

#[test]
fn test_transform_utilities_resolve_to_standard_longhands() {
  let values = TailwindValues::from_str("translate-x-4 translate-y-8 scale-75 scale-x-50")
    .expect("tailwind values should parse");
  let viewport = Viewport::new((100, 100));

  let style = Style::from(values.into_declaration_block(viewport, &Default::default()))
    .inherit(&ComputedStyle::default());

  assert_eq!(
    style.misc4_data.translate,
    Some(SpacePair::from_pair(rem(1.0), rem(2.0)))
  );
  assert_eq!(
    style.misc3_data.scale,
    Some(SpacePair::from_pair(
      PercentageNumber(0.5),
      PercentageNumber(0.75)
    ))
  );
}

#[test]
fn test_linear_gradient_apply() {
  let viewport = Viewport::new((100, 100));
  let values = TailwindValues::from_str("bg-linear-to-r from-red-500 via-green-500 to-blue-500")
    .expect("tailwind values should parse");

  let style = Style::from(values.into_declaration_block(viewport, &Default::default()))
    .inherit(&ComputedStyle::default());

  assert_eq!(
    style.background_data.background_image,
    Some(
      [BackgroundImage::Linear(LinearGradient {
        repeating: false,
        direction: LinearGradientDirection::Keyword(GradientKeywordDirection {
          horizontal: Some(HorizontalKeyword::Right),
          vertical: None,
        }),
        // Tailwind writes `in oklab`.
        interpolation: ColorInterpolationMethod {
          specified: true,
          ..ColorInterpolationMethod::MODERN
        },
        stops: [
          GradientStop::ColorHint {
            color: color(RED_500),
            hint: Some(StopPosition(Length::Percentage(0.0))),
          },
          GradientStop::ColorHint {
            color: color("#00c950"),
            hint: Some(StopPosition(Length::Percentage(50.0))),
          },
          GradientStop::ColorHint {
            color: color(BLUE_500),
            hint: Some(StopPosition(Length::Percentage(100.0))),
          },
        ]
        .into(),
      })]
      .into()
    )
  );
}

#[test]
fn test_shadow_color_overrides_shadow_preset_in_any_order() {
  let viewport = Viewport::new((100, 100));

  for classes in ["shadow-md shadow-red-500", "shadow-red-500 shadow-md"] {
    let values = TailwindValues::from_str(classes)
      .unwrap_or_else(|_| panic!("tailwind values should parse: {classes}"));
    let style = Style::from(values.into_declaration_block(viewport, &Default::default()))
      .inherit(&ComputedStyle::default());

    assert_eq!(
      style
        .misc1_data
        .box_shadow
        .as_deref()
        .map(|shadows| &shadows[4..]),
      Some(
        &[
          BoxShadow {
            inset: false,
            offset_x: Length::Px(0.0),
            offset_y: Length::Px(4.0),
            blur_radius: Length::Px(6.0),
            spread_radius: Length::Px(-1.0),
            color: opaque(RED_500),
          },
          BoxShadow {
            inset: false,
            offset_x: Length::Px(0.0),
            offset_y: Length::Px(2.0),
            blur_radius: Length::Px(4.0),
            spread_radius: Length::Px(-2.0),
            color: opaque(RED_500),
          },
        ][..]
      )
    );
  }
}

#[test]
fn test_text_shadow_color_overrides_preset_in_any_order() {
  let viewport = Viewport::new((100, 100));

  for classes in [
    "text-shadow-sm text-shadow-red-500",
    "text-shadow-red-500 text-shadow-sm",
  ] {
    let values = TailwindValues::from_str(classes)
      .unwrap_or_else(|_| panic!("tailwind values should parse: {classes}"));
    let style = Style::from(values.into_declaration_block(viewport, &Default::default()))
      .inherit(&ComputedStyle::default());

    assert_eq!(
      style.misc_inherited1_data.text_shadow,
      Some(
        [
          TextShadow {
            offset_x: Length::Px(0.0),
            offset_y: Length::Px(1.0),
            blur_radius: Length::Px(0.0),
            color: opaque(RED_500),
          },
          TextShadow {
            offset_x: Length::Px(0.0),
            offset_y: Length::Px(1.0),
            blur_radius: Length::Px(1.0),
            color: opaque(RED_500),
          },
          TextShadow {
            offset_x: Length::Px(0.0),
            offset_y: Length::Px(2.0),
            blur_radius: Length::Px(2.0),
            color: opaque(RED_500),
          },
        ]
        .into()
      )
    );
  }
}

#[test]
fn test_filter_none_clears_previous_filters() {
  let viewport = Viewport::new((100, 100));
  let values = TailwindValues::from_str("blur-sm brightness-150 filter-none").unwrap();
  let style = Style::from(values.into_declaration_block(viewport, &Default::default()))
    .inherit(&ComputedStyle::default());
  assert_eq!(style.misc1_data.filter, Filters::default());

  let values = TailwindValues::from_str("backdrop-blur-sm backdrop-filter-none").unwrap();
  let style = Style::from(values.into_declaration_block(viewport, &Default::default()))
    .inherit(&ComputedStyle::default());
  assert_eq!(style.misc1_data.backdrop_filter, Filters::default());
}

#[test]
fn a_width_or_height_wins_over_a_size_in_any_order() {
  let size = |classes: &str| {
    let values = TailwindValues::from_str(classes).unwrap();
    let block = values.into_declaration_block(Viewport::new((100, 100)), &Default::default());
    let style = Style::from(block).inherit(&ComputedStyle::default());

    (style.box_data.width.clone(), style.box_data.height.clone())
  };

  assert_ne!(size("size-4"), size("w-6 h-8"));
  assert_eq!(size("size-4 h-8 w-6"), size("w-6 h-8"));
  assert_eq!(size("w-6 h-8 size-4"), size("w-6 h-8"));
}

#[test]
fn test_shadow_none_overrides_color_in_either_order() {
  let viewport = Viewport::new((100, 100));
  for classes in ["shadow-none shadow-red-500", "shadow-red-500 shadow-none"] {
    let values = TailwindValues::from_str(classes).unwrap();
    let style = Style::from(values.into_declaration_block(viewport, &Default::default()))
      .inherit(&ComputedStyle::default());
    let shadows = style.misc1_data.box_shadow.as_deref().unwrap_or_default();

    assert!(
      shadows
        .iter()
        .all(|shadow| shadow.color == ColorInput::from(Color::transparent())),
      "case: {classes}"
    );
  }
}

#[test]
fn test_gradient_stop_position_is_used_in_apply() {
  let viewport = Viewport::new((100, 100));
  let values =
    TailwindValues::from_str("bg-linear-to-r from-red-500 from-10% to-blue-500 to-80%").unwrap();
  let style = Style::from(values.into_declaration_block(viewport, &Default::default()))
    .inherit(&ComputedStyle::default());
  let images = style.background_data.background_image.as_deref().unwrap();
  let [BackgroundImage::Linear(gradient)] = images else {
    panic!("expected a single linear gradient");
  };
  let positions: Vec<Length> = gradient
    .stops
    .iter()
    .filter_map(|s| match s {
      GradientStop::ColorHint {
        hint: Some(StopPosition(pos)),
        ..
      } => Some(pos.clone()),
      _ => None,
    })
    .collect();
  assert_eq!(
    positions,
    vec![Length::Percentage(10.0), Length::Percentage(80.0)]
  );
}

/// Stands in for the `:root` rule a stylesheet would supply.
fn root_with(variables: &[(&str, &str)]) -> ComputedStyle {
  let mut root = ComputedStyle::default();
  for (name, value) in variables {
    root.custom_properties.set(name, (*value).to_owned());
  }

  root
}

/// Logical sides resolve to a physical one at apply time, after substitution.
#[test]
fn test_logical_side_reads_a_css_variable() {
  let values =
    TailwindValues::from_str("ms-gutter ps-gutter").expect("tailwind values should parse");
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()));

  let computed = style.inherit(&root_with(&[("--spacing-gutter", "3rem")]));

  assert_eq!(computed.box_data.margin_left, Length::Rem(3.0));
  assert_eq!(computed.box_data.padding_left, Length::Rem(3.0));
}

#[test]
fn test_corner_radius_reads_a_css_variable() {
  let values = TailwindValues::from_str("rounded-t-card").expect("tailwind values should parse");
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()));

  let computed = style.inherit(&root_with(&[("--radius-card", "12px")]));

  assert_eq!(
    computed.surround_data.border_top_left_radius.x,
    Length::Px(12.0)
  );
}

#[test]
fn test_shadow_preset_shape_reads_a_css_variable() {
  use crate::style::properties::BoxShadow;

  let values = TailwindValues::from_str("shadow-md").expect("tailwind values should parse");
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()));

  let computed = style.inherit(&root_with(&[("--shadow-md", "0 5px 5px #ff0000")]));

  assert_eq!(
    computed
      .misc1_data
      .box_shadow
      .as_deref()
      .map(|shadows| &shadows[4..]),
    Some(
      &[BoxShadow {
        inset: false,
        offset_x: Length::Px(0.0),
        offset_y: Length::Px(5.0),
        blur_radius: Length::Px(5.0),
        spread_radius: Length::Px(0.0),
        color: ColorInput::from(Color::from_rgb(0xff0000)),
      }][..]
    )
  );
}

#[test]
fn test_text_shadow_preset_shape_reads_a_css_variable() {
  use crate::style::properties::TextShadow;

  let values = TailwindValues::from_str("text-shadow-sm").expect("tailwind values should parse");
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()));

  let computed = style.inherit(&root_with(&[("--text-shadow-sm", "1px 1px 0 #00ff00")]));

  assert_eq!(
    computed.misc_inherited1_data.text_shadow.as_deref(),
    Some(
      &[TextShadow {
        offset_x: Length::Px(1.0),
        offset_y: Length::Px(1.0),
        blur_radius: Length::Px(0.0),
        color: ColorInput::from(Color::from_rgb(0x00ff00)),
      }][..]
    )
  );
}

#[test]
fn test_breakpoint_reads_a_css_variable() {
  let overrides = BreakpointOverrides::from([("md".to_owned(), Length::Px(400.0))]);
  let viewport = Viewport::new((500, 500));
  let values = TailwindValues::from_str("md:mt-4").expect("tailwind values should parse");

  // 500px sits below the built-in 48rem, so only the override applies it.
  let unthemed = Style::from(
    values
      .clone()
      .into_declaration_block(viewport, &Default::default()),
  )
  .inherit(&ComputedStyle::default());
  assert_eq!(unthemed.box_data.margin_top, Length::Px(0.0));

  let themed = Style::from(values.into_declaration_block(viewport, &overrides))
    .inherit(&ComputedStyle::default());
  assert_eq!(themed.box_data.margin_top, rem(1.0));
}

#[test]
fn test_unknown_breakpoint_token_reads_a_css_variable() {
  let overrides = BreakpointOverrides::from([("3xl".to_owned(), Length::Px(400.0))]);
  let viewport = Viewport::new((500, 500));
  let values = TailwindValues::from_str("3xl:mt-4").expect("tailwind values should parse");

  let unthemed = Style::from(
    values
      .clone()
      .into_declaration_block(viewport, &Default::default()),
  )
  .inherit(&ComputedStyle::default());
  assert_eq!(unthemed.box_data.margin_top, Length::Px(0.0));

  let themed = Style::from(values.into_declaration_block(viewport, &overrides))
    .inherit(&ComputedStyle::default());
  assert_eq!(themed.box_data.margin_top, rem(1.0));
}

#[test]
fn test_animate_preset_reads_a_css_variable() {
  let values = TailwindValues::from_str("animate-spin").expect("tailwind values should parse");
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()));

  let computed = style.inherit(&root_with(&[("--animate-spin", "wobble 2s ease-in 3")]));

  assert_eq!(
    computed.misc1_data.animation_name.as_ref(),
    [Some("wobble".to_string())]
  );
  assert_eq!(
    computed.misc1_data.animation_duration.as_ref(),
    [AnimationTime::Seconds(2.0)]
  );
}

#[test]
fn test_animate_preset_falls_back_to_the_builtin_animation() {
  let values = TailwindValues::from_str("animate-spin").expect("tailwind values should parse");
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()));

  let computed = style.inherit(&ComputedStyle::default());

  assert_eq!(
    computed.misc1_data.animation_name.as_ref(),
    [Some("spin".to_string())]
  );
  assert_eq!(
    computed.misc1_data.animation_duration.as_ref(),
    [AnimationTime::Seconds(1.0)]
  );
  assert_eq!(
    computed.misc1_data.animation_iteration_count.as_ref(),
    [AnimationIterationCount::Infinite]
  );
}

#[test]
fn test_unknown_animate_token_reads_a_css_variable() {
  let values = TailwindValues::from_str("animate-wiggle").expect("tailwind values should parse");
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()));

  let themed = style
    .clone()
    .inherit(&root_with(&[("--animate-wiggle", "wiggle 1s linear")]));
  assert_eq!(
    themed.misc1_data.animation_name.as_ref(),
    [Some("wiggle".to_string())]
  );

  let unthemed = style.inherit(&ComputedStyle::default());
  assert_eq!(
    unthemed.misc1_data.animation_name,
    ComputedStyle::default().misc1_data.animation_name
  );
}

#[test]
fn test_blur_preset_reads_a_css_variable() {
  use crate::style::properties::Filter;

  let values =
    TailwindValues::from_str("blur-md backdrop-blur-md").expect("tailwind values should parse");
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()));

  let computed = style.inherit(&root_with(&[("--blur-md", "20px")]));

  assert_eq!(
    computed.misc1_data.filter,
    vec![Filter::Blur(Length::Px(20.0))]
  );
  assert_eq!(
    computed.misc1_data.backdrop_filter,
    vec![Filter::Blur(Length::Px(20.0))]
  );
}

#[test]
fn test_blur_preset_falls_back_to_the_builtin_radius() {
  use crate::style::properties::Filter;

  let values = TailwindValues::from_str("blur-md").expect("tailwind values should parse");
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()));

  let computed = style.inherit(&ComputedStyle::default());

  assert_eq!(
    computed.misc1_data.filter,
    vec![Filter::Blur(Length::Px(12.0))]
  );
}

#[test]
fn test_drop_shadow_preset_reads_a_css_variable() {
  use crate::style::properties::{Filter, TextShadow};

  let values = TailwindValues::from_str("drop-shadow-md").expect("tailwind values should parse");
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()));

  let computed = style.inherit(&root_with(&[("--drop-shadow-md", "0 5px 5px #ff0000")]));

  assert_eq!(
    computed.misc1_data.filter,
    vec![Filter::DropShadow(TextShadow {
      offset_x: Length::Px(0.0),
      offset_y: Length::Px(5.0),
      blur_radius: Length::Px(5.0),
      color: ColorInput::from(Color::from_rgb(0xff0000)),
    })]
  );
}

/// The built-in scale has to stay reachable as a variable, not just as a value
/// baked into the utility.
#[test]
fn test_builtin_token_is_overridable() {
  let values = TailwindValues::from_str("text-red-500").expect("tailwind values should parse");
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()));

  let computed = style.inherit(&root_with(&[("--color-red-500", "#00a63e")]));

  assert_eq!(
    computed.inherited_data.color,
    ColorInput::from(Color::from_rgb(0x00a63e))
  );
}

#[test]
fn test_spacing_step_scales_numeric_utilities() {
  let values = TailwindValues::from_str("ms-4").expect("tailwind values should parse");
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()));

  let computed = style.inherit(&root_with(&[("--spacing", "0.5rem")]));
  let sizing = SizingContext::builder()
    .viewport(Viewport::new((100, 100)))
    .build();

  // `calc(var(--spacing) * 4)` stays a calc, so read it as the length it is.
  assert_eq!(computed.box_data.margin_left.to_px(&sizing, 0.0), 32.0);
}

/// A prefix that reads two namespaces emits one variable per group, so the same
/// token can mean a size or a colour depending on which one is defined.
#[test]
fn test_overloaded_prefix_reads_either_namespace() {
  let values = TailwindValues::from_str("text-brand").expect("tailwind values should parse");
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()));

  let sized = style
    .clone()
    .inherit(&root_with(&[("--text-brand", "2rem")]));
  let coloured = style.inherit(&root_with(&[("--color-brand", "#5b21b6")]));

  assert_eq!(
    sized.inherited_data.font_size,
    FontSize::Length(Length::Rem(2.0))
  );
  assert_eq!(
    coloured.inherited_data.color,
    ColorInput::from(Color::from_rgb(0x5b21b6))
  );
}

/// An opacity modifier mixes the variable rather than falling back to the
/// built-in scale, which is how Tailwind compiles it.
#[test]
fn test_opacity_modifier_mixes_the_variable() {
  let values = TailwindValues::from_str("bg-brand-500/50").expect("tailwind values should parse");
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()));

  let computed = style.inherit(&root_with(&[("--color-brand-500", "#5b21b6")]));

  assert_eq!(
    computed
      .background_data
      .background_color
      .resolve(Color::black().into())
      .to_rgba8(),
    Color([91, 33, 182, 128])
  );
}

#[test]
fn test_aspect_keywords_survive_the_move_out_of_the_fixed_table() {
  let square = TailwindValues::from_str("aspect-square").expect("tailwind values should parse");
  let video = TailwindValues::from_str("aspect-video").expect("tailwind values should parse");

  let square =
    Style::from(square.into_declaration_block(Viewport::new((100, 100)), &Default::default()))
      .inherit(&ComputedStyle::default());
  let styled =
    Style::from(video.into_declaration_block(Viewport::new((100, 100)), &Default::default()))
      .inherit(&root_with(&[("--aspect-video", "4/3")]));

  assert_eq!(square.surround_data.aspect_ratio, AspectRatio::Ratio(1.0));
  assert_eq!(
    styled.surround_data.aspect_ratio,
    AspectRatio::Ratio(4.0 / 3.0)
  );
}

/// A custom `--text-*` token spells its line height in the companion variable,
/// not in the token itself.
#[test]
fn test_custom_text_token_line_height_reads_the_companion() {
  let values = TailwindValues::from_str("text-brand").expect("tailwind values should parse");
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()));

  let sized = style
    .clone()
    .inherit(&root_with(&[("--text-brand", "2rem")]));
  let leaded = style.inherit(&root_with(&[
    ("--text-brand", "2rem"),
    ("--text-brand--line-height", "3rem"),
  ]));

  assert_eq!(
    sized.inherited_data.line_height,
    ComputedStyle::default().inherited_data.line_height
  );
  assert_eq!(
    leaded.inherited_data.line_height,
    LineHeight::Length(Length::Rem(3.0))
  );
}

#[test]
fn test_max_w_prefers_the_container_namespace() {
  let values = TailwindValues::from_str("max-w-page").expect("tailwind values should parse");
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()));

  let both = style.clone().inherit(&root_with(&[
    ("--container-page", "60rem"),
    ("--spacing-page", "1rem"),
  ]));
  let container_only = style.inherit(&root_with(&[("--container-page", "60rem")]));

  assert_eq!(both.box_data.max_width, MaxSize::Length(Length::Rem(60.0)));
  assert_eq!(
    container_only.box_data.max_width,
    MaxSize::Length(Length::Rem(60.0))
  );
}

/// Numeric `leading-*` multiplies the spacing step, as Tailwind compiles it.
#[test]
fn test_numeric_leading_scales_with_spacing() {
  let values = TailwindValues::from_str("leading-7").expect("tailwind values should parse");
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()));

  let computed = style.inherit(&root_with(&[("--spacing", "0.5rem")]));
  let sizing = SizingContext::builder()
    .viewport(Viewport::new((100, 100)))
    .build();

  let LineHeight::Length(line_height) = &computed.inherited_data.line_height else {
    panic!("expected a length line height");
  };

  assert_eq!(line_height.to_px(&sizing, 0.0), 56.0);
}

#[test]
fn test_gradient_reads_css_variables() {
  let values = TailwindValues::from_str("bg-linear-to-r from-brand-500 to-red-500")
    .expect("tailwind values should parse");
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()));

  let computed = style.inherit(&root_with(&[
    ("--color-brand-500", "#5b21b6"),
    ("--color-red-500", "#00a63e"),
  ]));

  let images = computed
    .background_data
    .background_image
    .as_deref()
    .expect("gradient");
  let [BackgroundImage::Linear(gradient)] = images else {
    panic!("expected a single linear gradient");
  };

  let colors: Vec<ColorInput> = gradient
    .stops
    .iter()
    .map(|stop| match stop {
      GradientStop::ColorHint { color, .. } => color.clone(),
      GradientStop::Hint(..) => panic!("expected color stops"),
    })
    .collect();

  assert_eq!(
    colors,
    vec![
      ColorInput::from(Color::from_rgb(0x5b21b6)),
      ColorInput::from(Color::from_rgb(0x00a63e)),
    ]
  );
}

/// Stops and the gradient shape compose through custom properties, so utility
/// order cannot matter.
#[test]
fn test_gradient_utility_order_does_not_matter() {
  let compute = |classes: &str| {
    let values = TailwindValues::from_str(classes).expect("tailwind values should parse");

    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()))
      .inherit(&ComputedStyle::default())
      .background_data
      .background_image
      .clone()
  };

  let forward = compute("bg-linear-to-r from-red-500 to-blue-500");

  assert!(forward.is_some());
  assert_eq!(forward, compute("from-red-500 to-blue-500 bg-linear-to-r"));
}

/// Each stop sorts as the `--tw-sort` property it names, so `via-*` follows `from-*` and its
/// `--tw-gradient-stops` wins, whatever the class order.
#[test]
fn gradient_stops_sort_as_their_tw_sort() {
  let values = TailwindValues::from_str("to-green-500 via-blue-500 from-red-500").unwrap();
  let order = cascade_order(values.rules(None).iter().map(Arc::as_ref))
    .into_iter()
    .map(|rule| rule.id)
    .collect::<Vec<_>>();

  assert_eq!(
    order,
    ["from-red-500", "via-blue-500", "to-green-500"].map(class_id)
  );
}

/// Stops alone declare no `background-image`, as Tailwind compiles them.
#[test]
fn test_stops_without_a_gradient_paint_nothing() {
  let values =
    TailwindValues::from_str("from-red-500 to-blue-500").expect("tailwind values should parse");
  let computed =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()))
      .inherit(&ComputedStyle::default());

  assert_eq!(computed.background_data.background_image, None);
}

/// `--tw-*` state is `inherits: false`, so a child gradient starts from its
/// own stops, not the parent's.
#[test]
fn test_gradient_state_does_not_inherit() {
  let parent_values = TailwindValues::from_str("bg-linear-to-r from-red-500 to-blue-500")
    .expect("tailwind values should parse");
  let parent = Style::from(
    parent_values.into_declaration_block(Viewport::new((100, 100)), &Default::default()),
  )
  .inherit(&ComputedStyle::default());

  let child_values = TailwindValues::from_str("bg-radial").expect("tailwind values should parse");
  let child = Style::from(
    child_values.into_declaration_block(Viewport::new((100, 100)), &Default::default()),
  )
  .inherit(&parent);

  // With the parent's stops out of reach, `var(--tw-gradient-stops)` fails to
  // substitute and the child paints no gradient, as a browser would.
  assert_eq!(child.background_data.background_image, None);
}

/// Registering a `--tw-*` name hands it to the `@property` rule, so the child
/// starts from the initial value that rule gives rather than losing the name.
#[test]
fn test_a_registered_gradient_name_starts_from_its_initial_value() {
  let mut parent = ComputedStyle::default();
  let rule = PropertyRule {
    name: "--tw-gradient-from-position".to_owned(),
    syntax: "<length-percentage>".parse().unwrap(),
    inherits: false,
    initial_value: Some("0%".to_owned()),
    media_queries: Vec::new(),
  };

  parent
    .custom_properties
    .register_in_scope(&Arc::new(Stamped::new(
      crate::style::RegistrationSet::from_rules(HashMap::from([(rule.name.clone(), rule)])),
    )));
  parent
    .custom_properties
    .set("--tw-gradient-from-position", "25%".to_owned());

  let child = ComputedStyle::from_parent(&parent);

  assert_eq!(
    child
      .custom_properties
      .get("--tw-gradient-from-position")
      .as_deref(),
    Some("0%")
  );
}

/// The shadow colour utility overrides every layer through the variable it
/// sets, and reads its variable like any colour utility.
#[test]
fn test_shadow_color_reads_css_variables() {
  let values =
    TailwindValues::from_str("shadow-md shadow-brand-500").expect("tailwind values should parse");
  let computed =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()))
      .inherit(&root_with(&[("--color-brand-500", "#5b21b6")]));

  let shadows = computed.misc1_data.box_shadow.as_deref().expect("shadows");

  assert_eq!(shadows.len(), 6);

  for shadow in &shadows[4..] {
    assert_eq!(shadow.color, opaque("#5b21b6"));
  }
}

/// Filters compose through `--tw-*` variables in Tailwind's fixed chain
/// order, whatever order the utilities appear in.
#[test]
fn test_filters_compose_through_variables() {
  let compute = |classes: &str| {
    let values = TailwindValues::from_str(classes).expect("tailwind values should parse");

    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()))
      .inherit(&ComputedStyle::default())
      .misc1_data
      .filter
      .clone()
  };

  let forward = compute("blur-sm brightness-125");

  assert!(matches!(
    &forward[..],
    [Filter::Blur(..), Filter::Brightness(..)]
  ));
  assert_eq!(forward, compute("brightness-125 blur-sm"));
}

#[test]
fn test_translate_composes_through_variables() {
  let values =
    TailwindValues::from_str("translate-x-4 -translate-y-2").expect("tailwind values should parse");
  let computed =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()))
      .inherit(&ComputedStyle::default());

  assert_eq!(
    computed.misc4_data.translate,
    Some(SpacePair::from_pair(rem(1.0), rem(-0.5)))
  );
}

#[test]
fn a_cache_compiles_a_class_list_once() {
  let first: TailwindValues = "flex items-center gap-2".parse().unwrap();
  let second: TailwindValues = "flex items-center gap-2".parse().unwrap();
  let deserialized: TailwindValues = serde_json::from_str("\"flex items-center gap-2\"").unwrap();

  let cache = Cache::default();
  let cache = cache.tailwind();

  assert!(ptr::eq(first.rules(Some(cache)), second.rules(Some(cache))));
  assert!(ptr::eq(
    first.rules(Some(cache)),
    deserialized.rules(Some(cache))
  ));
  assert_eq!(first, second);
  assert_eq!(first, " flex  items-center gap-2 ".parse().unwrap());
}

#[test]
fn test_breakpoints_follow_the_viewport_and_theme() {
  let values: TailwindValues = "w-1 sm:w-2".parse().unwrap();
  let viewport = Viewport::new((800, 100));
  let breakpoints = BreakpointOverrides::default();
  let active = values
    .clone()
    .into_declaration_block(viewport, &breakpoints);

  for inactive_viewport in [
    Viewport::new((400, 100)),
    viewport.with_font_size(32.0),
    viewport.with_device_pixel_ratio(2.0),
  ] {
    let inactive = values
      .clone()
      .into_declaration_block(inactive_viewport, &breakpoints);
    assert_ne!(active, inactive);
  }

  let themed = values.into_declaration_block(
    viewport,
    &HashMap::from([("sm".to_owned(), Length::Px(900.0))]),
  );
  assert_ne!(active, themed);
}

/// Tailwind registers `odd:` after `first:`, so `odd:` wins whatever the class order.
#[test]
fn structural_variants_cascade_as_tailwind_registers_them() {
  let order = |classes: &str| {
    let values = TailwindValues::from_str(classes).unwrap();

    cascade_order(values.rules(None).iter().map(Arc::as_ref))
      .into_iter()
      .map(|rule| rule.order.clone())
      .collect::<Vec<_>>()
  };

  assert_eq!(order("odd:mt-2 first:mt-4"), order("first:mt-4 odd:mt-2"));

  let values = TailwindValues::from_str("odd:mt-2 first:mt-4").unwrap();
  let last = cascade_order(values.rules(None).iter().map(Arc::as_ref))
    .pop()
    .unwrap()
    .id;

  assert_eq!(last, only_rule("odd:mt-2").unwrap().id);
}

#[test]
fn media_variants_follow_the_viewport() {
  let active = |token: &str, viewport: Viewport| {
    only_rule(token)
      .expect("compiles")
      .is_active(viewport, &Default::default())
  };
  let dark = Viewport {
    color_scheme: ColorScheme::Dark,
    ..Viewport::new((100, 200))
  };
  let print = Viewport {
    media_target: MediaTarget::Print,
    ..Viewport::new((200, 100))
  };

  assert!(active("dark:w-4", dark));
  assert!(!active("dark:w-4", Viewport::new((100, 200))));
  assert!(active("portrait:w-4", dark));
  assert!(!active("portrait:w-4", print));
  assert!(active("landscape:w-4", print));
  assert!(active("print:w-4", print));
  assert!(!active("print:w-4", dark));
  assert!(active("motion-safe:w-4", dark));
  assert!(!active("motion-reduce:w-4", dark));
  assert!(!active("contrast-more:w-4", dark));
  assert!(!active("contrast-less:w-4", dark));
  assert!(!active("forced-colors:w-4", dark));
  assert!(!active("inverted-colors:w-4", dark));
  assert!(expand_apply("dark:w-4").is_none());
  assert!(expand_apply("@sm:w-4").is_none());
  assert!(expand_apply("rtl:w-4").is_none());
  assert!(expand_apply("first:w-4").is_none());
  assert!(expand_apply("w-4").is_some());
}

#[test]
fn test_equal_utilities_sort_by_name_with_numbers_by_value() {
  let values = TailwindValues::from_str("p-10 p-2 p-px").expect("tailwind values should parse");
  let names = cascade_order(values.rules(None).iter().map(Arc::as_ref))
    .into_iter()
    .map(|rule| rule.id)
    .collect::<Vec<_>>();

  assert_eq!(names, ["p-2", "p-10", "p-px"].map(class_id));
}

/// A selector whose subject is the utility's class matches only the rule's owner, and one that
/// reaches past it matches the elements it reaches.
#[test]
fn test_arbitrary_variants_reach_past_the_element_by_their_subject() {
  let owned = |token: &str| {
    only_rule(token).and_then(|rule| match rule.selector {
      TwSelector::Class(condition) => condition.map(|_| true),
      TwSelector::Nested { owned, .. } => Some(owned),
    })
  };

  for token in [
    "[&.active]:p-2",
    "[&[data-x]]:p-2",
    "[&:nth-child(4)]:p-2",
    "[.dark_&]:p-2",
    "[p]:p-2",
    "[.dark_&]:first:p-2",
    "first:p-2",
  ] {
    assert_eq!(owned(token), Some(true), "{token}");
  }

  for token in [
    "[&_p]:p-2",
    "[&>*]:p-2",
    "[.dark_&]:[&_p]:p-2",
    "[&_p]:[.dark_&]:p-2",
    "[&,&_p]:p-2",
    "[&_p]:first:p-2",
  ] {
    assert_eq!(owned(token), Some(false), "{token}");
  }

  assert_eq!(owned("p-2"), None);
  assert_eq!(owned(&format!("{}p-2", "[&,&]:".repeat(3))), Some(true));
  // Each `&`, written or implied, copies the selector so far, so a chain whose selector grows past
  // 4 KiB is dropped before matching would walk every copy.
  assert_eq!(owned(&format!("{}p-2", "[&,&]:".repeat(12))), None);
  assert_eq!(owned(&format!("{}p-2", "[&,p,p,p]:".repeat(8))), None);
  assert_eq!(owned(&format!("{}p-2", "[&_&]:".repeat(32))), None);
  assert_eq!(owned(&format!("{}p-2", "[&_p]:".repeat(17))), None);
  // Combinators nested through the variants multiply matching by the tree's depth, so past three
  // the class is dropped.
  assert_eq!(owned("[.a_&]:[&_p]:[&>*]:p-2"), Some(false));
  assert_eq!(owned("[.a_&]:[&_p]:[&>*]:[&_b]:p-2"), None);
  assert_eq!(owned(&format!("{}p-2", "[&_*]:".repeat(8))), None);
  assert_eq!(owned(&format!("[{}]:p-2", vec!["&"; 300].join(","))), None);
  assert_eq!(
    owned(&format!(
      "[&_.{}]:[{}]:p-2",
      "a".repeat(200),
      vec!["&"; 40].join(",")
    )),
    None
  );
  assert!(only_rule("before:[&_p]:p-2").is_none());
}

#[test]
fn test_min_and_max_breakpoints_stack() {
  let at = |width: u32, token: &str| {
    only_rule(token)
      .unwrap()
      .is_active(Viewport::new((width, 1000)), &Default::default())
  };

  assert!(at(700, "max-md:flex"));
  assert!(!at(800, "max-md:flex"));
  assert!(at(700, "max-[800px]:flex"));
  assert!(!at(900, "max-[800px]:flex"));
  assert!(at(700, "min-[600px]:flex"));
  assert!(!at(500, "min-[600px]:flex"));
  assert!(at(700, "min-sm:flex"));
  assert!(!at(500, "min-sm:flex"));
  assert!(at(700, "sm:max-md:flex"));
  assert!(!at(500, "sm:max-md:flex"));
  assert!(!at(800, "sm:max-md:flex"));
}

/// The box shadows `classes` compute to on an element with no variable defined.
fn computed_box_shadows(classes: &str) -> Vec<BoxShadow> {
  let values = TailwindValues::from_str(classes).unwrap();
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()))
      .inherit(&ComputedStyle::default());

  style
    .misc1_data
    .box_shadow
    .as_deref()
    .unwrap_or_default()
    .to_vec()
}

fn shadow(inset: bool, offset_y: f32, blur: f32, spread: Length, color: ColorInput) -> BoxShadow {
  BoxShadow {
    inset,
    offset_x: Length::Px(0.0),
    offset_y: Length::Px(offset_y),
    blur_radius: Length::Px(blur),
    spread_radius: spread,
    color,
  }
}

#[test]
fn test_shadow_ring_and_inset_layers_stack_as_tailwind_orders_them() {
  let transparent = || {
    shadow(
      false,
      0.0,
      0.0,
      Length::Px(0.0),
      ColorInput::from(Color::transparent()),
    )
  };
  let red = color(RED_500);
  let blue = color(BLUE_500);

  let stacked = computed_box_shadows(
    "shadow-md ring-2 ring-red-500 ring-offset-4 ring-offset-blue-500 inset-ring-3 inset-shadow-sm",
  );

  assert_eq!(stacked.len(), 6);
  assert_eq!(
    stacked[0],
    shadow(true, 2.0, 4.0, Length::Px(0.0), color("rgb(0 0 0 / 0.05)"))
  );
  assert_eq!(
    stacked[1],
    shadow(true, 0.0, 0.0, Length::Px(3.0), ColorInput::CurrentColor)
  );
  assert_eq!(stacked[2], shadow(false, 0.0, 0.0, Length::Px(4.0), blue));
  assert_eq!(stacked[3].color, red);
  assert_eq!(stacked[3].spread_radius.to_css_string(), "calc(6px)");
  assert_eq!(
    stacked[4],
    shadow(false, 4.0, 6.0, Length::Px(-1.0), color("rgb(0 0 0 / 0.1)"))
  );

  let ring = computed_box_shadows("ring inset-shadow-[0_1px_2px_red] ring-inset");

  assert_eq!(ring.len(), 5);
  assert_eq!(
    ring[0],
    shadow(true, 1.0, 2.0, Length::Px(0.0), ColorInput::named("red"))
  );
  assert_eq!(ring[1..3], [transparent(), transparent()]);
  assert!(ring[3].inset);
  assert_eq!(ring[3].color, ColorInput::CurrentColor);
  assert_eq!(ring[3].spread_radius.to_css_string(), "calc(1px)");
  assert_eq!(ring[4], transparent());
}

#[test]
fn test_corner_gradient_keeps_its_keyword_for_the_box() {
  let values = TailwindValues::from_str("bg-linear-to-br from-red-500 to-blue-500").unwrap();
  let style =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()))
      .inherit(&ComputedStyle::default());
  let images = style.background_data.background_image.as_deref().unwrap();
  let [BackgroundImage::Linear(gradient)] = images else {
    panic!("expected a single linear gradient");
  };

  assert_eq!(
    gradient.direction,
    LinearGradientDirection::Keyword(GradientKeywordDirection {
      horizontal: Some(HorizontalKeyword::Right),
      vertical: Some(VerticalKeyword::Bottom),
    })
  );
}

#[test]
fn test_bare_drop_shadow_draws_both_theme_layers() {
  use crate::style::properties::{Filter, TextShadow};

  let values = TailwindValues::from_str("drop-shadow").unwrap();
  let computed =
    Style::from(values.into_declaration_block(Viewport::new((100, 100)), &Default::default()))
      .inherit(&ComputedStyle::default());
  let layer = |blur: f32, shade: &str| {
    Filter::DropShadow(TextShadow {
      offset_x: Length::Px(0.0),
      offset_y: Length::Px(1.0),
      blur_radius: Length::Px(blur),
      color: color(shade),
    })
  };

  assert_eq!(
    computed.misc1_data.filter,
    vec![
      layer(2.0, "rgb(0 0 0 / 0.1)"),
      layer(1.0, "rgb(0 0 0 / 0.06)")
    ]
  );
}

/// A breakpoint's `em` resolves in CSS px, as the media query it compiles to does, so `40em` is
/// 640 CSS px at any device pixel ratio.
#[test]
fn an_em_breakpoint_resolves_in_css_px() {
  let mut viewport = Viewport::new((1000, 300));

  viewport.device_pixel_ratio = 2.0;

  let matches = |token: &str| {
    Breakpoint::parse(token)
      .is_some_and(|breakpoint| breakpoint.matches(viewport, &Default::default()))
  };

  assert!(!matches("min-[40em]"));
  assert!(matches("max-[40em]"));
  assert!(matches("min-[20em]"));
}

#[test]
fn arbitrary_opacity_modifiers_match_the_bare_percentage() {
  let block = |class: &str| {
    format!(
      "{:?}",
      TailwindValues::from_str(class)
        .expect("tailwind values should parse")
        .into_declaration_block(Viewport::new((100, 100)), &Default::default())
    )
  };
  let dropped = block("unknown-utility");

  for prefix in [
    "bg",
    "text",
    "border",
    "border-t",
    "border-r",
    "border-b",
    "border-l",
    "border-x",
    "border-y",
    "outline",
    "decoration",
    "shadow",
    "inset-shadow",
    "ring",
    "ring-offset",
    "inset-ring",
    "text-shadow",
    "from",
    "via",
    "to",
  ] {
    for color in ["black", "pink-500", "brand-500", "current"] {
      // `text-brand-500` may also name a size, whose modifier is a line height.
      if (prefix, color) == ("text", "brand-500") {
        continue;
      }
      for (arbitrary, bare) in [("[.5]", "50"), ("[0.5]", "50"), ("[71.25%]", "71.25")] {
        let expected = block(&format!("{prefix}-{color}/{bare}"));

        assert_eq!(
          block(&format!("{prefix}-{color}/{arbitrary}")),
          expected,
          "{prefix}-{color}/{arbitrary}"
        );
      }
    }
  }

  assert_ne!(block("bg-black/[.5]"), dropped);
  assert_eq!(block("bg-black/huge"), dropped);
}

#[test]
fn containers_accept_types_and_names() {
  let size = StyleDeclaration::container_type(ContainerType::Size);
  let name = StyleDeclaration::container_name(ContainerName::from_css_str("sidebar").unwrap());
  for (class, expected) in [
    ("@container-size/sidebar", vec![size.clone(), name.clone()]),
    ("@container-[size]", vec![size]),
    (
      "@container-normal/sidebar",
      vec![
        StyleDeclaration::container_type(ContainerType::Normal),
        name,
      ],
    ),
  ] {
    let rule = only_rule(class).expect("a container utility");
    assert!(rule.declarations.iter().eq(&expected), "{class}");
  }
  assert!(only_rule("@container-foo").is_none());
}

#[test]
fn previous_spellings_use_the_same_declarations() {
  for (old, new) in [
    ("grow-1.5", "grow-[1.5]"),
    ("opacity-70.1", "opacity-[70.1%]"),
    ("border-1.5", "border-[1.5px]"),
  ] {
    assert_eq!(
      only_rule(old).unwrap().declarations,
      only_rule(new).unwrap().declarations
    );
  }
}

#[test]
fn negative_color_is_rejected() {
  assert!(only_rule("-bg-red-500").is_none());
  assert!(only_rule("-text-blue-500").is_none());
}

/// What the utility `class` declares without a theme of the document's own.
fn drawn(class: &str) -> Vec<StyleDeclaration> {
  only_rule(class)
    .unwrap_or_else(|| panic!("{class} is no utility"))
    .declarations
    .iter()
    .flat_map(|declaration| {
      declaration
        .clone()
        .substituted(&CustomProperties::default())
    })
    .collect()
}

/// Where takumi keeps drawing what it drew before its classes came from Tailwind's compiler.
#[test]
fn classes_that_keep_their_2_x_look() {
  for (class, css) in [
    ("rounded-full", "border-radius: 9999px"),
    ("rounded-tl-full", "border-top-left-radius: 9999px"),
    (
      "rounded-s-full",
      "border-start-start-radius: 9999px; border-end-start-radius: 9999px",
    ),
    ("line-clamp-3", "line-clamp: 3"),
    ("line-clamp-none", "line-clamp: none"),
    ("w-dvw", "width: 100dvw"),
    ("h-cqb", "height: 100cqb"),
    ("p-1/2", "padding: calc(1 / 2 * 100%)"),
    ("mt-3.1", "margin-top: calc(0.25rem * 3.1)"),
    ("-left-3xl", "left: calc(48rem * -1)"),
    ("w-prose", "width: 65ch"),
    ("justify-[start]", "justify-content: start"),
    ("overflow-[hidden]", "overflow: hidden"),
    ("border-1.5", "border-style: solid; border-width: 1.5px"),
    ("bg-red-500", "background-color: #fb2c36"),
    ("font-serif", "font-family: serif"),
    (
      "text-xs",
      "font-size: 0.75rem; line-height: calc(1 / 0.75 * 1em)",
    ),
  ] {
    let node = |tw: Option<&str>| {
      let node = Node::container([]).with_tag_name("a");

      match tw {
        Some(tw) => node.with_tw(tw.parse().expect("a class list")),
        None => node,
      }
    };
    let render = |node, css: &str| {
      render_root(GEIST, "Geist", node, css)
        .root()
        .context
        .style
        .clone()
    };

    assert_eq!(
      render(node(Some(class)), "a { color: red }"),
      render(node(None), &format!("a {{ color: red; {css} }}")),
      "{class}"
    );
  }
}

#[test]
fn test_utilities_that_set_a_single_property() {
  for (token, declaration) in [
    ("-z-10", StyleDeclaration::z_index(ZIndex::Integer(-10))),
    ("order-first", StyleDeclaration::order(Order(-9999))),
    ("-order-2", StyleDeclaration::order(Order(-2))),
    ("float-start", StyleDeclaration::float(Float::InlineStart)),
    (
      "break-inside-avoid",
      StyleDeclaration::break_inside(BreakInside::Avoid),
    ),
    (
      "break-after-page",
      StyleDeclaration::break_after(BreakBetween::Page),
    ),
    (
      "-underline-offset-2",
      StyleDeclaration::text_underline_offset(TextUnderlineOffset::Length(Length::Px(-2.0))),
    ),
    (
      "-outline-offset-2",
      StyleDeclaration::outline_offset(Length::Px(-2.0)),
    ),
    (
      "items-center-safe",
      StyleDeclaration::align_items(AlignItems::SafeCenter),
    ),
    (
      "items-end-safe",
      StyleDeclaration::align_items(AlignItems::SafeFlexEnd),
    ),
    (
      "items-end",
      StyleDeclaration::align_items(AlignItems::FlexEnd),
    ),
    (
      "justify-start",
      StyleDeclaration::justify_content(JustifyContent::FlexStart),
    ),
    (
      "justify-[start]",
      StyleDeclaration::justify_content(JustifyContent::Start),
    ),
    (
      "justify-items-end",
      StyleDeclaration::justify_items(AlignItems::End),
    ),
    (
      "max-w-prose",
      StyleDeclaration::max_width(Length::Ch(65.0).into()),
    ),
    ("table-row", StyleDeclaration::display(Display::TableRow)),
  ] {
    assert_eq!(drawn(token), [declaration], "{token}");
  }

  assert_eq!(drawn("bg-gradient-to-r"), drawn("bg-linear-to-r"));
  assert_eq!(only_rule("-z-auto").unwrap().needs, ["--z-index-auto"]);
}

/// `space-*` and `divide-*` style the children, so a child's own margin wins over them, and
/// `@apply` cannot write them on the element.
#[test]
fn test_space_and_divide_style_the_children() {
  for token in [
    "space-x-2",
    "-space-x-2",
    "space-y-reverse",
    "divide-x",
    "divide-y-2",
    "divide-dashed",
    "divide-gray-200",
  ] {
    let rule = only_rule(token).unwrap();
    let TwSelector::Nested { owned, list } = &rule.selector else {
      panic!("{token} styles the element");
    };

    assert!(!owned, "{token}");
    assert_eq!(rule.specificity(list.slice().first()), 0, "{token}");
    assert_eq!(expand_apply(token), None, "{token}");
  }

  assert!(only_rule("[&_ul]:space-y-2").is_some());
  assert!(only_rule("before:space-y-2").is_none());
}

#[test]
fn a_border_style_resets_the_width_below_every_author_rule() {
  let tw = TailwindValues::from_str("border-dashed").expect("a utility");

  for (css, width) in [("@layer base { * { border-width: 4px } }", 4.0), ("", 0.0)] {
    let node = render_root(GEIST, "Geist", Node::container([]).with_tw(tw.clone()), css);

    assert_eq!(node.root().border_px().top, width, "{css}");
  }
}

#[test]
fn theme_variables_override_builtin_keywords() {
  let rounded = Style::from(
    TailwindValues::from_str("rounded-full")
      .unwrap()
      .into_declaration_block(Viewport::new((100, 100)), &Default::default()),
  )
  .inherit(&root_with(&[("--radius-full", "8px")]));
  assert_eq!(rounded.surround_data.border_top_left_radius.x, Length::Px(8.0));

  #[cfg(feature = "native-motion")]
  {
    use crate::style::Perspective;

    let persp = Style::from(
      TailwindValues::from_str("perspective-none")
        .unwrap()
        .into_declaration_block(Viewport::new((100, 100)), &Default::default()),
    );
    assert_eq!(
      persp.clone().inherit(&ComputedStyle::default()).misc4_data.perspective,
      Perspective::None
    );
    assert_eq!(
      persp
        .inherit(&root_with(&[("--perspective-none", "600px")]))
        .misc4_data
        .perspective,
      Perspective::Length(Length::Px(600.0))
    );

    let origin = Style::from(
      TailwindValues::from_str("perspective-origin-top")
        .unwrap()
        .into_declaration_block(Viewport::new((100, 100)), &Default::default()),
    );
    let themed_origin = origin.inherit(&root_with(&[("--perspective-origin-top", "25% 75%")]));
    assert_eq!(
      themed_origin.misc4_data.perspective_origin.to_point(1.0, 100.0, 100.0),
      (25.0, 75.0)
    );
    assert_eq!(themed_origin.misc4_data.perspective, Perspective::None);
  }
}
