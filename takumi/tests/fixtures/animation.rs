use std::f32::consts::PI;

use takumi::{
  prelude::{Length::*, *},
  render_animation,
};

use crate::test_utils::{CONTEXT, run_animation_fixture_test};

const BOUNCING_TEXT_FPS: u32 = 10;
const BOUNCING_TEXT_DURATION_MS: u32 = 900;
const KEYFRAME_INTERPOLATION_FPS: u32 = 10;
const KEYFRAME_INTERPOLATION_DURATION_MS: u32 = 1200;

fn bouncing_text_frames() -> Vec<Node> {
  let frame_count = BOUNCING_TEXT_DURATION_MS * BOUNCING_TEXT_FPS / 1000;
  let denominator = frame_count.saturating_sub(1).max(1) as f32;
  (0..frame_count)
    .map(|frame_index| {
      let progress = frame_index as f32 / denominator;
      let bounce = (progress * 2.0 * PI).sin().abs();
      let y_offset = -140.0 * bounce;

      bouncing_text_node(y_offset)
    })
    .collect()
}

fn bouncing_text_node(y_offset: f32) -> Node {
  Node::container([Node::container([bouncing_text_label()]).with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::transform(Some(
        [Transform::Translate(Px(0.0), Px(y_offset))].into(),
      ))),
  )])
  .with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::background_color(ColorInput::from(Color(
        [240, 240, 240, 255],
      ))))
      .with(StyleDeclaration::width(Percentage(100.0)))
      .with(StyleDeclaration::height(Percentage(100.0)))
      .with(StyleDeclaration::flex_direction(FlexDirection::Column))
      .with(StyleDeclaration::align_items(AlignItems::Center))
      .with(StyleDeclaration::justify_content(JustifyContent::Center)),
  )
}

fn bouncing_text_label() -> Node {
  Node::text("Takumi Renders Animated image 🔥".to_string()).with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::font_size(Px(56.0).into()))
      .with(StyleDeclaration::font_family(
        FontFamily::from_css_str("monospace").expect("valid generic family"),
      ))
      .with(StyleDeclaration::font_weight(FontWeight::from(700.0)))
      .with(StyleDeclaration::color(ColorInput::from(Color([
        10, 10, 10, 255,
      ])))),
  )
}

fn keyframe_interpolation_node() -> Node {
  let stage_children: Vec<Node> = vec![
    Node::text("Stylesheet keyframes".to_string())
      .with_tag_name("p")
      .with_class_name("eyebrow"),
    Node::container([Node::container([Node::text("Takumi".to_string())
      .with_tag_name("span")
      .with_class_name("label")])
    .with_tag_name("div")
    .with_class_name("chip")])
    .with_tag_name("div")
    .with_class_name("track"),
  ];

  Node::container([Node::container(stage_children)
    .with_tag_name("section")
    .with_class_name("stage")
    .with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::flex_direction(FlexDirection::Column))
        .with(StyleDeclaration::justify_content(JustifyContent::Center))
        .with(StyleDeclaration::align_items(AlignItems::Center)),
    )])
  .with_tag_name("div")
  .with_class_name("root")
  .with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::width(Percentage(100.0)))
      .with(StyleDeclaration::height(Percentage(100.0)))
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::justify_content(JustifyContent::Center))
      .with(StyleDeclaration::align_items(AlignItems::Center))
      .with(StyleDeclaration::background_color(ColorInput::from(Color(
        [242, 244, 247, 255],
      )))),
  )
}

fn keyframe_interpolation_frames() -> Vec<AnimationFrame> {
  let scene = SequentialScene::builder()
    .options(keyframe_interpolation_options())
    .duration_ms(KEYFRAME_INTERPOLATION_DURATION_MS)
    .build();

  render_animation(&[scene], KEYFRAME_INTERPOLATION_FPS).unwrap()
}

fn keyframe_interpolation_options() -> RenderOptions<'static> {
  let stylesheet = StyleSheet::parse(KEYFRAME_INTERPOLATION_CSS)
    .unwrap_or_else(|error| panic!("expected stylesheet to parse: {error:?}"));

  RenderOptions::builder()
    .viewport(Viewport::new((800, 400)))
    .node(keyframe_interpolation_node())
    .fonts(&CONTEXT)
    .stylesheet(stylesheet.into())
    .build()
}

