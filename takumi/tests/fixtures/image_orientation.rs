use takumi::prelude::{Length::*, *};

use crate::test_utils::run_fixture_test;

/// One upright picture, stored once per EXIF orientation as a JPEG and turned as a PNG and a WebP.
const PICTURES: [&[u8]; 10] = [
  include_bytes!("../../../assets/images/orientation/1.jpg"),
  include_bytes!("../../../assets/images/orientation/2.jpg"),
  include_bytes!("../../../assets/images/orientation/3.jpg"),
  include_bytes!("../../../assets/images/orientation/4.jpg"),
  include_bytes!("../../../assets/images/orientation/5.jpg"),
  include_bytes!("../../../assets/images/orientation/6.jpg"),
  include_bytes!("../../../assets/images/orientation/7.jpg"),
  include_bytes!("../../../assets/images/orientation/8.jpg"),
  include_bytes!("../../../assets/images/orientation/6.png"),
  include_bytes!("../../../assets/images/orientation/6.webp"),
];

fn picture(bytes: &[u8], style: Style) -> Node {
  Node::image(ImageData {
    src: ImageSourceInput::Buffer(bytes.into()),
    width: None,
    height: None,
  })
  .with_style(style)
}

/// Every picture reads upright, at its natural size in the top row and scaled down below.
#[test]
fn style_image_orientation_from_exif() {
  let row = |style: Style| {
    Node::container(PICTURES.map(|bytes| {
      picture(
        bytes,
        style.clone().with(StyleDeclaration::margin_right(Px(16.0))),
      )
    }))
    .with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::Flex))
        .with(StyleDeclaration::align_items(AlignItems::FlexStart)),
    )
  };

  let node = Node::container([
    row(Style::default()),
    row(Style::default().with(StyleDeclaration::width(Px(48.0)))),
  ])
  .with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::flex_direction(FlexDirection::Column))
      .with(StyleDeclaration::width(Percentage(100.0)))
      .with(StyleDeclaration::height(Percentage(100.0)))
      .with(StyleDeclaration::padding_top(Px(24.0)))
      .with(StyleDeclaration::padding_left(Px(24.0)))
      .with(StyleDeclaration::background_color(ColorInput::Value(
        Color([255, 255, 255, 255]).into(),
      ))),
  );

  run_fixture_test(node, "style_image_orientation_from_exif");
}
