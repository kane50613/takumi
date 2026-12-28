use std::ops::Range;

use takumi::prelude::*;

use crate::test_utils::{CONTEXT, create_test_viewport, run_texts};

const CSS: &str = "div { font-family: Geist; font-size: 16px } input { font-family: Geist }";

/// `html`, parsed with the element presets, under [`CSS`].
fn measure_html(html: &str) -> MeasuredNode {
  takumi::measure(
    RenderOptions::builder()
      .viewport(create_test_viewport())
      .node(Node::from_html(html, FromHtmlOptions::default()).unwrap())
      .stylesheet(StyleSheet::parse_loosy(CSS).into())
      .fonts(&CONTEXT)
      .build(),
  )
  .unwrap()
}

/// The boxes of the `<input>` elements in `<div>{inputs}</div>`.
fn inputs(inputs: &str) -> Vec<MeasuredNode> {
  measure_html(&format!("<div>{inputs}</div>")).children
}

fn editor(input: &MeasuredNode) -> &MeasuredNode {
  assert_eq!(input.children.len(), 1, "{input:#?}");
  &input.children[0]
}

fn assert_within(actual: f32, expected: f32, tolerance: f32) {
  assert!(
    (actual - expected).abs() <= tolerance,
    "expected {expected} +/- {tolerance}, got {actual}"
  );
}

