use std::fs;

use takumi::prelude::{Length::*, *};

use crate::test_utils::{
  CONTEXT, TEST_IMAGES, create_test_viewport, measure_with_css, repo_base_path, run_texts,
};

fn create_measure_viewport_with_dpr(device_pixel_ratio: f32) -> Viewport {
  Viewport::new((
    (1200.0 * device_pixel_ratio) as u32,
    (630.0 * device_pixel_ratio) as u32,
  ))
  .with_device_pixel_ratio(device_pixel_ratio)
}

fn measure(node: Node, viewport: Viewport) -> MeasuredNode {
  takumi::measure(
    RenderOptions::builder()
      .viewport(viewport)
      .node(node)
      .fonts(&CONTEXT)
      .images(TEST_IMAGES.clone())
      .build(),
  )
  .unwrap()
}

/// Whether any node under `node`, at any depth, matches.
fn has_descendant(node: &MeasuredNode, matches: impl Fn(&MeasuredNode) -> bool + Copy) -> bool {
  node
    .children
    .iter()
    .any(|child| matches(child) || has_descendant(child, matches))
}

fn assert_close(actual: f32, expected: f32) {
  assert!(
    (actual - expected).abs() <= 0.01,
    "expected {expected}, got {actual}"
  );
}

fn assert_within(actual: f32, expected: f32, tolerance: f32) {
  assert!(
    (actual - expected).abs() <= tolerance,
    "expected {expected} +/- {tolerance}, got {actual}"
  );
}

fn measured_text_runs(result: &MeasuredNode) -> &[MeasuredTextRun] {
  if !result.runs.is_empty() {
    return &result.runs;
  }

  assert!(
    !result.children.is_empty(),
    "no measured text runs found in {result:#?}"
  );
  assert_eq!(result.children.len(), 1);
  &result.children[0].runs
}

fn assert_text_runs_same(actual: &[MeasuredTextRun], expected: &[MeasuredTextRun]) {
  assert_eq!(actual.len(), expected.len());

  for (actual, expected) in actual.iter().zip(expected) {
    assert_eq!(actual.text, expected.text);
    assert_within(actual.x, expected.x, 0.05);
    assert_within(actual.y, expected.y, 0.05);
    assert_within(actual.width, expected.width, 0.05);
    assert_within(actual.height, expected.height, 0.05);
  }
}

fn assert_measured_node_same(actual: &MeasuredNode, expected: &MeasuredNode) {
  assert_within(actual.width, expected.width, 0.05);
  assert_within(actual.height, expected.height, 0.05);

  for (actual, expected) in actual.transform.iter().zip(expected.transform.iter()) {
    assert_within(*actual, *expected, 0.05);
  }

  assert_text_runs_same(&actual.runs, &expected.runs);
  assert_eq!(actual.children.len(), expected.children.len());
  for (actual, expected) in actual.children.iter().zip(expected.children.iter()) {
    assert_measured_node_same(actual, expected);
  }
}

#[test]
fn test_measure_simple_container() {
  let node: Node = Node::container([]).with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::width(Px(100.0)))
      .with(StyleDeclaration::height(Px(100.0)))
      .with(StyleDeclaration::background_color(ColorInput::from(Color(
        [255, 0, 0, 255],
      )))),
  );

  let result = measure(node, create_test_viewport());

  assert_eq!(
    result,
    MeasuredNode {
      width: 100.0,
      height: 100.0,
      transform: Affine::IDENTITY.to_cols_array(),
      children: Vec::new(),
      runs: Vec::new(),
    }
  );
}

#[test]
fn test_measure_text_node() {
  let node: Node = Node::text("Hello World".to_string()).with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::width(Px(300.0)))
      .with(StyleDeclaration::font_size(Px(20.0).into())),
  );

  let result = measure(node, create_test_viewport());

  assert_eq!(
    result,
    MeasuredNode {
      width: 300.0,
      height: 26.0,
      transform: Affine::IDENTITY.to_cols_array(),
      children: vec![MeasuredNode {
        width: 105.46875,
        height: 26.0,
        transform: Affine::IDENTITY.to_cols_array(),
        children: Vec::new(),
        runs: vec![MeasuredTextRun {
          text: "Hello World".to_string(),
          x: 0.0,
          y: -0.10000038,
          width: 105.45999,
          height: 26.0,
        }],
      }],
      runs: Vec::new(),
    }
  )
}

#[test]
fn test_measure_flex_text_node_centers_inner_text() {
  let node: Node = Node::text("Hello World".to_string()).with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::width(Px(300.0)))
      .with(StyleDeclaration::height(Px(120.0)))
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::justify_content(JustifyContent::Center))
      .with(StyleDeclaration::align_items(AlignItems::Center))
      .with(StyleDeclaration::font_size(Px(20.0).into())),
  );

  let result = measure(node, create_test_viewport());

  assert_eq!(result.width, 300.0);
  assert_eq!(result.height, 120.0);
  assert_eq!(result.children.len(), 1);
  assert_eq!(result.runs.len(), 0);

  let anonymous_item = &result.children[0];
  assert_eq!(anonymous_item.runs.len(), 1);
  let run = &anonymous_item.runs[0];
  let expected_x = (result.width - run.width) / 2.0;
  let expected_y = (result.height - run.height) / 2.0;
  let global_run_x = anonymous_item.transform[4] + run.x;
  let global_run_y = anonymous_item.transform[5] + run.y;
  assert!(
    (global_run_x - expected_x).abs() <= 1.0,
    "run.x = {}",
    global_run_x
  );
  assert!(
    (global_run_y - expected_y).abs() <= 1.0,
    "run.y = {}",
    global_run_y
  );
}

#[test]
fn test_measure_flex_text_node_anonymous_item_uses_intrinsic_size() {
  let node: Node = Node::text("Hello World".to_string()).with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::width(Px(300.0)))
      .with(StyleDeclaration::height(Px(120.0)))
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::justify_content(JustifyContent::Center))
      .with(StyleDeclaration::align_items(AlignItems::Center))
      .with(StyleDeclaration::font_size(Px(20.0).into())),
  );

  let result = measure(node, create_test_viewport());

  assert_eq!(result.children.len(), 1);
  let anonymous_item = &result.children[0];

  assert!(
    anonymous_item.width < result.width,
    "anonymous item width should be intrinsic, got child={} parent={}",
    anonymous_item.width,
    result.width
  );
  assert!(
    anonymous_item.height <= result.height,
    "anonymous item height should fit parent, got child={} parent={}",
    anonymous_item.height,
    result.height
  );
}

#[test]
fn test_measure_inline_layout() {
  let children: Vec<Node> = vec![
    Node::text("Hello World".to_string())
      .with_style(Style::default().with(StyleDeclaration::display(Display::Inline))),
    Node::image("assets/images/yeecord.png").with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Inline))
        .with(StyleDeclaration::background_color(ColorInput::from(Color(
          [255, 0, 0, 255],
        )))),
    ),
    Node::text("This is Takumi Speaking".to_string())
      .with_style(Style::default().with(StyleDeclaration::display(Display::Inline))),
  ];

  let node: Node = Node::container(children).with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::width(Px(400.0)))
      .with(StyleDeclaration::height(Px(300.0)))
      .with(StyleDeclaration::font_size(Px(20.0).into()))
      .with(StyleDeclaration::display(Display::Block)),
  );

  let result = measure(node, create_test_viewport());

  assert_eq!(result.width, 400.0);
  assert_eq!(result.height, 300.0);
  assert_eq!(result.transform, Affine::IDENTITY.to_cols_array());

  assert_eq!(result.children.len(), 1);
  let inline_image = &result.children[0];
  assert_eq!(inline_image.width, 128.0);
  assert_eq!(inline_image.height, 128.0);
  assert_within(inline_image.transform[4], 105.47, 0.1);
  assert_within(inline_image.transform[5], 0.0, 1.5);

  assert_eq!(result.runs.len(), 3);

  let first = &result.runs[0];
  assert_eq!(first.text, "Hello World");
  assert_within(first.x, 0.0, 0.1);
  assert_within(first.y, 108.0, 1.5);
  assert_within(first.width, 105.47, 0.1);
  assert_within(first.height, 26.0, 0.1);

  let second = &result.runs[1];
  assert_eq!(second.text, "This is Takumi");
  assert_within(second.x, 233.47, 0.1);
  assert_within(second.y, 108.0, 1.5);
  assert_within(second.height, 26.0, 0.1);

  let third = &result.runs[2];
  assert_eq!(third.text, "Speaking");
  assert_within(third.x, 0.0, 0.1);
  assert_within(third.y, 134.0, 1.5);
  assert_within(third.width, 85.73, 0.1);
  assert_within(third.height, 26.0, 0.1);
}

#[test]
fn test_measure_text_fit_per_line_grow_scales_run_geometry() {
  let base_style = Style::default()
    .with(StyleDeclaration::display(Display::Flex))
    .with(StyleDeclaration::width(Px(320.0)))
    .with(StyleDeclaration::font_size(Px(34.0).into()))
    .with(StyleDeclaration::line_height(LineHeight::Unitless(1.0)))
    .with(StyleDeclaration::text_wrap_mode(TextWrapMode::NoWrap))
    .with(StyleDeclaration::white_space_collapse(
      WhiteSpaceCollapse::PreserveBreaks,
    ));
  let text = "Short\nA much longer line".to_string();

  let no_fit = measure(
    Node::text(text.clone()).with_style(base_style.clone()),
    create_test_viewport(),
  );
  let fit = measure(
    Node::text(text).with_style(
      base_style.clone().with(StyleDeclaration::text_fit(
        TextFit::builder()
          .mode(TextFitMode::Grow)
          .target(TextFitTarget::PerLineAll)
          .limit(Some(1.8))
          .build(),
      )),
    ),
    create_test_viewport(),
  );

  let no_fit_runs = measured_text_runs(&no_fit);
  let fit_runs = measured_text_runs(&fit);
  assert_eq!(no_fit_runs.len(), 2);
  assert_eq!(fit_runs.len(), 2);
  assert!(fit_runs[0].width > no_fit_runs[0].width);
  assert!(fit_runs[0].height > no_fit_runs[0].height);
  assert!(fit.children[0].height > no_fit.children[0].height);
}

