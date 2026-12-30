use std::{slice, thread};

use takumi::{
  measure,
  prelude::{Length::*, *},
};

use crate::test_utils::{CONTEXT, create_test_viewport};

const STACK_OVERFLOW_DEPTH: usize = 200;

fn make_text_node(text: String) -> Node {
  Node::text(text).with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::font_size(Px(20.0).into()))
      .with(StyleDeclaration::font_weight(FontWeight::from(600.0)))
      .with(StyleDeclaration::color(ColorInput::from(Color([
        35, 35, 35, 255,
      ])))),
  )
}

fn iterative_nesting_node(depth: usize) -> Node {
  let mut current_node = make_text_node("Deep".to_string());

  for _ in 0..depth {
    current_node = Node::container([current_node]);
  }

  current_node
}

#[test]
fn deep_nesting_stack_overflow() {
  let options = RenderOptions::builder()
    .viewport(create_test_viewport())
    .node(iterative_nesting_node(STACK_OVERFLOW_DEPTH))
    .fonts(&CONTEXT)
    .build();

  let measured = measure(options).unwrap();

  assert!(measured.width > 0.0);
}

/// The render worker stack is sized for optimized builds.
#[test]
#[cfg_attr(debug_assertions, ignore = "run with --release")]
fn renders_at_the_depth_limit() {
  thread::Builder::new()
    .stack_size(RENDER_STACK_SIZE)
    .spawn(|| {
      let render = |html: &str| {
        let node = Node::from_html(html, FromHtmlOptions::default()).unwrap();
        let options = RenderOptions::builder()
          .viewport(Viewport::new((32, 32)))
          .node(node)
          .fonts(&CONTEXT)
          .build();
        takumi::render(options).unwrap();
      };
      let boxes: Vec<_> = include_str!("nesting.txt").lines().collect();
      for kinds in boxes.iter().map(slice::from_ref).chain([boxes.as_slice()]) {
        let mut html = String::from("x");
        for kind in kinds.iter().cycle().take(DEFAULT_MAX_DEPTH - 1) {
          html = kind.replace("{}", &html);
        }
        render(&html);
      }
      let groups = DEFAULT_MAX_DEPTH - 2;
      render(&format!(
        "<svg width='32' height='32'>{}<rect width='8' height='8'/>{}</svg>",
        "<g>".repeat(groups),
        "</g>".repeat(groups)
      ));
    })
    .unwrap()
    .join()
    .unwrap();
}