const KEYFRAME_INTERPOLATION_CSS: &str = r#"
    .stage {
      width: 760px;
      height: 320px;
      padding: 36px;
      row-gap: 28px;
      border-radius: 28px;
      background: rgb(15, 23, 42);
      box-shadow: 0 20px 60px rgba(15, 23, 42, 0.22);
    }

    .eyebrow {
      color: rgb(148, 163, 184);
      font-size: 28px;
    }

    .track {
      width: 620px;
      height: 124px;
      padding: 18px;
      border-radius: 999px;
      background: rgb(30, 41, 59);
    }

    .chip {
      width: 120px;
      height: 88px;
      border-radius: 999px;
      background: rgb(56, 189, 248);
      display: flex;
      justify-content: center;
      align-items: center;
      animation-name: glide;
      animation-duration: 600ms;
      animation-timing-function: ease-in;
      animation-iteration-count: infinite;
      animation-direction: alternate;
      animation-fill-mode: both;
    }

    .label {
      color: white;
      font-size: 34px;
      font-weight: 700;
    }

    @keyframes glide {
      0% {
        width: 120px;
        background-color: rgb(56, 189, 248);
      }

      40% {
        width: 280px;
        background-color: rgb(168, 85, 247);
      }

      100% {
        width: 520px;
        background-color: rgb(244, 114, 182);
      }
    }
  "#;

#[test]
fn animation_bouncing_text() {
  run_animation_fixture_test(
    bouncing_text_frames(),
    "animation_bouncing_text",
    BOUNCING_TEXT_DURATION_MS,
    BOUNCING_TEXT_FPS,
  );
}

#[test]
fn animation_keyframe_interpolation() {
  run_animation_fixture_test(
    keyframe_interpolation_frames(),
    "animation_keyframe_interpolation",
    KEYFRAME_INTERPOLATION_DURATION_MS,
    KEYFRAME_INTERPOLATION_FPS,
  );
}

const STARTING_STYLE_TRANSITION_FPS: u32 = 10;
const STARTING_STYLE_TRANSITION_DURATION_MS: u32 = 300;

fn starting_style_transition_frames() -> Vec<AnimationFrame> {
  let stylesheet = StyleSheet::parse(
    r#"
      .stage {
        display: flex;
        width: 100%;
        height: 100%;
        align-items: center;
        justify-content: center;
        background: rgb(15, 23, 42);
      }

      .card {
        width: 280px;
        height: 112px;
        border-radius: 20px;
        display: flex;
        align-items: center;
        justify-content: center;
        background-color: rgb(56, 189, 248);
        color: rgb(15, 23, 42);
        font-size: 28px;
        font-weight: 700;
        opacity: 1;
        transform: translateY(0px);
        clip-path: inset(0px 0px 0px 0px round 20px);
        transition:
          opacity 200ms linear,
          transform 200ms linear,
          background-color 200ms linear,
          clip-path 200ms linear;

        @starting-style {
          opacity: 0.2;
          transform: translateY(48px);
          background-color: rgb(129, 140, 248);
          clip-path: inset(0px 70px 0px 70px round 20px);
        }
      }
    "#,
  )
  .unwrap_or_else(|error| panic!("expected stylesheet to parse: {error:?}"));

  let root = Node::container([Node::container([Node::text("Starting style".to_string())])
    .with_tag_name("div")
    .with_class_name("card")])
  .with_tag_name("div")
  .with_class_name("stage");

  let scene = SequentialScene::builder()
    .options(
      RenderOptions::builder()
        .viewport(Viewport::new((480, 240)))
        .node(root)
        .fonts(&CONTEXT)
        .stylesheet(stylesheet.into())
        .build(),
    )
    .duration_ms(STARTING_STYLE_TRANSITION_DURATION_MS)
    .build();

  render_animation(&[scene], STARTING_STYLE_TRANSITION_FPS).unwrap()
}

#[test]
fn animation_starting_style_transition() {
  run_animation_fixture_test(
    starting_style_transition_frames(),
    "animation_starting_style_transition",
    STARTING_STYLE_TRANSITION_DURATION_MS,
    STARTING_STYLE_TRANSITION_FPS,
  );
}