/// Padding wider than the box leaves the text a negative available width.
#[test]
fn test_measure_padding_wider_than_the_box_does_not_panic() {
  let node = Node::from_html(
    r#"<div style="width:40px"><div style="padding:0 60px; font-size:24px">word up</div></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parse");
  let out = measure(node, create_test_viewport());

  assert_close(out.width, 40.0);
}

/// A content-box box once wrapped its text against its border-box width.
#[test]
fn test_measure_content_box_wraps_inside_its_padding() {
  let text = "aa bb cc dd ee ff gg hh";
  let content_box = measure(
    Node::from_html(
      &format!(
        r#"<div style="display:flex"><div style="box-sizing:content-box; width:100px; padding:0 40px; font-size:24px">{text}</div></div>"#
      ),
      FromHtmlOptions::default(),
    )
    .expect("parse"),
    create_test_viewport(),
  );
  let border_box = measure(
    Node::from_html(
      &format!(
        r#"<div style="display:flex"><div style="box-sizing:border-box; width:180px; padding:0 40px; font-size:24px">{text}</div></div>"#
      ),
      FromHtmlOptions::default(),
    )
    .expect("parse"),
    create_test_viewport(),
  );

  assert_close(content_box.height, border_box.height);
}

/// `display: flow-root` makes the box a block formatting context root, so a
/// child's top margin no longer collapses out of it and a float stays inside.
#[test]
fn test_measure_flow_root_establishes_a_block_formatting_context() {
  let margin_container = |display: &str| {
    Node::from_html(
      &format!(
        r#"<div style="width:200px"><div style="display:{display}; width:200px"><div style="margin-top:40px; height:20px"></div></div></div>"#
      ),
      FromHtmlOptions::default(),
    )
    .expect("parse")
  };
  let float_container = |display: &str| {
    Node::from_html(
      &format!(
        r#"<div style="width:200px"><div style="display:{display}; width:200px"><div style="float:left; width:50px; height:30px"></div></div></div>"#
      ),
      FromHtmlOptions::default(),
    )
    .expect("parse")
  };

  let block_margin = measure(margin_container("block"), create_test_viewport());
  let flow_root_margin = measure(margin_container("flow-root"), create_test_viewport());
  let block_float = measure(float_container("block"), create_test_viewport());
  let flow_root_float = measure(float_container("flow-root"), create_test_viewport());

  assert_close(block_margin.children[0].height, 20.0);
  assert_close(flow_root_margin.children[0].height, 60.0);
  assert_close(block_float.children[0].height, 0.0);
  assert_close(flow_root_float.children[0].height, 30.0);
}

/// `contain: layout` and `contain: paint` make the box an independent
/// formatting context, so a float inside it stops escaping.
#[test]
fn test_measure_contain_establishes_an_independent_formatting_context() {
  let container = |contain: &str| {
    Node::from_html(
      &format!(
        r#"<div style="width:200px"><div style="display:block; contain:{contain}; width:200px"><div style="float:left; width:50px; height:30px"></div></div></div>"#
      ),
      FromHtmlOptions::default(),
    )
    .expect("parse")
  };

  let none = measure(container("none"), create_test_viewport());
  let layout = measure(container("layout"), create_test_viewport());
  let paint = measure(container("paint"), create_test_viewport());
  let size_only = measure(container("size"), create_test_viewport());

  assert_close(none.children[0].height, 0.0);
  assert_close(layout.children[0].height, 30.0);
  assert_close(paint.children[0].height, 30.0);
  // Size containment is parsed but does not reach layout.
  assert_close(size_only.children[0].height, 0.0);
}

/// `balance` spreads the items so the largest line is as small as possible, and
/// `flex-line-count` asks for a minimum number of lines.
#[test]
fn test_measure_flex_wrap_balance_evens_out_the_lines() {
  let container = |wrap: &str| {
    Node::from_html(
      &format!(
        r#"<div style="display:flex; flex-wrap:{wrap}; width:300px; align-items:flex-start"><div style="width:84px; height:20px"></div><div style="width:84px; height:20px"></div><div style="width:84px; height:20px"></div><div style="width:84px; height:20px"></div></div>"#
      ),
      FromHtmlOptions::default(),
    )
    .expect("parse")
  };

  let wrap = measure(container("wrap"), create_test_viewport());
  let balance = measure(container("wrap balance"), create_test_viewport());
  let three_lines = measure(
    container("wrap balance; flex-line-count:3"),
    create_test_viewport(),
  );

  assert_close(wrap.height, 40.0);
  assert_close(balance.height, 40.0);
  assert_close(three_lines.height, 60.0);
  // Balancing four equal items over two lines puts two on each.
  assert_close(wrap.children[3].transform[5], 20.0);
  assert_close(balance.children[2].transform[5], 20.0);
}

/// The CSS Sizing keywords size a box from its content instead of its
/// containing block.
#[test]
fn test_measure_sizing_keywords_size_from_the_content() {
  let box_with = |width: &str| {
    Node::from_html(
      &format!(
        r#"<div style="display:flex; width:400px; align-items:flex-start"><div style="display:block; width:{width}; font-size:20px">alpha beta gamma delta</div></div>"#
      ),
      FromHtmlOptions::default(),
    )
    .expect("parse")
  };
  let measured = |width: &str| measure(box_with(width), create_test_viewport()).children[0].width;

  let min_content = measured("min-content");
  let max_content = measured("max-content");
  let fit_content = measured("fit-content");
  let stretch = measured("stretch");
  let widest_word = ["alpha", "beta", "gamma", "delta"]
    .into_iter()
    .map(|word| {
      measure(
        Node::from_html(
          &format!(
            r#"<div style="display:flex; width:400px; align-items:flex-start"><div style="display:block; width:max-content; font-size:20px">{word}</div></div>"#
          ),
          FromHtmlOptions::default(),
        )
        .expect("parse"),
        create_test_viewport(),
      )
      .children[0]
        .width
    })
    .fold(0.0_f32, f32::max);

  assert_close(min_content, widest_word);
  assert!(
    min_content < max_content,
    "min-content {min_content} should be narrower than max-content {max_content}"
  );
  assert!(max_content <= 400.0);
  assert_close(fit_content, max_content);
  assert_close(stretch, 400.0);
}

/// `flex-basis: content` sizes the item from its content, ignoring `width`.
#[test]
fn test_measure_flex_basis_content_ignores_the_width() {
  let item = |basis: &str| {
    Node::from_html(
      &format!(
        r#"<div style="display:flex; width:400px"><div style="width:40px; flex-basis:{basis}; flex-grow:0; flex-shrink:0; font-size:20px">alpha beta</div></div>"#
      ),
      FromHtmlOptions::default(),
    )
    .expect("parse")
  };

  let from_width = measure(item("auto"), create_test_viewport()).children[0].width;
  let from_content = measure(item("content"), create_test_viewport()).children[0].width;

  assert_close(from_width, 40.0);
  assert!(
    from_content > from_width,
    "content basis {from_content} should exceed the width basis {from_width}"
  );
}

/// A text node carries its own inline content but has no children, so the
/// measure traversal used to walk past it without emitting a run.
#[test]
fn test_measure_reports_runs_for_a_bare_text_node() {
  let html = |body: &str| {
    Node::from_html(
      &format!(r#"<div style="width:320px; font-size:32px;">{body}</div>"#),
      FromHtmlOptions::default(),
    )
    .expect("parse")
  };
  let bare = measure(html("word"), create_test_viewport());
  let wrapped = measure(html("<span>word</span>"), create_test_viewport());

  let bare_runs = measured_text_runs(&bare);
  let wrapped_runs = measured_text_runs(&wrapped);
  assert_eq!(bare_runs.len(), wrapped_runs.len());
  assert_close(bare_runs[0].width, wrapped_runs[0].width);
  assert_close(bare_runs[0].height, wrapped_runs[0].height);
}

/// An inline-block sits on the baseline of its last line box. That baseline was
/// replayed against the border-box width, so it landed on whichever line the
/// content would have wrapped to had the padding not been there.
#[test]
fn test_measure_inline_block_baseline_follows_its_last_line() {
  let out = measure(
    Node::from_html(
      r#"<div style="font-size:24px">x <span style="display:inline-block; width:160px; padding:0 60px">aaa bbb ccc ddd</span> y</div>"#,
      FromHtmlOptions::default(),
    )
    .expect("parse"),
    create_test_viewport(),
  );

  let run = &measured_text_runs(&out)[0];
  assert!(
    run.y + run.height >= out.height - 2.0,
    "adjacent text at {} should sit on the last line of a {} tall box",
    run.y,
    out.height
  );
}

#[test]
fn test_measure_skips_a_hidden_text_node() {
  let out = measure(
    Node::from_html(
      r#"<div><div style="display:none">hidden</div><div>shown</div></div>"#,
      FromHtmlOptions::default(),
    )
    .expect("parse"),
    create_test_viewport(),
  );

  assert_eq!(run_texts(&out), ["shown"]);
}

/// Generated block content turns a text node into a box container, but paint
/// still draws the authored text, so measure has to report it too.
#[test]
fn test_measure_keeps_authored_text_beside_generated_block_content() {
  let out = takumi::measure(
    RenderOptions::builder()
      .viewport(create_test_viewport())
      .node(
        Node::from_html(r#"<div><p>word</p></div>"#, FromHtmlOptions::default()).expect("parse"),
      )
      .fonts(&CONTEXT)
      .images(TEST_IMAGES.clone())
      .stylesheet(std::sync::Arc::new(
        StyleSheet::parse_list([r#"p::after { content: "!"; display: block }"#]).expect("css"),
      ))
      .build(),
  )
  .unwrap();

  assert_eq!(run_texts(&out), ["word", "!"]);
}

#[test]
fn test_measure_text_fit_per_line_shrink_scales_run_geometry() {
  let base_style = Style::default()
    .with(StyleDeclaration::display(Display::Block))
    .with(StyleDeclaration::width(Px(320.0)))
    .with(StyleDeclaration::font_size(Px(34.0).into()))
    .with(StyleDeclaration::line_height(LineHeight::Unitless(1.0)))
    .with(StyleDeclaration::text_wrap_mode(TextWrapMode::NoWrap))
    .with(StyleDeclaration::white_space_collapse(
      WhiteSpaceCollapse::PreserveBreaks,
    ));
  let text =
    "This first line is intentionally wide\nThis second line also needs shrinking".to_string();

  let no_fit = measure(
    Node::text(text.clone()).with_style(base_style.clone()),
    create_test_viewport(),
  );
  let fit = measure(
    Node::text(text).with_style(
      base_style.with(StyleDeclaration::text_fit(
        TextFit::builder()
          .mode(TextFitMode::Shrink)
          .target(TextFitTarget::PerLineAll)
          .build(),
      )),
    ),
    create_test_viewport(),
  );

  let no_fit_runs = measured_text_runs(&no_fit);
  let fit_runs = measured_text_runs(&fit);
  assert_eq!(no_fit_runs.len(), 2);
  assert_eq!(fit_runs.len(), 2);
  assert!(fit_runs[0].width < no_fit_runs[0].width);
  assert!(fit_runs[0].height < no_fit_runs[0].height);
}

#[test]
fn test_measure_text_fit_per_line_skips_forced_break_lines() {
  let base_style = Style::default()
    .with(StyleDeclaration::display(Display::Flex))
    .with(StyleDeclaration::width(Px(320.0)))
    .with(StyleDeclaration::font_size(Px(34.0).into()))
    .with(StyleDeclaration::line_height(LineHeight::Unitless(1.0)))
    .with(StyleDeclaration::text_wrap_mode(TextWrapMode::NoWrap))
    .with(StyleDeclaration::white_space_collapse(
      WhiteSpaceCollapse::PreserveBreaks,
    ));
  let text = "Short\nA much longer line".to_string();

  let no_fit = measure(
    Node::text(text.clone()).with_style(base_style.clone()),
    create_test_viewport(),
  );
  let per_line = measure(
    Node::text(text.clone()).with_style(
      base_style.clone().with(StyleDeclaration::text_fit(
        TextFit::builder()
          .mode(TextFitMode::Grow)
          .target(TextFitTarget::PerLine)
          .limit(Some(1.8))
          .build(),
      )),
    ),
    create_test_viewport(),
  );
  let per_line_all = measure(
    Node::text(text).with_style(
      base_style.with(StyleDeclaration::text_fit(
        TextFit::builder()
          .mode(TextFitMode::Grow)
          .target(TextFitTarget::PerLineAll)
          .limit(Some(1.8))
          .build(),
      )),
    ),
    create_test_viewport(),
  );

  let no_fit_runs = measured_text_runs(&no_fit);
  let per_line_runs = measured_text_runs(&per_line);
  let per_line_all_runs = measured_text_runs(&per_line_all);

  assert_text_runs_same(per_line_runs, no_fit_runs);
  assert!(per_line_all_runs[0].width > no_fit_runs[0].width);
  assert!(per_line_all_runs[0].height > no_fit_runs[0].height);
}

fn grow_per_line_all_text_fit() -> TextFit {
  TextFit::builder()
    .mode(TextFitMode::Grow)
    .target(TextFitTarget::PerLineAll)
    .limit(Some(1.8))
    .build()
}

fn measure_text_fit_line_height(line_height: LineHeight) -> (MeasuredNode, MeasuredNode) {
  let base_style = Style::default()
    .with(StyleDeclaration::display(Display::Flex))
    .with(StyleDeclaration::width(Px(320.0)))
    .with(StyleDeclaration::font_size(Px(34.0).into()))
    .with(StyleDeclaration::line_height(line_height))
    .with(StyleDeclaration::text_wrap_mode(TextWrapMode::NoWrap))
    .with(StyleDeclaration::white_space_collapse(
      WhiteSpaceCollapse::PreserveBreaks,
    ));
  let text = "Short\nA much longer line".to_string();

  let no_fit = measure(
    Node::text(text.clone()).with_style(base_style.clone()),
    create_test_viewport(),
  );
  let fit = measure(
    Node::text(text)
      .with_style(base_style.with(StyleDeclaration::text_fit(grow_per_line_all_text_fit()))),
    create_test_viewport(),
  );

  (no_fit, fit)
}

#[test]
fn test_measure_text_fit_grow_scales_unitless_line_height() {
  let (no_fit, fit) = measure_text_fit_line_height(LineHeight::Unitless(4.0));

  let no_fit_runs = measured_text_runs(&no_fit);
  let fit_runs = measured_text_runs(&fit);
  assert_eq!(no_fit_runs.len(), 2);
  assert_eq!(fit_runs.len(), 2);
  assert!(fit_runs[0].width > no_fit_runs[0].width);
  assert!(fit_runs[0].height > no_fit_runs[0].height);
  assert!(fit.children[0].height > no_fit.children[0].height);
}

#[test]
fn test_measure_text_fit_grow_preserves_absolute_line_height() {
  let (no_fit, fit) = measure_text_fit_line_height(LineHeight::Length(Px(40.0)));

  let no_fit_runs = measured_text_runs(&no_fit);
  let fit_runs = measured_text_runs(&fit);
  assert_eq!(no_fit_runs.len(), 2);
  assert_eq!(fit_runs.len(), 2);
  assert!(fit_runs[0].width > no_fit_runs[0].width);
  assert!(fit_runs[0].height > no_fit_runs[0].height);
  assert_within(fit.children[0].height, no_fit.children[0].height, 0.05);
}

#[test]
fn test_measure_text_fit_grow_preserves_percentage_line_height() {
  let (no_fit, fit) = measure_text_fit_line_height(LineHeight::Length(Percentage(150.0)));

  let no_fit_runs = measured_text_runs(&no_fit);
  let fit_runs = measured_text_runs(&fit);
  assert_eq!(no_fit_runs.len(), 2);
  assert_eq!(fit_runs.len(), 2);
  assert!(fit_runs[0].width > no_fit_runs[0].width);
  assert!(fit_runs[0].height > no_fit_runs[0].height);
  assert_within(fit.children[0].height, no_fit.children[0].height, 0.05);
}

#[test]
fn test_measure_text_fit_center_alignment_keeps_scaled_text_centered() {
  let viewport = create_test_viewport();
  let text = "Takumi 1.2 now support the latest.".to_string();
  let base = Style::default()
    .with(StyleDeclaration::display(Display::Block))
    .with(StyleDeclaration::width(Percentage(100.0)))
    .with(StyleDeclaration::font_size(Px(48.0).into()))
    .with(StyleDeclaration::font_weight(FontWeight::from(700.0)))
    .with(StyleDeclaration::text_align(TextAlign::Center));
  let no_fit = measure(
    Node::container([Node::text(text.clone())]).with_style(base.clone()),
    viewport,
  );
  let measured = measure(
    Node::container([Node::text(text)]).with_style(
      base.with(StyleDeclaration::text_fit(
        TextFit::builder()
          .mode(TextFitMode::Grow)
          .target(TextFitTarget::PerLineAll)
          .build(),
      )),
    ),
    viewport,
  );
  let no_fit_runs = measured_text_runs(&no_fit);
  let runs = measured_text_runs(&measured);
  assert_eq!(no_fit_runs.len(), 1);
  assert_eq!(runs.len(), 1);
  assert!(runs[0].width > no_fit_runs[0].width);

  let run = &runs[0];
  assert_within(run.x, (1200.0 - run.width) * 0.5, 0.1);
}

#[test]
fn test_measure_text_fit_is_disabled_by_floats() {
  let base_style = Style::default()
    .with(StyleDeclaration::display(Display::Block))
    .with(StyleDeclaration::width(Px(240.0)))
    .with(StyleDeclaration::font_size(Px(20.0).into()))
    .with(StyleDeclaration::line_height(LineHeight::Unitless(1.2)));
  let fit_style = base_style.clone().with(StyleDeclaration::text_fit(
    TextFit::builder()
      .mode(TextFitMode::Shrink)
      .target(TextFitTarget::Consistent)
      .build(),
  ));
  let node = |style: Style| {
    Node::container([
      Node::image("assets/images/yeecord.png").with_style(
        Style::default()
          .with(StyleDeclaration::display(Display::Inline))
          .with(StyleDeclaration::float(Float::Left))
          .with(StyleDeclaration::width(Px(72.0)))
          .with(StyleDeclaration::height(Px(72.0))),
      ),
      Node::text(
        "Takumi should wrap this sentence around the floated image for the first few lines before returning to the full measure width once the float ends.".to_string(),
      )
      .with_style(Style::default().with(StyleDeclaration::display(Display::Inline))),
    ])
    .with_style(style)
  };

  let no_fit = measure(node(base_style), create_test_viewport());
  let fit = measure(node(fit_style), create_test_viewport());

  assert_measured_node_same(&fit, &no_fit);
}

#[test]
fn test_measure_text_fit_scales_text_around_inline_atomic_content() {
  let base_style = Style::default()
    .with(StyleDeclaration::display(Display::Block))
    .with(StyleDeclaration::width(Px(320.0)))
    .with(StyleDeclaration::font_size(Px(34.0).into()))
    .with(StyleDeclaration::line_height(LineHeight::Unitless(1.0)))
    .with(StyleDeclaration::text_wrap_mode(TextWrapMode::NoWrap));
  let fit_style = base_style.clone().with(StyleDeclaration::text_fit(
    TextFit::builder()
      .mode(TextFitMode::Grow)
      .target(TextFitTarget::Consistent)
      .limit(Some(1.8))
      .build(),
  ));
  let node = |style: Style| {
    Node::container([
      Node::text("Ship ".to_string())
        .with_style(Style::default().with(StyleDeclaration::display(Display::Inline))),
      Node::image(("assets/images/yeecord.png", 64.0, 64.0)).with_style(
        Style::default()
          .with(StyleDeclaration::display(Display::InlineBlock))
          .with(StyleDeclaration::width(Em(1.0)))
          .with(StyleDeclaration::height(Em(1.0))),
      ),
      Node::text(" now".to_string())
        .with_style(Style::default().with(StyleDeclaration::display(Display::Inline))),
    ])
    .with_style(style)
  };

  let no_fit = measure(node(base_style), create_test_viewport());
  let fit = measure(node(fit_style), create_test_viewport());

  let no_fit_runs = measured_text_runs(&no_fit);
  let fit_runs = measured_text_runs(&fit);

  assert_eq!(no_fit_runs.len(), 2);
  assert_eq!(fit_runs.len(), 2);
  assert!(fit_runs[0].width > no_fit_runs[0].width);
  assert!(fit_runs[1].width > no_fit_runs[1].width);
  assert!(fit.height > no_fit.height);

  assert_eq!(no_fit.children.len(), 1);
  assert_eq!(fit.children.len(), 1);
  assert_within(fit.children[0].width, no_fit.children[0].width, 0.05);
  assert_within(fit.children[0].height, no_fit.children[0].height, 0.05);
  assert_within(no_fit.children[0].transform[4], no_fit_runs[0].width, 0.1);
  assert_within(fit.children[0].transform[4], fit_runs[0].width, 0.1);
  assert_within(
    fit_runs[1].x,
    fit.children[0].transform[4] + fit.children[0].width,
    0.1,
  );
}

#[test]
fn test_measure_text_fit_applies_with_spacing_adjustments() {
  let base_style = Style::default()
    .with(StyleDeclaration::display(Display::Flex))
    .with(StyleDeclaration::width(Px(320.0)))
    .with(StyleDeclaration::font_size(Px(34.0).into()))
    .with(StyleDeclaration::line_height(LineHeight::Unitless(1.0)))
    .with(StyleDeclaration::text_wrap_mode(TextWrapMode::NoWrap))
    .with(StyleDeclaration::white_space_collapse(
      WhiteSpaceCollapse::PreserveBreaks,
    ));
  let cases = [
    base_style
      .clone()
      .with(StyleDeclaration::letter_spacing(Px(2.0))),
    base_style.with(StyleDeclaration::word_spacing(Px(10.0))),
  ];
  let text = "Short\nA much longer line".to_string();

  for style in cases {
    let no_fit = measure(
      Node::text(text.clone()).with_style(style.clone()),
      create_test_viewport(),
    );
    let fit = measure(
      Node::text(text.clone()).with_style(
        style.with(StyleDeclaration::text_fit(
          TextFit::builder()
            .mode(TextFitMode::Grow)
            .target(TextFitTarget::PerLineAll)
            .limit(Some(1.8))
            .build(),
        )),
      ),
      create_test_viewport(),
    );

    let no_fit_runs = measured_text_runs(&no_fit);
    let fit_runs = measured_text_runs(&fit);

    assert!(fit_runs[0].width > no_fit_runs[0].width);
  }
}

#[test]
fn test_measure_text_fit_shrink_applies_with_letter_spacing() {
  let base_style = Style::default()
    .with(StyleDeclaration::display(Display::Block))
    .with(StyleDeclaration::width(Px(320.0)))
    .with(StyleDeclaration::font_size(Px(34.0).into()))
    .with(StyleDeclaration::line_height(LineHeight::Unitless(1.0)))
    .with(StyleDeclaration::text_wrap_mode(TextWrapMode::NoWrap))
    .with(StyleDeclaration::letter_spacing(Px(4.0)));
  let text = "This headline is intentionally much too wide".to_string();

  let no_fit = measure(
    Node::text(text.clone()).with_style(base_style.clone()),
    create_test_viewport(),
  );
  let fit = measure(
    Node::text(text).with_style(
      base_style.with(StyleDeclaration::text_fit(
        TextFit::builder()
          .mode(TextFitMode::Shrink)
          .target(TextFitTarget::Consistent)
          .limit(Some(0.1))
          .build(),
      )),
    ),
    create_test_viewport(),
  );

  let no_fit_runs = measured_text_runs(&no_fit);
  let fit_runs = measured_text_runs(&fit);

  assert!(no_fit_runs[0].width > 320.0);
  assert!(fit_runs[0].width < no_fit_runs[0].width);
  assert!(fit_runs[0].width <= 320.5);
}

#[test]
fn test_measure_left_float_offsets_text_runs_until_float_bottom() {
  let node = Node::container([
    Node::image("assets/images/yeecord.png").with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Inline))
        .with(StyleDeclaration::float(Float::Left))
        .with(StyleDeclaration::width(Px(72.0)))
        .with(StyleDeclaration::height(Px(72.0))),
    ),
    Node::text(
      "Takumi should wrap this sentence around the floated image for the first few lines before returning to the full measure width once the float ends.".to_string(),
    )
    .with_style(Style::default().with(StyleDeclaration::display(Display::Inline))),
  ])
  .with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Block))
      .with(StyleDeclaration::width(Px(240.0)))
      .with(StyleDeclaration::font_size(Px(20.0).into()))
      .with(StyleDeclaration::line_height(LineHeight::Unitless(1.2))),
  );

  let result = measure(node, create_test_viewport());
  let float_box = result
    .children
    .iter()
    .find(|child| (child.width - 72.0).abs() <= 0.01 && (child.height - 72.0).abs() <= 0.01)
    .expect("expected floated inline box to be measured");

  assert_close(float_box.transform[4], 0.0);
  assert_close(float_box.transform[5], 0.0);

  let mut saw_wrapped_line = false;
  let mut saw_full_width_line_below_float = false;
  for run in &result.runs {
    if run.x >= 70.0 {
      saw_wrapped_line = true;
    }

    if run.y >= 72.0 && run.x <= 1.0 {
      saw_full_width_line_below_float = true;
    }
  }

  assert!(
    saw_wrapped_line,
    "expected at least one line to start after the float"
  );
  assert!(
    saw_full_width_line_below_float,
    "expected text to return to the full line width below the float"
  );
}