#[test]
fn a_text_field_shows_its_value_inside_its_border_and_padding() {
  let [input] = inputs(r#"<input type="text" disabled value="-100.11" style="width: 150px">"#)
    .try_into()
    .unwrap();

  // `html.css` gives a text field a 2px border and 1px 2px padding, outside its content box.
  assert_eq!(input.width, 158.0);
  assert_eq!(editor(&input).width, 150.0);
  assert_eq!(run_texts(&input), ["-100.11"]);
}

#[test]
fn values_are_sanitized_and_passwords_masked() {
  let measured = inputs(concat!(
    r#"<input type="password" value="secret">"#,
    r#"<input value="a&#10;b&#13;c">"#,
    r#"<input type="email" value=" a@b.co ">"#,
    r#"<input type="number" value="abc">"#,
    r#"<input type="number" value="-1.5e3">"#,
  ));
  let texts: Vec<Vec<&str>> = measured.iter().map(run_texts).collect();

  assert_eq!(
    texts,
    [
      vec!["\u{2022}".repeat(6).as_str()],
      vec!["abc"],
      vec!["a@b.co"],
      vec![],
      vec!["-1.5e3"],
    ]
  );
}

#[test]
fn an_empty_text_field_keeps_a_line_and_its_baseline() {
  let [filled, empty] = inputs(r#"<input value="Hg"><input>"#).try_into().unwrap();

  assert_eq!(empty.height, filled.height);
  assert_eq!(empty.transform[5], filled.transform[5]);
}

#[test]
fn a_text_field_sits_on_the_baseline_of_its_line() {
  let measured = measure_html(r#"<div>Hg<input value="Hg" style="font-size: 16px"></div>"#);
  let input = &measured.children[0];
  let editor = editor(input);
  let line_text = &measured.runs[0];

  assert_within(
    editor.transform[5] + editor.runs[0].y,
    measured.transform[5] + line_text.y,
    0.01,
  );
}

#[test]
fn a_text_field_centers_its_editor_without_regard_to_overflow() {
  let [tall, short] = inputs(concat!(
    r#"<input value="x" style="height: 60px">"#,
    r#"<input value="x" style="height: 4px">"#,
  ))
  .try_into()
  .unwrap();

  for (input, content_height) in [(&tall, 60.0), (&short, 4.0)] {
    let editor = editor(input);
    let content_top = input.transform[5] + 3.0;

    assert_within(
      editor.transform[5] + editor.height / 2.0,
      content_top + content_height / 2.0,
      0.5,
    );
  }

  assert!(editor(&short).transform[5] < short.transform[5] + 3.0);
}

#[test]
fn the_size_attribute_sets_the_width_of_text_fields_but_not_number_fields() {
  let widths: Vec<f32> = inputs(concat!(
    "<input>",
    r#"<input size="5">"#,
    r#"<input size="0">"#,
    r#"<input size="x">"#,
    r#"<input size=" +5px">"#,
    r#"<input type="number" size="5">"#,
  ))
  .iter()
  .map(|input| input.width)
  .collect();
  let [default, five, zero, invalid, lenient, number] = widths.try_into().unwrap();

  assert!(five < default);
  assert_eq!(zero, default);
  assert_eq!(invalid, default);
  assert_eq!(lenient, five);
  assert_eq!(number, default);
}

#[test]
fn a_text_field_lays_out_as_a_block_container_whatever_its_display() {
  let [inline] = inputs(r#"<input style="display: inline; width: 100px">"#)
    .try_into()
    .unwrap();
  let [flex] = inputs(r#"<input style="display: flex">"#)
    .try_into()
    .unwrap();

  assert_eq!(inline.width, 108.0);
  assert_eq!(flex.width, 1200.0);
  assert_eq!(editor(&flex).width, 1192.0);
}

#[test]
fn a_hidden_input_takes_no_box() {
  let measured = measure_html(r#"<div><input type="hidden" value="secret"></div>"#);

  assert!(run_texts(&measured).is_empty());
  assert_eq!(measured.height, 0.0);
}

/// The content box of a `<textarea>` box with `html.css`'s 1px border and 2px padding.
fn content_size(textarea: &MeasuredNode) -> (f32, f32) {
  (textarea.width - 6.0, textarea.height - 6.0)
}

#[test]
fn rows_and_cols_size_a_textarea() {
  let [default, tall, wide, hidden] = inputs(concat!(
    "<textarea></textarea>",
    r#"<textarea rows="4"></textarea>"#,
    r#"<textarea cols="40" rows="0"></textarea>"#,
    r#"<textarea style="overflow: hidden"></textarea>"#,
  ))
  .try_into()
  .unwrap();
  let (default_width, default_height) = content_size(&default);

  // `rows="0"` is invalid, so the default of two rows stands.
  assert_eq!(content_size(&tall).1, default_height * 2.0);
  assert_eq!(content_size(&wide).1, default_height);
  // A textarea that may scroll keeps room for a 15px scrollbar beside its columns.
  assert_within(
    content_size(&wide).0 - 15.0,
    (default_width - 15.0) * 2.0,
    1.0,
  );
  assert_eq!(content_size(&hidden).0, default_width - 15.0);
}

#[test]
fn a_textarea_shows_its_text_with_line_breaks_normalized() {
  let [textarea] = inputs("<textarea>one&#13;&#10;two&#13;three</textarea>")
    .try_into()
    .unwrap();

  assert_eq!(run_texts(&textarea), ["one", "two", "three"]);
}

#[test]
fn a_final_line_break_opens_a_line() {
  let [ending, plain] = inputs("<textarea>a&#10;</textarea><textarea>a</textarea>")
    .try_into()
    .unwrap();

  assert_eq!(editor(&ending).height, editor(&plain).height * 2.0);
}

#[test]
fn a_textarea_clips_its_text_even_when_its_overflow_is_visible() {
  let node = Node::from_html(
    concat!(
      r#"<div style="background-color: white; width: 100px; height: 100px">"#,
      r#"<textarea style="display: block; overflow: visible; height: 20px; padding: 0; "#,
      r#"border: 0; background-color: white; color: black; font: 20px Geist; "#,
      r#"white-space: pre">"#,
      "MMM&#10;MMM&#10;MMM&#10;MMM</textarea></div>",
    ),
    FromHtmlOptions::default(),
  )
  .unwrap();
  let image = takumi::render(
    RenderOptions::builder()
      .viewport(Viewport::new((100, 100)))
      .node(node)
      .fonts(&CONTEXT)
      .build(),
  )
  .unwrap();
  let (pixels, _) = image.as_raw().as_chunks::<4>();
  let inked = |rows: Range<usize>| {
    pixels[rows.start * 100..rows.end * 100]
      .iter()
      .any(|pixel| pixel[..3] != [255, 255, 255])
  };

  assert!(inked(0..20));
  assert!(!inked(20..100));
}

#[test]
fn an_editable_textarea_keeps_its_white_space() {
  let [editable, read_only] = inputs(concat!(
    r#"<textarea style="white-space: normal">a    b</textarea>"#,
    r#"<textarea readonly style="white-space: normal">a    b</textarea>"#,
  ))
  .try_into()
  .unwrap();

  assert_eq!(run_texts(&editable), ["a    b"]);
  assert_eq!(run_texts(&read_only), ["a b"]);
}

#[test]
fn a_text_field_ellipsizes_a_value_wider_than_it() {
  let [input] = inputs(
    r#"<input disabled value="What is Lorem Ipsum? Lorem Ipsum is dummy text" style="width: 80px; text-overflow: ellipsis">"#,
  )
  .try_into()
  .unwrap();
  let texts = run_texts(&input);

  assert!(
    texts.last().is_some_and(|text| text.ends_with('…')),
    "{texts:?}"
  );
  assert!(!texts.concat().contains("dummy text"), "{texts:?}");
}

#[test]
fn a_textarea_built_in_code_shows_the_text_of_its_children() {
  let textarea = Node::container([Node::text("a\n"), Node::text("b")]).with_tag_name("textarea");
  let measured = takumi::measure(
    RenderOptions::builder()
      .viewport(create_test_viewport())
      .node(Node::container([textarea]))
      .stylesheet(StyleSheet::parse_loosy(CSS).into())
      .fonts(&CONTEXT)
      .build(),
  )
  .unwrap();

  assert_eq!(run_texts(&measured.children[0]), ["a", "b"]);
}

#[test]
fn a_textarea_built_in_code_leaves_later_siblings_their_own_style() {
  let textarea = Node::container([Node::text("a"), Node::text("b")]).with_tag_name("textarea");
  let measured = takumi::measure(
    RenderOptions::builder()
      .viewport(create_test_viewport())
      .node(Node::container([
        textarea,
        Node::container([]).with_class_name("after"),
      ]))
      .stylesheet(
        StyleSheet::parse_loosy(&format!("{CSS} .after {{ display: block; width: 37px }}")).into(),
      )
      .fonts(&CONTEXT)
      .build(),
  )
  .unwrap();

  assert_eq!(measured.children[1].width, 37.0);
}

#[test]
fn a_textarea_keeps_its_text_when_a_pseudo_element_generates_content() {
  let textarea = Node::container([Node::text("Hi")]).with_tag_name("textarea");
  let measured = takumi::measure(
    RenderOptions::builder()
      .viewport(create_test_viewport())
      .node(Node::container([textarea]))
      .stylesheet(
        StyleSheet::parse_loosy(&format!("{CSS} textarea::before {{ content: 'x' }}")).into(),
      )
      .fonts(&CONTEXT)
      .build(),
  )
  .unwrap();

  assert_eq!(run_texts(&measured.children[0]), ["Hi"]);
}

#[test]
fn rows_and_cols_past_blinks_bound_take_their_defaults() {
  let [huge, default] = inputs(concat!(
    r#"<textarea rows="2147483648" cols="2147483648"></textarea>"#,
    r#"<textarea></textarea>"#,
  ))
  .try_into()
  .unwrap();

  assert_eq!((huge.width, huge.height), (default.width, default.height));
}

#[test]
fn a_textarea_with_wrap_off_keeps_a_long_line_whole() {
  let [wrapped, unwrapped] = inputs(concat!(
    r#"<textarea cols="5">abc def ghi jkl</textarea>"#,
    r#"<textarea cols="5" wrap="off">abc def ghi jkl</textarea>"#,
  ))
  .try_into()
  .unwrap();

  assert!(run_texts(&wrapped).len() > 1, "{:?}", run_texts(&wrapped));
  assert_eq!(run_texts(&unwrapped), ["abc def ghi jkl"]);
}

#[test]
fn a_textarea_that_may_scroll_makes_room_for_its_scrollbar() {
  let width = |style: &str| {
    measure_html(&format!("<div><textarea style='{style}'></textarea></div>")).children[0].width
  };
  let hidden = width("overflow: hidden");

  for style in ["", "overflow: auto", "overflow: scroll"] {
    assert_eq!(width(style), hidden + 15.0, "{style}");
  }
}

/// Blink's theme sizes a checkbox and radio button, whatever the font size, and `appearance: none`
/// leaves an empty box.
#[test]
fn checkable_controls_take_the_theme_size() {
  let sizes: Vec<_> = inputs(
    r#"<input type="checkbox" style="font-size: 40px; padding: 8px; border: 4px solid">
       <input type="radio">
       <input type="checkbox" style="width: 26px">
       <input type="checkbox" style="appearance: none">"#,
  )
  .iter()
  .map(|input| (input.width, input.height))
  .collect();

  assert_eq!(
    sizes,
    [(13.0, 13.0), (13.0, 13.0), (26.0, 13.0), (0.0, 0.0)]
  );
}

#[test]
fn progress_and_meter_hide_their_content() {
  let boxes = inputs(r#"<progress value="1">50%</progress><meter><b>60%</b></meter>"#);

  assert_eq!(
    boxes
      .iter()
      .map(|control| (control.width, control.height, control.children.len()))
      .collect::<Vec<_>>(),
    [(160.0, 16.0, 0), (80.0, 16.0, 0)]
  );
}

const KEYFRAMES: &str =
  "@keyframes accent { from { accent-color: red } to { accent-color: blue } }";

/// The color at each of `points` of `html` rendered on a white 100px square.
fn colors<const N: usize>(html: &str, time_ms: u64, points: [(usize, usize); N]) -> [[u8; 3]; N] {
  let html =
    format!(r#"<div style="background-color: white; width: 200px; height: 100px">{html}</div>"#);
  let image = takumi::render(
    RenderOptions::builder()
      .viewport(Viewport::new((200, 100)))
      .node(Node::from_html(&html, FromHtmlOptions::default()).unwrap())
      .stylesheet(StyleSheet::parse_loosy(KEYFRAMES).into())
      .time_ms(time_ms)
      .fonts(&CONTEXT)
      .build(),
  )
  .unwrap();
  let (pixels, _) = image.as_raw().as_chunks::<4>();

  points.map(|(x, y)| {
    let [red, green, blue, _] = pixels[y * 200 + x];

    [red, green, blue]
  })
}

/// A checkbox or radio button of `attributes` in the top left corner.
fn corner_control(kind: &str, attributes: &str, style: &str) -> String {
  format!(
    r#"<input type="{kind}" {attributes} style="display: block; margin: 0; width: 13px; height: 13px; {style}">"#
  )
}

const WHITE: [u8; 3] = [255, 255, 255];
const ACCENT: [u8; 3] = [0, 117, 255];
const BORDER: [u8; 3] = [118, 118, 118];

#[test]
fn a_radio_group_paints_one_dot() {
  let radio = corner_control("radio", "name=a checked", "");
  let grouped = format!("{radio}{radio}");
  let apart = format!("<form>{radio}</form>{radio}");
  let centers = [(6, 6), (6, 19)];

  assert_eq!(colors(&grouped, 0, centers), [WHITE, ACCENT]);
  assert_eq!(colors(&apart, 0, centers), [ACCENT, ACCENT]);
}

/// Blink makes a themed control atomic, and sizes it in a flex or grid container too.
#[test]
fn a_themed_control_keeps_its_size_whatever_its_display() {
  for display in ["inline", "inline-flex", "inline-grid", "table-cell"] {
    let boxes = inputs(&format!(
      r#"<input type="checkbox" style="display: {display}">"#
    ));

    assert_eq!((boxes[0].width, boxes[0].height), (13.0, 13.0), "{display}");
  }

  let bar = inputs(r#"<progress style="display: inline"></progress>"#);

  assert_eq!((bar[0].width, bar[0].height), (160.0, 16.0));
}

#[test]
fn a_checkbox_shadow_stays_square() {
  let checkbox = corner_control(
    "checkbox",
    "",
    "margin: 10px; border-radius: 50%; box-shadow: 0 0 0 3px red",
  );

  assert_eq!(colors(&checkbox, 0, [(8, 8)]), [[255, 0, 0]]);
}

#[test]
fn a_translucent_accent_color_paints_over_white() {
  let checkbox = corner_control(
    "checkbox",
    "checked",
    "accent-color: rgb(255 0 0 / 50%); background-color: blue",
  );

  assert_eq!(colors(&checkbox, 0, [(2, 2)]), [[255, 127, 127]]);
}

#[test]
fn an_unchecked_control_keeps_the_light_palette() {
  for kind in ["checkbox", "radio"] {
    let control = corner_control(kind, "", "accent-color: yellow");

    assert_eq!(colors(&control, 0, [(6, 6)]), [WHITE], "{kind}");
  }
}

#[test]
fn a_box_of_two_pixels_is_a_square_of_its_border_color() {
  for kind in ["checkbox", "radio"] {
    for (attributes, color) in [("", BORDER), ("checked", ACCENT)] {
      let control = corner_control(kind, attributes, "width: 2px; height: 2px");

      assert_eq!(
        colors(&control, 0, [(0, 0), (1, 1)]),
        [color; 2],
        "{kind} {attributes}"
      );
    }
  }
}

#[test]
fn a_value_under_a_pixel_wide_paints_no_bar() {
  let bar = |value| {
    let html = format!(r#"<progress value="{value}" style="display: block"></progress>"#);

    colors(&html, 0, [(1, 8)])
  };

  assert_eq!(bar("0.001"), bar("0"));
  assert_ne!(bar("0.007"), bar("0"));
}

#[test]
fn accent_color_animates_between_colors() {
  let html = corner_control("checkbox", "checked", "animation: accent 1s linear both");

  assert_eq!(colors(&html, 250, [(2, 2)]), [[191, 0, 64]]);
}

#[test]
fn an_arbitrary_auto_restores_the_theme_accent() {
  let checkbox = corner_control("checkbox", r#"checked tw="accent-[auto]""#, "");
  let html = format!(r#"<div style="accent-color: red">{checkbox}</div>"#);

  assert_eq!(colors(&html, 0, [(2, 2)]), [ACCENT]);
}
