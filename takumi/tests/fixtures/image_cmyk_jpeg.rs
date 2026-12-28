use takumi::prelude::{Length::*, *};

use crate::test_utils::run_fixture_test;

/// The same patches as a CMYK and as a YCCK JPEG, over a backdrop that shows any transparency.
#[test]
fn style_image_cmyk_and_ycck_jpeg() {
  let picture = |bytes: &'static [u8]| {
    Node::image(ImageData {
      src: ImageSourceInput::Buffer(bytes.into()),
      width: None,
      height: None,
    })
    .with_style(Style::default().with(StyleDeclaration::margin_bottom(Px(24.0))))
  };

  let node = Node::container([
    picture(include_bytes!("../../../assets/images/cmyk.jpg")),
    picture(include_bytes!("../../../assets/images/ycck.jpg")),
  ])
  .with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::flex_direction(FlexDirection::Column))
      .with(StyleDeclaration::align_items(AlignItems::FlexStart))
      .with(StyleDeclaration::width(Percentage(100.0)))
      .with(StyleDeclaration::height(Percentage(100.0)))
      .with(StyleDeclaration::padding_top(Px(24.0)))
      .with(StyleDeclaration::padding_left(Px(24.0)))
      .with(StyleDeclaration::background_color(ColorInput::Value(
        Color([200, 120, 200, 255]).into(),
      ))),
  );

  run_fixture_test(node, "style_image_cmyk_and_ycck_jpeg");
}