#[test]
fn test_measure_floated_inline_block_container_is_not_dropped() {
  let node = Node::container([
    Node::container([Node::text("Card".to_string()).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Block))
        .with(StyleDeclaration::font_size(Px(18.0).into())),
    )])
    .with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::InlineBlock))
        .with(StyleDeclaration::float(Float::Left))
        .with(StyleDeclaration::width(Px(96.0)))
        .with(StyleDeclaration::height(Px(56.0))),
    ),
    Node::text(
      "Floated inline-block containers should remain in the inline formatting context instead of disappearing after blockification.".to_string(),
    )
    .with_style(Style::default().with(StyleDeclaration::display(Display::Inline))),
  ])
  .with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Block))
      .with(StyleDeclaration::width(Px(260.0)))
      .with(StyleDeclaration::font_size(Px(20.0).into()))
      .with(StyleDeclaration::line_height(LineHeight::Unitless(1.2))),
  );

  let result = measure(node, create_test_viewport());
  let float_box = result
    .children
    .iter()
    .find(|child| (child.width - 96.0).abs() <= 0.01 && (child.height - 56.0).abs() <= 0.01)
    .expect("expected floated inline-block container to be measured");

  assert_close(float_box.transform[4], 0.0);
  assert_close(float_box.transform[5], 0.0);
  assert!(
    result.runs.iter().any(|run| run.x >= 95.0),
    "expected text runs to wrap around the floated inline-block container"
  );
}

#[test]
fn test_measure_clear_left_moves_following_float_below_previous_left_float() {
  let node = Node::container([
    Node::container([]).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::InlineBlock))
        .with(StyleDeclaration::float(Float::Left))
        .with(StyleDeclaration::width(Px(72.0)))
        .with(StyleDeclaration::height(Px(72.0))),
    ),
    Node::container([]).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::InlineBlock))
        .with(StyleDeclaration::float(Float::Left))
        .with(StyleDeclaration::clear(Clear::Left))
        .with(StyleDeclaration::width(Px(48.0)))
        .with(StyleDeclaration::height(Px(48.0))),
    ),
    Node::text(
      "A cleared float should begin below the previous left float instead of sitting beside it."
        .to_string(),
    )
    .with_style(Style::default().with(StyleDeclaration::display(Display::Inline))),
  ])
  .with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Block))
      .with(StyleDeclaration::width(Px(240.0)))
      .with(StyleDeclaration::font_size(Px(20.0).into()))
      .with(StyleDeclaration::line_height(LineHeight::Unitless(1.2))),
  );

  let result = measure(node, create_test_viewport());
  let first_float = result
    .children
    .iter()
    .find(|child| (child.width - 72.0).abs() <= 0.01 && (child.height - 72.0).abs() <= 0.01)
    .expect("expected first floated box to be measured");
  let cleared_float = result
    .children
    .iter()
    .find(|child| (child.width - 48.0).abs() <= 0.01 && (child.height - 48.0).abs() <= 0.01)
    .expect("expected cleared floated box to be measured");

  assert_close(first_float.transform[4], 0.0);
  assert_close(first_float.transform[5], 0.0);
  assert_close(cleared_float.transform[4], 0.0);
  assert!(
    cleared_float.transform[5] >= 72.0,
    "expected cleared float to start below the first left float"
  );
}

#[test]
fn test_measure_float_too_wide_for_the_line_goes_below_it() {
  let node = Node::container([
    Node::container([])
      .with_style(
        Style::default()
          .with(StyleDeclaration::display(Display::InlineBlock))
          .with(StyleDeclaration::float(Float::Left))
          .with(StyleDeclaration::width(Px(80.0)))
          .with(StyleDeclaration::height(Px(40.0))),
      ),
    Node::container([])
      .with_style(
        Style::default()
          .with(StyleDeclaration::display(Display::InlineBlock))
          .with(StyleDeclaration::width(Px(100.0)))
          .with(StyleDeclaration::height(Px(20.0))),
      ),
    Node::container([])
      .with_style(
        Style::default()
          .with(StyleDeclaration::display(Display::InlineBlock))
          .with(StyleDeclaration::float(Float::Left))
          .with(StyleDeclaration::width(Px(120.0)))
          .with(StyleDeclaration::height(Px(40.0))),
      ),
    Node::text(
      "Text after the second float should move below it when the current line box height intersects that float."
        .to_string(),
    )
    .with_style(Style::default().with(StyleDeclaration::display(Display::Inline))),
  ])
  .with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Block))
      .with(StyleDeclaration::width(Px(180.0)))
      .with(StyleDeclaration::font_size(Px(20.0).into()))
      .with(StyleDeclaration::line_height(LineHeight::Unitless(3.0))),
  );

  let result = measure(node, create_test_viewport());
  let second_float = result
    .children
    .iter()
    .find(|child| (child.width - 120.0).abs() <= 0.01 && (child.height - 40.0).abs() <= 0.01)
    .expect("expected second floated box to be measured");
  let first_run = result
    .runs
    .first()
    .expect("expected text after the floats to be measured");

  // Blink's `ShouldPushFloatAfterLine` places a float too wide for the rest of the line below it.
  assert_close(second_float.transform[4], 0.0);
  assert_close(second_float.transform[5], 60.0);
  assert_close(first_run.x, 120.0);
  assert!(first_run.y >= 60.0, "text after the float starts beside it");
}

#[test]
fn test_measure_text_indent_first_line_only() {
  let node = Node::text("alpha\nbeta".to_string()).with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::width(Px(300.0)))
      .with(StyleDeclaration::font_size(Px(20.0).into()))
      .with(StyleDeclaration::white_space_collapse(
        WhiteSpaceCollapse::PreserveBreaks,
      ))
      .with(StyleDeclaration::text_indent(TextIndent::new(Px(24.0)))),
  );

  let result = measure(node, create_test_viewport());
  let runs = measured_text_runs(&result);

  assert_eq!(runs.len(), 2);
  assert_close(runs[0].x, 24.0);
  assert_close(runs[1].x, 0.0);
}

#[test]
fn test_measure_text_indent_each_line() {
  let node = Node::text("alpha\nbeta\ngamma".to_string()).with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::width(Px(300.0)))
      .with(StyleDeclaration::font_size(Px(20.0).into()))
      .with(StyleDeclaration::white_space_collapse(
        WhiteSpaceCollapse::PreserveBreaks,
      ))
      .with(StyleDeclaration::text_indent(
        TextIndent::new(Px(24.0)).with_each_line(true),
      )),
  );

  let result = measure(node, create_test_viewport());
  let runs = measured_text_runs(&result);

  assert_eq!(runs.len(), 3);
  assert_close(runs[0].x, 24.0);
  assert_close(runs[1].x, 24.0);
  assert_close(runs[2].x, 24.0);
}

#[test]
fn test_measure_inline_layout_preserves_text_span_boundaries() {
  let node: Node = Node::container([
    Node::text("STEAM ".to_string()).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::display(Display::Inline)),
    ),
    Node::text("education can".to_string()).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::display(Display::Inline))
        .with(StyleDeclaration::outline_width(Px(2.0).into()))
        .with(StyleDeclaration::outline_style(BorderStyle::Solid))
        .with(StyleDeclaration::outline_color(ColorInput::from(Color([
          255, 0, 0, 255,
        ])))),
    ),
    Node::text(" for everyone.".to_string()).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::display(Display::Inline)),
    ),
  ])
  .with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::width(Px(600.0)))
      .with(StyleDeclaration::height(Px(120.0)))
      .with(StyleDeclaration::font_size(Px(20.0).into()))
      .with(StyleDeclaration::display(Display::Block)),
  );

  let result = measure(node, create_test_viewport());

  assert_eq!(
    result
      .runs
      .iter()
      .map(|run| run.text.as_str())
      .collect::<Vec<_>>(),
    vec!["STEAM ", "education can", " for everyone."]
  );
}

#[test]
fn test_measure_inline_layout_preserves_space_only_spans() {
  let node: Node = Node::container([
    Node::text("A".to_string()).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::display(Display::Inline)),
    ),
    Node::text(" ".to_string()).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::display(Display::Inline)),
    ),
    Node::text("B".to_string()).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::display(Display::Inline)),
    ),
  ])
  .with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::width(Px(600.0)))
      .with(StyleDeclaration::height(Px(120.0)))
      .with(StyleDeclaration::font_size(Px(20.0).into()))
      .with(StyleDeclaration::display(Display::Block)),
  );

  let result = measure(node, create_test_viewport());

  assert_eq!(
    result
      .runs
      .iter()
      .map(|run| run.text.as_str())
      .collect::<Vec<_>>(),
    vec!["A", " ", "B"]
  );
}

#[test]
fn test_measure_inline_atomic_containers_fixture() {
  let atomic = |display, bg_color: Color, border_color: Color, label: &str| -> Node {
    Node::container([Node::text(label.to_string())]).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::display(display))
        .padding(Sides::from(Px(8.0)))
        .with(StyleDeclaration::background_color(ColorInput::from(
          bg_color,
        )))
        .border_width(Sides::from(LineWidth::from(Px(5.0))))
        .border_style(Sides([BorderStyle::Solid; 4]))
        .border_color(Sides::from(ColorInput::from(border_color))),
    )
  };

  let node = Node::container([Node::container([
    Node::text("before ".to_string())
      .with_style(Style::default().with(StyleDeclaration::display(Display::Inline))),
    atomic(
      Display::InlineBlock,
      Color([255, 0, 0, 100]),
      Color([180, 20, 20, 255]),
      "inline-block",
    ),
    Node::text(" mid ".to_string())
      .with_style(Style::default().with(StyleDeclaration::display(Display::Inline))),
    atomic(
      Display::InlineFlex,
      Color([0, 255, 0, 100]),
      Color([20, 140, 20, 255]),
      "inline-flex",
    ),
    Node::text(" end ".to_string())
      .with_style(Style::default().with(StyleDeclaration::display(Display::Inline))),
    atomic(
      Display::InlineGrid,
      Color([0, 0, 255, 100]),
      Color([20, 20, 180, 255]),
      "inline-grid",
    ),
  ])
  .with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::display(Display::Block))
      .with(StyleDeclaration::font_size(Px(24.0).into()))
      .border_width(Sides::from(LineWidth::from(Px(6.0))))
      .border_style(Sides([BorderStyle::Solid; 4]))
      .border_color(Sides::from(ColorInput::from(Color([40, 40, 40, 255])))),
  )])
  .with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::width(Percentage(100.0)))
      .with(StyleDeclaration::height(Percentage(100.0)))
      .with(StyleDeclaration::align_items(AlignItems::Center))
      .with(StyleDeclaration::justify_content(JustifyContent::Center))
      .with(StyleDeclaration::background_color(ColorInput::from(
        Color::white(),
      )))
      .white_space(WhiteSpace::pre()),
  );

  let result = measure(node, create_test_viewport());
  assert_eq!(result.children.len(), 1);

  let inline_container = &result.children[0];
  assert_eq!(inline_container.height, 69.0);
  assert_eq!(inline_container.children.len(), 3);

  // The container draws a 6px border, and an inline box sits inside it.
  for child in &inline_container.children {
    assert_eq!(child.transform[5], inline_container.transform[5] + 6.0);
    assert_eq!(child.height, 57.0);
  }

  let runs = &inline_container.runs;
  assert_eq!(runs.len(), 3);
  assert_close(runs[0].y, 12.88);
  assert_close(runs[1].y, 12.88);
  assert_close(runs[2].y, 12.88);
}

#[test]
fn test_measure_auto_sized_replaced_element_keeps_its_natural_size() {
  let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAMgAAACWCAYAAACb3McZAAAAHUlEQVR42u3BAQ0AAADCoPdPbQ8HFAAAAAAAAAB4DSMgAAGIL7gAAAAAAElFTkSuQmCC";

  // css 2.1 10.3.2 gives a replaced element with no `width` or `height` its natural size,
  // which Chrome measures as 200x150 here.
  let html = format!(
    r#"<div style="display:block;width:600px"><img style="display:inline" src="{png}"></div>"#
  );
  let node = Node::from_html(&html, FromHtmlOptions::default()).expect("parse");
  let measured = measure(node, create_test_viewport());
  let image = &measured.children[0];

  assert_close(image.width, 200.0);
  assert_close(image.height, 150.0);
}

#[test]
fn test_measure_auto_sized_replaced_element_without_a_natural_size_fills_its_container() {
  let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 150"><rect width="200" height="150" fill="#000"/></svg>"##;

  // A `viewBox` states a ratio and no size, so no natural size answers. css 2.1 10.3.2
  // leaves that case open and Blink fills the offered width; Chrome measures 600x450.
  for display in [Display::Inline, Display::Block] {
    let node: Node = Node::container([Node::image(svg)
      .with_tag_name("svg")
      .with_style(Style::default().with(StyleDeclaration::display(display)))])
    .with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Block))
        .with(StyleDeclaration::width(Px(600.0))),
    );

    let measured = measure(node, create_test_viewport());
    let image = &measured.children[0];

    assert_close(image.width, 600.0);
    assert_close(image.height, 450.0);
  }
}

#[test]
fn test_measure_text_node_centers_glyphs_with_explicit_line_height() {
  let node = Node::text("Line height 40px".to_string()).with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::font_size(Px(24.0).into()))
      .with(StyleDeclaration::line_height(LineHeight::Length(Px(40.0)))),
  );

  let result = measure(node, create_test_viewport());
  assert_eq!(result.children.len(), 1);

  let anonymous_item = &result.children[0];
  assert_eq!(anonymous_item.height, 40.0);
  assert_eq!(anonymous_item.runs.len(), 1);

  let run = &anonymous_item.runs[0];
  let leading_top = run.y;
  let leading_bottom = anonymous_item.height - (run.y + run.height);
  assert!(leading_bottom >= leading_top);
  assert!(
    (leading_bottom - leading_top).abs() <= 1.25,
    "expected browser-style half-leading split, top={leading_top}, bottom={leading_bottom}"
  );
}

#[test]
fn test_measure_text_node_respects_compact_line_height() {
  let node = Node::text("Compact line height".to_string()).with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::font_size(Px(24.0).into()))
      .with(StyleDeclaration::line_height(LineHeight::Unitless(0.5))),
  );

  let result = measure(node, create_test_viewport());
  assert_eq!(result.children.len(), 1);

  let anonymous_item = &result.children[0];
  assert_eq!(anonymous_item.height, 12.0);
  assert_eq!(anonymous_item.runs.len(), 1);

  let run = &anonymous_item.runs[0];
  assert!(
    run.y < 0.0,
    "expected glyphs to overflow above the compact line box"
  );
}

#[test]
fn test_measure_inline_layout_keeps_compact_text_line_height_with_small_inline_box() {
  let children: Vec<Node> = vec![
    Node::text("Compact".to_string())
      .with_style(Style::default().with(StyleDeclaration::display(Display::Inline))),
    Node::image("assets/images/yeecord.png").with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Inline))
        .with(StyleDeclaration::width(Px(8.0)))
        .with(StyleDeclaration::height(Px(8.0))),
    ),
    Node::text("line".to_string())
      .with_style(Style::default().with(StyleDeclaration::display(Display::Inline))),
  ];

  let node: Node = Node::container(children).with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Block))
      .with(StyleDeclaration::width(Px(400.0)))
      .with(StyleDeclaration::font_size(Px(24.0).into()))
      .with(StyleDeclaration::line_height(LineHeight::Unitless(0.5))),
  );

  let result = measure(node, create_test_viewport());
  assert_eq!(result.height, 14.0);
  assert_eq!(result.children.len(), 1);

  let inline_box = &result.children[0];
  assert_eq!(inline_box.width, 8.0);
  assert_eq!(inline_box.height, 8.0);
}

#[test]
fn test_measure_inline_image_uses_replaced_baseline_fallback() {
  let node: Node = Node::container([
    Node::text("Hello ".to_string())
      .with_style(Style::default().with(StyleDeclaration::display(Display::Inline))),
    Node::image("assets/images/yeecord.png").with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Inline))
        .with(StyleDeclaration::box_sizing(BoxSizing::ContentBox))
        .with(StyleDeclaration::width(Px(20.0)))
        .with(StyleDeclaration::height(Px(20.0)))
        .padding(Sides::from(Px(4.0)))
        .border_width(Sides::from(LineWidth::from(Px(2.0))))
        .border_style(Sides([BorderStyle::Solid; 4])),
    ),
    Node::text("world".to_string())
      .with_style(Style::default().with(StyleDeclaration::display(Display::Inline))),
  ])
  .with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Block))
      .with(StyleDeclaration::font_size(Px(20.0).into()))
      .with(StyleDeclaration::line_height(LineHeight::Unitless(1.0))),
  );

  let result = measure(node, create_test_viewport());
  assert_eq!(result.children.len(), 1);

  let inline_image = &result.children[0];
  assert_eq!(inline_image.width, 32.0);
  assert_eq!(inline_image.height, 32.0);
  assert_within(inline_image.transform[5], 0.0, 0.1);

  assert_eq!(result.runs.len(), 2);
  assert_within(result.runs[0].y, 11.9, 1.0);
  assert_within(result.runs[1].y, 11.9, 1.0);
}

#[test]
fn test_measure_inline_image_respects_box_sizing_with_border() {
  let image_style = |box_sizing| {
    Style::default()
      .with(StyleDeclaration::display(Display::Inline))
      .with(StyleDeclaration::box_sizing(box_sizing))
      .with(StyleDeclaration::width(Px(20.0)))
      .with(StyleDeclaration::height(Px(20.0)))
      .border_width(Sides::from(LineWidth::from(Px(2.0))))
      .border_style(Sides([BorderStyle::Solid; 4]))
  };

  let build = |box_sizing| {
    Node::container([Node::image("assets/images/yeecord.png").with_style(image_style(box_sizing))])
      .with_style(Style::default().with(StyleDeclaration::display(Display::Block)))
  };

  let content_box = measure(build(BoxSizing::ContentBox), create_test_viewport());
  let border_box = measure(build(BoxSizing::BorderBox), create_test_viewport());

  assert_eq!(content_box.children.len(), 1);
  assert_eq!(border_box.children.len(), 1);

  let content_inline_image = &content_box.children[0];
  let border_inline_image = &border_box.children[0];

  assert_eq!(content_inline_image.width, 24.0);
  assert_eq!(content_inline_image.height, 24.0);
  assert_eq!(border_inline_image.width, 20.0);
  assert_eq!(border_inline_image.height, 20.0);
}

#[test]
fn test_measure_inline_image_border_box_single_axis_preserves_aspect_ratio() {
  let node: Node = Node::container([Node::image("assets/images/yeecord.png").with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Inline))
      .with(StyleDeclaration::box_sizing(BoxSizing::BorderBox))
      .with(StyleDeclaration::width(Px(48.0)))
      .padding_inline(SpacePair::from_single(Px(4.0))),
  )])
  .with_style(Style::default().with(StyleDeclaration::display(Display::Block)));

  let result = measure(node, create_test_viewport());
  assert_eq!(result.children.len(), 1);

  let inline_image = &result.children[0];
  assert_eq!(inline_image.width, 48.0);
  assert_eq!(inline_image.height, 40.0);
}

#[test]
fn test_measure_text_node_keeps_first_line_when_height_is_smaller_than_line_height() {
  let node = Node::text("Visible text".to_string()).with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::width(Px(200.0)))
      .with(StyleDeclaration::height(Px(10.0)))
      .with(StyleDeclaration::font_size(Px(16.0).into()))
      .with(StyleDeclaration::line_height(Px(30.0).into())),
  );

  let result = measure(node, create_test_viewport());
  let runs = measured_text_runs(&result);

  assert_eq!(runs.len(), 1);
  assert_eq!(runs[0].text, "Visible text");
}

#[test]
fn test_measure_text_node_rem_font_size_matches_px_when_dpr_is_below_one() {
  let viewport = create_measure_viewport_with_dpr(0.75);
  let text = "Rem font size still applies".to_string();

  let rem_result = measure(
    Node::text(text.clone()).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::width(Px(400.0)))
        .with(StyleDeclaration::font_size(Rem(1.0).into())),
    ),
    viewport,
  );

  let px_result = measure(
    Node::text(text).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::width(Px(400.0)))
        .with(StyleDeclaration::font_size(Px(16.0).into())),
    ),
    viewport,
  );

  assert_eq!(rem_result.children.len(), 1);
  assert_eq!(px_result.children.len(), 1);

  let rem_text = &rem_result.children[0];
  let px_text = &px_result.children[0];

  assert_close(rem_result.height, px_result.height);
  assert_close(rem_text.width, px_text.width);
  assert_close(rem_text.height, px_text.height);
  assert_close(rem_text.runs[0].width, px_text.runs[0].width);
  assert_close(rem_text.runs[0].height, px_text.runs[0].height);
}

#[test]
fn test_measure_tab_size() {
  // Widths Chromium 158 gives the same markup.
  for (tab_size, expected_width) in [
    ("0", 24.0),
    ("0.5", 36.0),
    ("2.5", 84.0),
    ("3", 96.0),
    ("100000", 32792.0),
    ("40px", 64.0),
    ("10px", 44.0),
    ("11px", 46.0),
    ("12px", 36.0),
    ("2em", 104.0),
    ("calc(20px + 1em)", 84.0),
    ("0px", 24.0),
  ] {
    let node = Node::from_html(
      &format!(
        "<div style='display: flex'><span style='white-space: pre; font-family: Geist Mono; font-size: 40px; tab-size: {tab_size}'>&#9;X</span></div>"
      ),
      FromHtmlOptions::default(),
    )
    .unwrap();
    let result = measure(node, create_test_viewport());
    assert_close(result.children[0].width, expected_width);
  }
}

#[test]
fn test_measure_lh_resolves_against_explicit_line_height() {
  let viewport = create_test_viewport();

  let result = measure(
    Node::container([Node::container([]).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::width(Px(40.0)))
        .with(StyleDeclaration::height(Lh(1.0))),
    )])
    .with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::line_height(LineHeight::Length(Px(60.0)))),
    ),
    viewport,
  );

  assert_eq!(result.children.len(), 1);
  assert_close(result.children[0].height, 60.0);
}

#[test]
fn test_measure_rlh_resolves_against_the_document_root_line_height() {
  fn measure_inner_height(root: Node) -> f32 {
    let result = measure(root, create_test_viewport());

    assert_eq!(result.children.len(), 1);
    result.children[0].height
  }

  fn tree() -> Node {
    Node::container([Node::container([]).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::width(Px(40.0)))
        .with(StyleDeclaration::height(Rlh(1.0)))
        .with(StyleDeclaration::line_height(LineHeight::Length(Px(20.0)))),
    )])
    .with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::line_height(LineHeight::Length(Px(48.0)))),
    )
  }

  assert_close(measure_inner_height(tree()), 16.0);
  assert_close(measure_inner_height(tree().with_tag_name("html")), 48.0);
}

#[test]
fn test_measure_rem_resolves_against_the_document_root_font_size() {
  // CSS Values 4 §6.1: `rem` is the computed `font-size` of the root element.
  // A tree built in code is content rather than a document, so `rem` follows the
  // viewport; a tree parsed from a document is rooted at a real `<html>`.
  fn measure_inner_width(root: Node) -> f32 {
    let result = measure(root, create_test_viewport());

    assert_eq!(result.children.len(), 1);
    result.children[0].width
  }

  fn tree() -> Node {
    Node::container([Node::container([]).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::width(Rem(1.0)))
        .with(StyleDeclaration::height(Rem(1.0))),
    )])
    .with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::font_size(Px(22.0).into())),
    )
  }

  assert_close(measure_inner_width(tree()), 16.0);
  assert_close(measure_inner_width(tree().with_tag_name("html")), 22.0);
}

#[test]
fn test_measure_nested_em_font_size_inherits_correctly_from_rem_when_dpr_is_below_one() {
  let viewport = create_measure_viewport_with_dpr(0.75);

  let rem_parent_result = measure(
    Node::container([Node::text("Nested em".to_string()).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::font_size(Em(2.0).into())),
    )])
    .with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::width(Px(400.0)))
        .with(StyleDeclaration::font_size(Rem(1.0).into())),
    ),
    viewport,
  );

  let px_parent_result = measure(
    Node::container([Node::text("Nested em".to_string()).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::font_size(Em(2.0).into())),
    )])
    .with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::width(Px(400.0)))
        .with(StyleDeclaration::font_size(Px(16.0).into())),
    ),
    viewport,
  );

  assert_eq!(rem_parent_result.children.len(), 1);
  assert_eq!(px_parent_result.children.len(), 1);

  let rem_text = &rem_parent_result.children[0].children[0];
  let px_text = &px_parent_result.children[0].children[0];

  assert_close(
    rem_parent_result.children[0].height,
    px_parent_result.children[0].height,
  );
  assert_close(rem_text.width, px_text.width);
  assert_close(rem_text.height, px_text.height);
  assert_close(rem_text.runs[0].width, px_text.runs[0].width);
  assert_close(rem_text.runs[0].height, px_text.runs[0].height);
}

#[test]
fn test_measure_svg_attr_size_in_absolute_flex_container() {
  let svg = r##"<svg width="100" height="100" viewBox="0 0 40 40" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M20 0L24.4903 15.5097L40 20L24.4903 24.4903L20 40L15.5097 24.4903L0 20L15.5097 15.5097L20 0Z" fill="#E0FF25"/></svg>"##;

  let node: Node = Node::container([Node::container([Node::image(svg).with_tag_name("svg")])
    .with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::position(Position::Absolute))
        .inset(Sides([Auto, Px(40.0), Px(40.0), Auto]))
        .with(StyleDeclaration::display(Display::Flex)),
    )])
  .with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::width(Percentage(100.0)))
      .with(StyleDeclaration::height(Percentage(100.0))),
  );

  let result = measure(node, create_test_viewport());

  assert_eq!(result.children.len(), 1);

  let absolute_container = &result.children[0];
  assert_eq!(absolute_container.width, 100.0);
  assert_eq!(absolute_container.height, 100.0);
  assert_eq!(
    absolute_container.transform,
    [1.0, 0.0, 0.0, 1.0, 1060.0, 490.0]
  );
  assert_eq!(absolute_container.children.len(), 1);

  let svg_child = &absolute_container.children[0];
  assert_eq!(svg_child.width, 100.0);
  assert_eq!(svg_child.height, 100.0);
  assert_eq!(svg_child.transform, [1.0, 0.0, 0.0, 1.0, 1060.0, 490.0]);
}

#[test]
fn test_measure_svg_attr_size_in_absolute_flex_container_with_parent_padding() {
  let svg = r##"<svg width="150" height="46" viewBox="0 0 90 28" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M0 0L10 10" fill="#FFFFFF"/></svg>"##;

  let node: Node = Node::container([Node::container([
    Node::image((svg, 150.0, 46.0)).with_tag_name("svg")
  ])
  .with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::position(Position::Absolute))
      .inset(Sides([Auto, Px(60.0), Px(60.0), Auto]))
      .with(StyleDeclaration::display(Display::Flex)),
  )])
  .with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::width(Percentage(100.0)))
      .with(StyleDeclaration::height(Percentage(100.0)))
      .with(StyleDeclaration::position(Position::Relative))
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::flex_direction(FlexDirection::Column))
      .with(StyleDeclaration::justify_content(JustifyContent::Center))
      .padding(Sides::from(Px(60.0))),
  );

  let result = measure(node, create_test_viewport());

  assert_eq!(result.children.len(), 1);

  let absolute_container = &result.children[0];
  assert_eq!(absolute_container.width, 150.0);
  assert_eq!(absolute_container.height, 46.0);
  assert_eq!(
    absolute_container.transform,
    [1.0, 0.0, 0.0, 1.0, 990.0, 524.0]
  );
  assert_eq!(absolute_container.children.len(), 1);

  let svg_child = &absolute_container.children[0];
  assert_eq!(svg_child.width, 150.0);
  assert_eq!(svg_child.height, 46.0);
  assert_eq!(svg_child.transform, [1.0, 0.0, 0.0, 1.0, 990.0, 524.0]);
}

#[test]
fn test_measure_svg_with_width_only_preserves_intrinsic_ratio() {
  let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128"><circle cx="64" cy="64" r="64" fill="#ffffff"/></svg>"##;

  let node: Node = Node::container([Node::image(svg).with_tag_name("svg").with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::width(Px(96.0))),
  )])
  .with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::width(Percentage(100.0)))
      .with(StyleDeclaration::height(Percentage(100.0)))
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::flex_direction(FlexDirection::Column)),
  );

  let result = measure(node, create_test_viewport());

  assert_eq!(result.children.len(), 1);
  let image = &result.children[0];
  assert_eq!(image.width, 96.0);
  assert_eq!(image.height, 96.0);
}

#[test]
fn test_measure_img_svg_attribute_sizing_cases() {
  let cases = [
    (
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="180" viewBox="0 0 240 180"><rect width="240" height="180" fill="#000"/></svg>"##,
      Some(60.0),
      Some(60.0),
      60.0,
      60.0,
    ),
    (
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="180" viewBox="0 0 240 180"><rect width="240" height="180" fill="#000"/></svg>"##,
      Some(60.0),
      None,
      60.0,
      45.0,
    ),
    (
      r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 240 180"><rect width="240" height="180" fill="#000"/></svg>"##,
      Some(60.0),
      None,
      60.0,
      45.0,
    ),
    (
      r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 240 180"><rect width="240" height="180" fill="#000"/></svg>"##,
      Some(60.0),
      Some(60.0),
      60.0,
      60.0,
    ),
  ];

  for (case_index, (svg, width, height, expected_width, expected_height)) in
    cases.into_iter().enumerate()
  {
    let image = Node::image((svg, width, height))
      .with_tag_name("img")
      .with_preset(
        Style::default()
          .with(StyleDeclaration::display(Display::Flex))
          .with(StyleDeclaration::display(Display::Inline)),
      );

    let node: Node = Node::container([image]).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::width(Percentage(100.0)))
        .with(StyleDeclaration::height(Percentage(100.0)))
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::flex_direction(FlexDirection::Column)),
    );

    let result = measure(node, create_test_viewport());

    assert_eq!(result.children.len(), 1);
    let image = &result.children[0];
    assert_eq!(image.width, expected_width, "case {} width", case_index);
    assert_eq!(image.height, expected_height, "case {} height", case_index);
  }
}

// https://github.com/kane50613/takumi/issues/695
#[test]
fn test_grid_container_drops_whitespace_only_text_children() {
  let row = || {
    Node::container([Node::text("row".to_string())
      .with_style(Style::default().with(StyleDeclaration::display(Display::Inline)))])
  };
  let grid_style = || {
    Style::default()
      .with(StyleDeclaration::display(Display::Grid))
      .with(StyleDeclaration::width(Px(200.0)))
  };

  let with_whitespace =
    Node::container([row(), Node::text("\n  \t".to_string()), row()]).with_style(grid_style());

  let without_whitespace = Node::container([row(), row()]).with_style(grid_style());

  let with_result = measure(with_whitespace, create_test_viewport());
  let without_result = measure(without_whitespace, create_test_viewport());

  assert_eq!(with_result.children.len(), 2);
  assert_eq!(without_result.children.len(), 2);
  assert_close(with_result.height, without_result.height);
}

// https://github.com/kane50613/takumi/issues/695
#[test]
fn test_flex_container_drops_whitespace_only_text_children() {
  let row = || {
    Node::container([Node::text("row".to_string())
      .with_style(Style::default().with(StyleDeclaration::display(Display::Inline)))])
  };
  let flex_style = || {
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::width(Px(200.0)))
  };

  let with_whitespace =
    Node::container([row(), Node::text("\n  \t".to_string()), row()]).with_style(flex_style());

  let without_whitespace = Node::container([row(), row()]).with_style(flex_style());

  let with_result = measure(with_whitespace, create_test_viewport());
  let without_result = measure(without_whitespace, create_test_viewport());

  assert_eq!(with_result.children.len(), 2);
  assert_eq!(without_result.children.len(), 2);
  assert_close(with_result.height, without_result.height);
}

// https://github.com/kane50613/takumi/issues/711
#[test]
fn test_block_container_drops_whitespace_between_absolute_and_in_flow_sibling() {
  let absolute_child = || {
    Node::container([]).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Block))
        .with(StyleDeclaration::position(Position::Absolute))
        .with(StyleDeclaration::width(Px(40.0)))
        .with(StyleDeclaration::height(Px(40.0))),
    )
  };
  let in_flow_child = || {
    Node::container([]).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Block))
        .with(StyleDeclaration::width(Px(100.0)))
        .with(StyleDeclaration::height(Px(100.0))),
    )
  };
  let block_style = || {
    Style::default()
      .with(StyleDeclaration::display(Display::Block))
      .with(StyleDeclaration::position(Position::Relative))
      .with(StyleDeclaration::width(Px(200.0)))
  };

  let with_whitespace = Node::container([
    absolute_child(),
    Node::text("\n  \t".to_string()),
    in_flow_child(),
  ])
  .with_style(block_style());

  let without_whitespace =
    Node::container([absolute_child(), in_flow_child()]).with_style(block_style());

  let with_result = measure(with_whitespace, create_test_viewport());
  let without_result = measure(without_whitespace, create_test_viewport());

  assert_eq!(with_result, without_result);
}

// https://github.com/kane50613/takumi/issues/992
#[test]
fn test_block_container_drops_whitespace_between_absolute_only_siblings() {
  let absolute_child = || {
    Node::container([]).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Block))
        .with(StyleDeclaration::position(Position::Absolute))
        .with(StyleDeclaration::width(Px(40.0)))
        .with(StyleDeclaration::height(Px(40.0))),
    )
  };
  let block_style = || {
    Style::default()
      .with(StyleDeclaration::display(Display::Block))
      .with(StyleDeclaration::position(Position::Relative))
      .with(StyleDeclaration::width(Px(200.0)))
      .with(StyleDeclaration::height(Px(200.0)))
  };

  let with_whitespace = Node::container([
    Node::text("\n  ".to_string()),
    absolute_child(),
    Node::text("\n  ".to_string()),
    absolute_child(),
    Node::text("\n".to_string()),
  ])
  .with_style(block_style());

  let without_whitespace =
    Node::container([absolute_child(), absolute_child()]).with_style(block_style());

  let with_result = measure(with_whitespace, create_test_viewport());
  let without_result = measure(without_whitespace, create_test_viewport());

  assert_eq!(with_result.children.len(), 2);
  assert!(with_result.runs.is_empty());
  for child in &with_result.children {
    assert_close(child.width, 40.0);
    assert_close(child.height, 40.0);
  }
  assert_eq!(with_result, without_result);
}

#[test]
fn test_block_container_preserves_pre_whitespace_next_to_absolute_sibling() {
  let abs = || {
    Node::container([]).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Block))
        .with(StyleDeclaration::position(Position::Absolute))
        .with(StyleDeclaration::width(Px(40.0)))
        .with(StyleDeclaration::height(Px(40.0))),
    )
  };
  let parent = Node::container([Node::text("\n\n".to_string()), abs()]).with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Block))
      .with(StyleDeclaration::white_space_collapse(
        WhiteSpaceCollapse::Preserve,
      ))
      .with(StyleDeclaration::width(Px(200.0))),
  );

  let result = measure(parent, create_test_viewport());

  assert!(
    has_descendant(&result, |child| child.width == 40.0 && child.height == 40.0),
    "absolute child must stay in the layout"
  );
  assert!(
    result.height > 0.0,
    "preserved line breaks should keep their line boxes"
  );
}

#[test]
fn test_block_container_drops_whitespace_only_child() {
  let parent = Node::container([Node::text("\n  ".to_string())]).with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Block))
      .with(StyleDeclaration::width(Px(200.0))),
  );

  let result = measure(parent, create_test_viewport());

  assert!(result.runs.is_empty());
  assert_close(result.height, 0.0);
}

// https://github.com/kane50613/takumi/issues/711
#[test]
fn test_block_container_preserves_whitespace_between_inline_siblings() {
  let inline_span = |label: &'static str| {
    Node::text(label.to_string())
      .with_style(Style::default().with(StyleDeclaration::display(Display::Inline)))
  };
  let block_child = || {
    Node::container([]).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Block))
        .with(StyleDeclaration::width(Px(50.0)))
        .with(StyleDeclaration::height(Px(50.0))),
    )
  };
  let block_style = || {
    Style::default()
      .with(StyleDeclaration::display(Display::Block))
      .with(StyleDeclaration::width(Px(400.0)))
  };

  let with_space = Node::container([
    inline_span("a"),
    Node::text(" ".to_string()),
    inline_span("b"),
    block_child(),
  ])
  .with_style(block_style());

  let without_space =
    Node::container([inline_span("a"), inline_span("b"), block_child()]).with_style(block_style());

  let with_result = measure(with_space, create_test_viewport());
  let without_result = measure(without_space, create_test_viewport());

  assert!(
    with_result.height > without_result.height
      || with_result.children[0] != without_result.children[0],
    "inline-interior whitespace should change layout (preserved space between siblings)"
  );
}

// https://github.com/kane50613/takumi/issues/992
#[test]
fn test_block_container_keeps_absolute_child_next_to_text() {
  let abs = || {
    Node::container([]).with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Block))
        .with(StyleDeclaration::position(Position::Absolute))
        .with(StyleDeclaration::width(Px(40.0)))
        .with(StyleDeclaration::height(Px(40.0))),
    )
  };
  let parent = Node::container([Node::text("hi".to_string()), abs()]).with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Block))
      .with(StyleDeclaration::width(Px(200.0))),
  );

  let result = measure(parent, create_test_viewport());

  assert!(
    has_descendant(&result, |child| child.width == 40.0 && child.height == 40.0),
    "absolute child must stay in the layout"
  );
  assert!(
    result.height > 0.0,
    "text sibling must still produce a line box"
  );
}

/// A shrink-to-fit flex box with horizontal padding used to lay its text out
/// against max-content minus that padding, wrapping a line that fits. The
/// nowrap variant never wraps, so both heights must agree.
#[test]
fn test_padded_flex_text_keeps_one_line() {
  let badge = |nowrap: bool| {
    let mut style = Style::default()
      .with(StyleDeclaration::display(Display::InlineFlex))
      .with(StyleDeclaration::padding_left(Px(8.0)))
      .with(StyleDeclaration::padding_right(Px(8.0)))
      .with(StyleDeclaration::font_size(Px(20.0).into()));

    if nowrap {
      style = style.with(StyleDeclaration::text_wrap_mode(TextWrapMode::NoWrap));
    }
    Node::container([
      Node::text("Due ".to_string()),
      Node::container([Node::text("August 31".to_string())]).with_style(style),
      Node::text(" ok".to_string()),
    ])
    .with_style(Style::default().with(StyleDeclaration::display(Display::Block)))
  };
  let wrapped = measure(badge(false), create_test_viewport());
  let nowrap = measure(badge(true), create_test_viewport());

  assert_eq!(wrapped.children[0].height, nowrap.children[0].height);
  assert_eq!(wrapped.children[0].width, nowrap.children[0].width);
}

/// The anonymous item bare text takes in a flex container has no padding of
/// its own, so a container whose content box fits the text exactly keeps it on
/// one line.
#[test]
fn test_flex_padding_does_not_narrow_anonymous_text() {
  let container = |width: Option<f32>, padding: f32| {
    let width = width.map_or(String::new(), |width| format!("width: {width}px;"));

    Node::from_html(
      &format!(
        r#"<div style="display: flex; padding: 0 {padding}px; font-size: 24px; {width}">The quick brown fox jumps over the lazy dog and keeps running</div>"#
      ),
      FromHtmlOptions::default(),
    )
    .expect("parse")
  };
  let unpadded = measure(container(None, 0.0), create_test_viewport());
  let text = &unpadded.children[0];
  let padded = measure(
    container(Some(text.width + 48.0), 24.0),
    create_test_viewport(),
  );

  assert_eq!(padded.children[0].height, text.height);
  assert_eq!(padded.children[0].width, text.width);
}

#[test]
fn test_flow_root_wraps_inline_text_like_block() {
  let container = |display: &str| {
    Node::from_html(
      &format!(
        r#"<div style="display: {display}; width: 120px; font-size: 16px"><span>The quick brown</span> fox jumps over <span>the lazy dog</span></div>"#
      ),
      FromHtmlOptions::default(),
    )
    .expect("parse")
  };
  let flow_root = measure(container("flow-root"), create_test_viewport());
  let block = measure(container("block"), create_test_viewport());
  let line_height = flow_root.runs[0].height;

  assert_eq!(flow_root.height, block.height);
  assert!(
    flow_root.height > line_height,
    "flow-root height {} is not wrapped past one {line_height}px line",
    flow_root.height
  );
}

/// The cells of each row in `table`'s first row group.
fn table_rows(table: &MeasuredNode) -> Vec<&[MeasuredNode]> {
  table.children[0]
    .children
    .iter()
    .map(|row| row.children.as_slice())
    .collect()
}

/// Blink shares a table's free width among its auto columns in proportion to
/// their max-content widths, whether or not another column declares a width.
#[test]
fn test_table_auto_columns_share_free_width_by_max_content() {
  let node = Node::from_html(
    r#"<div style="width: 352px"><table style="width: 100%; font-size: 12px">
      <tr><th>Name</th><th>Description</th><th style="width: 48px">Qty</th></tr>
      <tr><td>Item 30</td><td>Description of item 30</td><td>90</td></tr>
    </table></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parse");
  let out = measure(node, create_test_viewport());
  let rows = table_rows(&out.children[0]);
  let cells = rows[1];
  fn first_run(node: &MeasuredNode) -> Option<&MeasuredTextRun> {
    node
      .runs
      .first()
      .or_else(|| node.children.iter().find_map(first_run))
  }
  let max_content = |cell: &MeasuredNode| first_run(cell).expect("a run").width + 2.0;
  let (name, description) = (max_content(&cells[0]), max_content(&cells[1]));
  // 352px less the 48px column and four 2px spacings.
  let free = 296.0;

  assert_within(cells[0].width, free * name / (name + description), 1.0);
  assert_within(
    cells[1].width,
    free * description / (name + description),
    1.0,
  );
}

/// Blink's `InlineSizesFromStyle` reads a cell's `width` only when it is fixed
/// or a percentage, so a sizing keyword leaves the column as if it were `auto`.
#[test]
fn test_table_keyword_cell_width_leaves_column_auto() {
  let body_widths = |width: &str| {
    let node = Node::from_html(
      &format!(
        r#"<div style="width: 352px"><table style="width: 100%; font-size: 12px">
      <tr><th>Name</th><th>Description</th><th{width}>Qty</th></tr>
      <tr><td>Item 30</td><td>Description of item 30</td><td>90</td></tr>
    </table></div>"#
      ),
      FromHtmlOptions::default(),
    )
    .expect("parse");

    table_rows(&measure(node, create_test_viewport()).children[0])[1]
      .iter()
      .map(|cell| cell.width)
      .collect::<Vec<_>>()
  };

  assert_eq!(
    body_widths(r#" style="width: fit-content""#),
    body_widths("")
  );
}

/// A keyword width on a fixed-layout cell must not discard the whole track list.
#[test]
fn test_table_fixed_layout_keeps_tracks_with_keyword_cell_width() {
  let table = |width: &str| {
    let node = Node::from_html(
      &format!(
        r#"<div style="width: 352px"><table style="width: 100%; table-layout: fixed; font-size: 12px">
      <tr><th{width}>Name</th><th style="width: 120px">Description</th></tr>
      <tr><td>Item 30</td><td>Description of item 30</td></tr>
    </table></div>"#
      ),
      FromHtmlOptions::default(),
    )
    .expect("parse");
    let table = &measure(node, create_test_viewport()).children[0];

    (
      table.width,
      table_rows(table)[1]
        .iter()
        .map(|cell| cell.width)
        .collect::<Vec<_>>(),
    )
  };
  let (width, body_widths) = table(r#" style="width: max-content""#);

  assert_within(width, 352.0, 0.5);
  assert_eq!(body_widths, table("").1);
}

/// Horizontal padding on an inline span reserves advance on the line, like
/// Blink adds the span's edges to the line's inline size.
#[test]
fn test_inline_span_padding_reserves_advance() {
  let paragraph = |padding: f32| {
    Node::container([
      Node::text("Due ".to_string()),
      Node::container([Node::text("today".to_string())]).with_style(
        Style::default()
          .with(StyleDeclaration::display(Display::Inline))
          .with(StyleDeclaration::padding_left(Px(padding)))
          .with(StyleDeclaration::padding_right(Px(padding)))
          .with(StyleDeclaration::background_color(ColorInput::from(Color(
            [254, 226, 226, 255],
          )))),
      ),
      Node::text(" ok".to_string()),
    ])
    .with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Block))
        .with(StyleDeclaration::font_size(Px(20.0).into())),
    )
  };
  let plain = measure(paragraph(0.0), create_test_viewport());
  let padded = measure(paragraph(8.0), create_test_viewport());

  let line_width = |result: &MeasuredNode| {
    let runs = measured_text_runs(result);

    runs.last().map(|run| run.x + run.width).unwrap_or_default()
      - runs.first().map(|run| run.x).unwrap_or_default()
  };

  assert_within(line_width(&padded), line_width(&plain) + 16.0, 0.5);
}

/// A flex item's baseline is the baseline of its first line box.
/// https://www.w3.org/TR/css-flexbox-1/#flex-baselines
#[test]
fn test_measure_flex_baseline_aligns_to_the_first_line() {
  let flex_row = |paragraph: &str| {
    measure(
      Node::from_html(
        &format!(
          r#"<div style="display:flex; align-items:baseline; gap:16px; width:400px"><span style="font-size:9px; white-space:nowrap">TAG 4</span><p style="font-size:11px; line-height:1.5; margin:0">{paragraph}</p></div>"#
        ),
        FromHtmlOptions::default(),
      )
      .expect("parse"),
      create_test_viewport(),
    )
  };
  let label_drop = |out: &MeasuredNode| {
    let label = &out.children[0];
    let paragraph = &out.children[1];

    (label.transform[5] + label.runs[0].y) - (paragraph.transform[5] + paragraph.runs[0].y)
  };

  let one_line = flex_row("Ruckfahrt nach Khasab.");
  let two_lines = flex_row(
    "Ruckfahrt nach Khasab, dann weiter nach Maskat, der Tag steht vollstandig im nachsten Abschnitt.",
  );
  assert_eq!(two_lines.children[1].runs.len(), 2);
  assert_within(label_drop(&two_lines), label_drop(&one_line), 0.05);

  // The same two fonts share a line box, so their offset is the baseline offset.
  let inline = measure(
    Node::from_html(
      r#"<div style="width:400px"><span style="font-size:9px">TAG 4</span><span style="font-size:11px; line-height:1.5">Khasab</span></div>"#,
      FromHtmlOptions::default(),
    )
    .expect("parse"),
    create_test_viewport(),
  );

  assert_within(
    label_drop(&two_lines),
    inline.runs[0].y - inline.runs[1].y,
    0.05,
  );
}

#[test]
fn test_measure_replaced_element_reads_its_insets_the_way_box_sizing_states_them() {
  let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAMgAAACWCAYAAACb3McZAAAAHUlEQVR42u3BAQ0AAADCoPdPbQ8HFAAAAAAAAAB4DSMgAAGIL7gAAAAAAElFTkSuQmCC";

  // A 200x150 picture with 20px of padding and a 5px border, in a 600px container. Chrome
  // measures the border box of each of these, and the box type never changes the answer.
  // An auto width is left to the inline cases.
  for (width, sizing, displays, expected) in [
    ("", "content-box", &["inline"][..], (250.0, 200.0)),
    ("", "border-box", &["inline"][..], (250.0, 200.0)),
    (
      "width:250px;",
      "content-box",
      &["block", "inline"][..],
      (300.0, 237.5),
    ),
    (
      "width:250px;",
      "border-box",
      &["block", "inline"][..],
      (250.0, 200.0),
    ),
  ] {
    for display in displays {
      let html = format!(
        r#"<div style="display:block;width:600px"><img style="display:{display};box-sizing:{sizing};{width}padding:20px;border:5px solid #000" src="{png}"></div>"#
      );
      let node = Node::from_html(&html, FromHtmlOptions::default()).expect("parse");
      let measured = measure(node, create_test_viewport());
      let image = &measured.children[0];

      assert_within(image.width, expected.0, 0.5);
      assert_within(image.height, expected.1, 0.5);
    }
  }
}

#[test]
fn test_measure_replaced_element_without_a_ratio_keeps_its_axes_independent() {
  // An `<svg>` with no `viewBox` and no size attributes states neither a size nor a ratio,
  // so each axis falls back to its own default object dimension. Chrome measures 300x150,
  // 600x150 and 300x600 for these.
  let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"></svg>"##;
  let cases = [
    (Style::default(), (300.0, 150.0)),
    (
      Style::default().with(StyleDeclaration::width(Px(600.0))),
      (600.0, 150.0),
    ),
    (
      Style::default().with(StyleDeclaration::height(Px(600.0))),
      (300.0, 600.0),
    ),
  ];

  for (style, expected) in cases {
    let node: Node = Node::container([Node::image(svg)
      .with_tag_name("svg")
      .with_style(style.with(StyleDeclaration::display(Display::Inline)))])
    .with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Block))
        .with(StyleDeclaration::width(Px(600.0))),
    );

    let measured = measure(node, create_test_viewport());
    let image = &measured.children[0];

    assert_close(image.width, expected.0);
    assert_close(image.height, expected.1);
  }
}

#[test]
fn an_absolute_box_shrinks_to_the_width_beside_its_inset() {
  let root = Node::container([
    Node::text("a line of text long enough to need the whole viewport").with_class_name("probe"),
  ])
  .with_class_name("root");
  let result = measure_with_css(
    root,
    r#"
      .root { display: block; position: relative; width: 400px; height: 200px; }
      .probe { display: block; position: absolute; left: 300px; margin-left: 20px; font-size: 20px; }
    "#,
  );
  let probe = &result.children[0];

  assert!(probe.width <= 80.0, "{}", probe.width);
}

/// A table's cells inherit `vertical-align: middle` from the row group the parser inserts, as
/// Chrome's UA stylesheet gives `tbody`.
#[test]
fn test_measure_table_cells_default_to_the_middle() {
  fn cell_with<'n>(node: &'n MeasuredNode, text: &str) -> Option<&'n MeasuredNode> {
    if node.runs.iter().any(|run| run.text == text) {
      return Some(node);
    }

    node
      .children
      .iter()
      .find_map(|child| cell_with(child, text))
  }

  let node = Node::from_html(
    r#"<table style="border-spacing:0"><tr><td style="padding:0"><div style="height:60px; width:20px"></div></td><td style="padding:0"><div style="font-size:20px; line-height:20px">x</div></td></tr></table>"#,
    FromHtmlOptions::default(),
  )
  .expect("parse");
  let out = measure(node, create_test_viewport());
  let content = cell_with(&out, "x").expect("the text cell's content");
  let run = content
    .runs
    .iter()
    .find(|run| run.text == "x")
    .expect("the run");

  assert_within(content.transform[5] + run.y + run.height / 2.0, 30.0, 1.0);
}

/// The top of each text run under `node`, by its text, in the node's space.
fn run_tops(node: &MeasuredNode) -> Vec<(String, f32)> {
  node
    .runs
    .iter()
    .map(|run| (run.text.clone(), node.transform[5] + run.y))
    .chain(node.children.iter().flat_map(run_tops))
    .collect()
}

/// Blink moves each baseline-aligned cell's content down to the deepest first baseline in its row,
/// whether a cell's padding or a border it collapsed to pushed that baseline down. A run starts at
/// its cell's content box, which sits `content_tops` below the cell's border box: the padding, or
/// the half of a collapsed border inside the cell.
#[test]
fn test_table_baseline_cells_share_their_rows_baseline() {
  for (table, content_tops) in [
    (
      r#"<table style="border-spacing:0"><tr style="vertical-align:baseline"><td style="padding:10px 0 0">padded</td><td style="padding:0">flush</td></tr></table>"#,
      [10.0, 0.0],
    ),
    (
      r#"<table style="border-collapse:collapse"><tr style="vertical-align:baseline"><td style="padding:0; border-top:6px solid black">heavy</td><td style="padding:0; border-top:1px solid black">light</td></tr></table>"#,
      [3.0, 0.5],
    ),
  ] {
    let out = measure(
      Node::from_html(table, FromHtmlOptions::default()).expect("parse"),
      create_test_viewport(),
    );
    let tops: Vec<f32> = run_tops(&out)
      .into_iter()
      .zip(content_tops)
      .map(|((_, top), content_top)| top + content_top)
      .collect();

    assert_eq!(tops.len(), 2, "{tops:?}");
    assert_within(tops[0], tops[1], 0.01);
  }
}

/// Cells whose fonts differ in size still share their row's baseline: one font puts its baseline
/// the same fraction `r` down each run, so every pair of runs agrees on `r`.
#[test]
fn test_table_baseline_cells_of_different_sizes_share_their_rows_baseline() {
  let out = measure(
    Node::from_html(
      r#"<table style="border-spacing:0"><tr style="vertical-align:baseline"><td style="padding:0; font-size:12px">a</td><td style="padding:0; font-size:36px">b</td><td style="padding:0; font-size:20px">c</td></tr></table>"#,
      FromHtmlOptions::default(),
    )
    .expect("parse"),
    create_test_viewport(),
  );
  let runs: Vec<(f32, f32)> = run_tops(&out)
    .into_iter()
    .zip(
      out
        .children
        .iter()
        .flat_map(|cell| cell_runs(cell))
        .map(|run| run.height),
    )
    .map(|((_, top), height)| (top, height))
    .collect();
  let fraction = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0) / (b.1 - a.1);

  assert_eq!(runs.len(), 3);
  assert_within(fraction(runs[0], runs[1]), fraction(runs[0], runs[2]), 0.02);
}

/// The text runs under `node`, depth first.
fn cell_runs(node: &MeasuredNode) -> Vec<&MeasuredTextRun> {
  node
    .runs
    .iter()
    .chain(node.children.iter().flat_map(cell_runs))
    .collect()
}

/// A line holding only an image keeps the strut of the default font when no `font-family`
/// matches, as Blink's falls back to its default font. Chrome lays this line out 43px tall with
/// Archivo: the 40px image plus Archivo's descent below the baseline.
#[test]
fn an_image_line_without_a_matching_family_keeps_the_default_font_strut() {
  let mut fonts = Fonts::default();

  fonts
    .register(FontResource::new(
      fs::read(repo_base_path(
        "assets/fonts/archivo/Archivo-VariableFont_wdth,wght.ttf",
      ))
      .unwrap(),
    ))
    .unwrap();

  let node = Node::container([Node::image("assets/images/yeecord.png").with_style(
    Style::default()
      .with(StyleDeclaration::width(Px(40.0)))
      .with(StyleDeclaration::height(Px(40.0))),
  )])
  .with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Block))
      .with(StyleDeclaration::font_size(FontSize::Length(Px(14.0)))),
  );
  let measured = takumi::measure(
    RenderOptions::builder()
      .viewport(create_test_viewport())
      .node(node)
      .fonts(&fonts)
      .images(TEST_IMAGES.clone())
      .build(),
  )
  .unwrap();

  assert_close(measured.height, 43.0);
}

#[test]
fn a_box_hoisted_past_its_parent_keeps_its_static_position() {
  let node = Node::container([Node::container([
    Node::container([]).with_tw("block h-[50px]".parse().unwrap()),
    Node::container([]).with_tw("absolute w-[20px] h-[20px]".parse().unwrap()),
  ])
  .with_tw("block pl-[30px]".parse().unwrap())])
  .with_tw(
    "relative block w-[400px] h-[300px] p-[10px]"
      .parse()
      .unwrap(),
  );
  let result = measure(node, create_test_viewport());
  let hoisted = &result.children[0].children[1];

  assert_eq!((hoisted.transform[4], hoisted.transform[5]), (40.0, 60.0));
}

const SQUARE_SVG: &str = r##"<svg width="100" height="100" viewBox="0 0 40 40" xmlns="http://www.w3.org/2000/svg"><rect width="40" height="40" fill="red"/></svg>"##;

#[test]
fn a_replaced_grid_item_keeps_its_natural_size_under_normal_alignment() {
  let node = Node::container([Node::image(SQUARE_SVG).with_tag_name("svg")]).with_tw(
    "grid w-[400px] h-[300px] grid-cols-[200px_200px] grid-rows-[300px]"
      .parse()
      .unwrap(),
  );
  let result = measure(node, create_test_viewport());
  let image = &result.children[0];

  assert_eq!((image.width, image.height), (100.0, 100.0));
}

#[test]
fn an_absolute_replaced_box_keeps_its_natural_size_between_insets() {
  let node = Node::container([Node::image(SQUARE_SVG)
    .with_tag_name("svg")
    .with_tw("absolute inset-0".parse().unwrap())])
  .with_tw("relative w-[400px] h-[300px]".parse().unwrap());
  let result = measure(node, create_test_viewport());
  let image = &result.children[0];

  assert_eq!((image.width, image.height), (100.0, 100.0));
}

#[test]
fn an_inline_flex_resolves_a_percentage_height_before_sizing_its_width() {
  let node = Node::container([
    Node::text("x"),
    Node::container([Node::container([]).with_tw("block aspect-square".parse().unwrap())])
      .with_tw("inline-flex h-[50%]".parse().unwrap()),
  ])
  .with_tw("block w-[400px] h-[200px] text-[20px]".parse().unwrap());
  let result = measure(node, create_test_viewport());
  let sizes: Vec<(f32, f32)> = result
    .children
    .iter()
    .map(|child| (child.width, child.height))
    .collect();

  assert_eq!(sizes.last(), Some(&(100.0, 100.0)), "{sizes:?}");
}

/// A table in a block in a table cell sizes the cell by its max-content width, so its text stays on
/// one line.
#[test]
fn a_table_nested_in_a_cell_keeps_its_max_content_width() {
  let root = Node::container([Node::container([Node::container([Node::container([
    Node::text("XXXXX XXXXXX"),
  ])
  .with_class_name("cell")])
  .with_class_name("block")])
  .with_class_name("row")])
  .with_class_name("root");
  let result = measure_with_css(
    root,
    r#"
      .root { display: block; width: 800px; }
      .row { display: table-row; font-size: 16px; }
      .block { display: block; }
      .cell { display: table-cell; }
    "#,
  );

  assert_eq!(run_texts(&result), ["XXXXX XXXXXX"]);
}

/// An ellipsis measures as its own text, not the paragraph's text at its offsets.
#[test]
fn an_ellipsis_measures_as_its_own_text() {
  let root = Node::container([Node::text("Hello wonderful world")]).with_class_name("clamp");
  let result = measure_with_css(
    root,
    r#"
      .clamp { display: block; width: 80px; font-size: 20px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    "#,
  );
  let texts = run_texts(&result);

  assert_eq!(texts.last(), Some(&"\u{2026}"), "{texts:?}");
}

/// A block-level absolute box in an inline box of the other direction takes its static position
/// in its container's direction, as Blink's `AddOutOfFlowInlineChildCandidate` passes it.
#[test]
fn an_absolute_block_in_a_reversed_inline_box_keeps_its_containers_direction() {
  let root = Node::container([
    Node::text("aa "),
    Node::container([
      Node::text("bb"),
      Node::container([]).with_class_name("absolute"),
    ])
    .with_class_name("span"),
  ])
  .with_class_name("root");
  let result = measure_with_css(
    root,
    r#"
      .root { display: block; position: relative; width: 400px; font-size: 20px; }
      .span { display: inline; direction: rtl; padding: 0 4px; }
      .absolute { display: block; position: absolute; width: 10px; height: 10px; }
    "#,
  );
  let absolute = &result.children[0].children[0];

  assert_eq!(absolute.transform[4], 0.0, "{result:?}");
}

/// `line-break: anywhere` breaks between any two characters, so a line fills up mid-word.
#[test]
fn line_break_anywhere_fills_a_line_mid_word() {
  let measure_lines = |line_break: &str| {
    let root = Node::container([Node::text("aaaa bbbbbbbbbbbb")]).with_class_name("root");
    let result = measure_with_css(
      root,
      &format!(
        ".root {{ display: block; width: 120px; font-size: 20px; line-break: {line_break}; }}"
      ),
    );

    run_texts(&result)
      .into_iter()
      .map(str::to_owned)
      .collect::<Vec<_>>()
  };

  assert_eq!(measure_lines("auto"), ["aaaa", "bbbbbbbbbbbb"]);

  let anywhere = measure_lines("anywhere");

  assert!(anywhere[0].starts_with("aaaa b"), "{anywhere:?}");
  assert_eq!(anywhere.concat().replace(' ', ""), "aaaabbbbbbbbbbbb");
}

/// An `<img>` without a source takes the box its `width` and `height` size, as in Chrome, and the
/// document still renders.
#[test]
fn an_img_without_a_source_takes_its_attribute_size() {
  let node = Node::from_html(
    r#"<div><img width="40" height="20"><span>after</span></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let result = measure(node, create_test_viewport());

  assert!(
    has_descendant(&result, |node| node.width == 40.0 && node.height == 20.0),
    "{result:?}"
  );
  assert_eq!(run_texts(&result), ["after"]);
}

/// `ch` is the advance of the font's `0` glyph, so ten of them fill a `10ch` box once kerning and
/// contextual alternates, which `ch` never sees, stay off.
#[test]
fn ch_matches_the_advance_of_zero() {
  let root = Node::container([
    Node::container([]).with_class_name("box"),
    Node::text("0000000000"),
  ])
  .with_class_name("root");
  let result = measure_with_css(
    root,
    ".root { display: block; font: 20px Geist; font-feature-settings: \"calt\" 0, \"kern\" 0; } .box { display: block; width: 10ch; height: 1px; }",
  );
  let box_width = result.children[0].width;
  let zeros_width = result.children[1].runs[0].width;

  assert!(
    (box_width - zeros_width).abs() < 0.5,
    "10ch is {box_width}px, ten zeros {zeros_width}px"
  );
}

/// `ex` is the x-height of the primary font, which Geist sets apart from half an em.
#[test]
fn ex_is_the_x_height_of_the_font() {
  let root = Node::container([Node::container([]).with_class_name("box")]).with_class_name("root");
  let result = measure_with_css(
    root,
    ".root { display: block; font: 100px Geist; } .box { display: block; width: 1ex; height: 1px; }",
  );
  let width = result.children[0].width;

  assert!((width - 53.0).abs() < 0.5, "1ex is {width}px");
}

#[test]
fn test_measure_default_object_size_scales_with_device_pixel_ratio() {
  // An SVG with no size and no viewBox has no natural size, so it takes the 300x150 default
  // object size in CSS pixels.
  let node = Node::from_html(
    r#"<div style="display:flex"><img src="data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciPjwvc3ZnPg=="></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parse");
  let image = &measure(node, create_measure_viewport_with_dpr(2.0)).children[0];

  assert_close(image.width, 600.0);
  assert_close(image.height, 300.0);
}

#[test]
fn test_measure_float_lays_out_its_content_in_its_own_direction() {
  let node = Node::from_html(
    r#"<div style="display:block;width:400px"><div style="float:left;width:100px;direction:rtl"><div style="width:20px;height:10px"></div></div></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parse");
  let measured = measure(node, create_test_viewport());
  let float = &measured.children[0];

  assert_close(float.children[0].transform[4] - float.transform[4], 80.0);
}

#[test]
fn test_measure_root_without_a_viewport_size_fits_its_content() {
  let node = Node::from_html(
    r#"<div style="width:100%;height:100%;gap:24px;background-color:white"><img width="96" height="96" style="border-radius:50%" src="assets/images/yeecord.png"><span>Remote</span></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parse");
  let measured = measure(node, Viewport::default());

  assert!(
    measured.width > 96.0 && measured.width < 400.0,
    "{}",
    measured.width
  );
  assert!(
    measured.height > 96.0 && measured.height < 400.0,
    "{}",
    measured.height
  );
}

#[test]
fn test_measure_inline_block_reports_its_own_content() {
  let node = Node::from_html(
    r#"<div style="display:block;width:400px;font-size:20px">a <span style="display:inline-block;padding:4px">inner</span></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parse");
  let measured = measure(node, create_test_viewport());
  let inline_block = &measured.children[0];

  assert_eq!(measured.children.len(), 1);
  assert_eq!(inline_block.runs.len(), 1);
  assert_eq!(inline_block.runs[0].text, "inner");
}

fn measure_html(html: &str) -> MeasuredNode {
  measure(
    Node::from_html(html, FromHtmlOptions::default()).expect("parse"),
    create_test_viewport(),
  )
}

/// A block inside an inline box collapses its margins through the anonymous block around it with
/// the sibling before, as Blink lays a block-in-inline out in its line's constraint space.
#[test]
fn test_measure_block_in_inline_margins_collapse_with_the_block_before() {
  let out = measure_html(
    r#"<div style="width:300px; line-height:20px"><div style="height:10px; margin-bottom:25px"></div><span><div style="margin-top:20px"><div style="margin-top:30px; height:10px"></div></div></span></div>"#,
  );

  assert_close(out.children[1].transform[5], 40.0);
  assert_close(out.height, 50.0);
}

/// A block-in-inline's own margins collapse through its parent's block start.
#[test]
fn test_measure_block_in_inline_margins_collapse_through_the_parent() {
  let out = measure_html(
    r#"<div style="width:300px; padding-top:1px; line-height:20px"><div style="margin-top:10px"><span><div style="margin-top:30px; height:10px"></div></span></div></div>"#,
  );

  assert_close(out.children[0].transform[5], 31.0);
}

/// The lines inside a block-in-inline go beside a float placed before it, and a formatting
/// context root inside it narrows beside the float.
#[test]
fn test_measure_block_in_inline_content_goes_beside_a_float() {
  let lines = measure_html(
    r#"<div style="width:300px; line-height:20px"><div style="float:left; width:100px; height:100px"></div><span><div>inside</div></span></div>"#,
  );

  assert_close(lines.children[1].children[0].runs[0].x, 100.0);

  let root = measure_html(
    r#"<div style="width:300px; line-height:20px"><div style="float:left; width:100px; height:100px"></div><span><div style="overflow:hidden; height:20px"></div></span></div>"#,
  );
  let narrowed = &root.children[1].children[0];

  assert_close(narrowed.transform[4], 100.0);
  assert_close(narrowed.width, 200.0);
}

/// A line `text-fit` grows can hold an empty text result, such as a run of collapsed spaces, which
/// fitting must not shape. The input is a fuzzer finding, minimized.
#[test]
fn test_measure_text_fit_skips_an_empty_text_result() {
  let html = r##"<!doctype html
    color: rgb(255, 255,  "
    >
      <div
        style="
           text-align: center;
          text-fit: grow;
          text-overflow: ellips   height: 1.5;
          text-align: center;
  ov;
            zb(37, 99, 235);
   <!doctype html>
<html>
  <head>
  et="width: max-cofill=%22white%22 letterext-anchor=%22middle%22>مرح, 255);
      "
       <span style="font-sizloca.5px; letter-spacing: 2px; color: #78716c">DATE</span>
        </div>
        <div style="display: flex; flex-directio#1c1917        </">Dd"##;
  let node = Node::from_html(html, FromHtmlOptions::default()).unwrap();

  measure(node, create_test_viewport());
}

/// `measure_scale` shapes each text result without its fixed spacing first, and must not shape an
/// empty one either.
#[test]
fn test_measure_text_fit_with_fixed_spacing_skips_an_empty_text_result() {
  let html = r#"<div style="text-fit: grow per-line-all; letter-spacing: 1px; width: 400px">مرحبا <span>DATE</span> <span> </span></div>"#;
  let node = Node::from_html(html, FromHtmlOptions::default()).unwrap();

  measure(node, create_test_viewport());
}

#[test]
fn a_repeat_count_past_u16_repeats_every_track() {
  let result = measure_with_css(
    Node::container([]).with_class_name("grid"),
    ".grid { display: grid; width: max-content; grid-template-columns: repeat(70000, 1px) }",
  );

  assert_eq!(result.width, 70000.0);
}

/// The x offset and width of the grid item placed by `placement`, in a `template` column grid.
fn grid_item_columns(template: &str, placement: &str) -> (f32, f32) {
  let result = measure_with_css(
    Node::container([Node::container([]).with_class_name("item")]).with_class_name("grid"),
    &format!(
      ".grid {{ display: grid; width: 400px; grid-template-columns: {template}; grid-template-rows: 10px }} \
       .item {{ grid-column: {placement} }}"
    ),
  );
  let item = &result.children[0];

  (item.transform[4], item.width)
}

#[test]
fn named_lines_inside_an_integer_repeat_resolve_by_their_index() {
  let template = "repeat(5, [a] 10px [b])";

  assert_eq!(grid_item_columns(template, "b 3"), (30.0, 10.0));
  assert_eq!(grid_item_columns(template, "b -2"), (40.0, 10.0));
  assert_eq!(grid_item_columns(template, "a 2 / span b 2"), (10.0, 20.0));
  assert_eq!(grid_item_columns(template, "1 / span b 5"), (0.0, 50.0));
  assert_eq!(grid_item_columns(template, "span a 3 / 5"), (10.0, 30.0));
}

#[test]
fn track_names_inside_an_integer_repeat_resolve_by_their_index() {
  let template = "repeat(3, [x] 10px [m] 20px [y])";

  assert_eq!(grid_item_columns(template, "y 2"), (60.0, 10.0));
  assert_eq!(grid_item_columns(template, "m -1"), (70.0, 20.0));
  assert_eq!(grid_item_columns(template, "x 3 / y 3"), (60.0, 30.0));
}

/// The names stay one run per name, which `LinePositions`' own tests check, so ten million
/// repetitions lay out at all.
#[test]
fn a_subgrid_repeating_line_names_ten_million_times_lays_out() {
  let result = measure_with_css(
    Node::container([
      Node::container([Node::container([]).with_class_name("item")]).with_class_name("subgrid"),
    ])
    .with_class_name("grid"),
    ".grid { display: grid; width: 100px; grid-template-rows: 10px 10px } \
     .subgrid { display: grid; grid-row: 1 / span 2; grid-template-rows: subgrid repeat(10000000, [a b c d e f]) } \
     .item { grid-row: c 2 }",
  );

  assert_eq!(result.children.len(), 1);
}

/// Trailing spaces split off an RTL item on an LTR line can end in a hanging U+3000 after a space
/// that does not hang, which measures against the item's own direction. A fuzzer finding.
#[test]
fn test_measure_hanging_space_after_rtl_text() {
  let html = "<div style=\"text-align: right\">ژ/\u{0}\u{200a}\u{3000}11\u{7}\u{0}\u{0}\u{597}\u{59d}ژ/\u{0}\u{0}\u{59d}3ژ\u{0}\u{0}\u{597}</div>";
  let node = Node::from_html(html, FromHtmlOptions::default()).unwrap();

  let root = measure(node, Viewport::new((96, 64)));
  let first_line = &root.runs[..4];
  let hanging = first_line
    .iter()
    .find(|run| run.text == "\u{3000}")
    .unwrap();
  let content_width: f32 = first_line.iter().map(|run| run.width).sum::<f32>() - hanging.width;

  // Only U+3000 hangs, so the rest of the line ends at the right edge.
  assert_close(first_line[0].x, 96.0 - content_width);
}

/// A percentage width leaves an image's `min-width` as what its container shrinks to, and a keyword
/// there takes the image's own 200px.
#[test]
fn test_measure_image_minimum_keeps_a_shrunk_container_open() {
  let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAMgAAACWCAYAAACb3McZAAAAHUlEQVR42u3BAQ0AAADCoPdPbQ8HFAAAAAAAAAB4DSMgAAGIL7gAAAAAAElFTkSuQmCC";

  for (min_width, expected) in [
    ("auto", 0.0),
    ("min-content", 200.0),
    ("max-content", 200.0),
    ("50px", 50.0),
  ] {
    let html = format!(
      r#"<div style="width: min-content"><img style="display: block; width: 100%; min-width: {min_width}" src="{png}"></div>"#
    );
    let node = Node::from_html(&html, FromHtmlOptions::default()).expect("parse");
    let measured = measure(Node::container([node]), create_test_viewport());

    assert_eq!(measured.children[0].width, expected, "{min_width}");
  }
}
