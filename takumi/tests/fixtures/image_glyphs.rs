use takumi::{
  prelude::*,
  unstable::base::resources::{
    image_buffer::ImageBuffer,
    image_glyphs::{MAX_CLUSTER_CHARS, MAX_IMAGE_GLYPHS},
  },
};

use crate::test_utils::{CONTEXT, create_test_viewport, generated_path};

/// A `size` square PNG in `color` with a white inner square, so its scale and placement show.
fn tile(size: u32, color: [u8; 4]) -> Vec<u8> {
  let inset = size / 4;
  let raw = (0..size * size)
    .flat_map(|index| {
      let (x, y) = (index % size, index / size);
      let inner = (inset..size - inset).contains(&x) && (inset..size - inset).contains(&y);

      if inner { [255; 4] } else { color }
    })
    .collect();

  ImageBuffer::from_rgba_bytes(raw, size, size)
    .and_then(|image| image.encode_png())
    .expect("encodes")
}

/// Each cluster draws its image as one em: a single codepoint, a ZWJ sequence that joins into
/// one glyph, and a wide image whose advance follows its aspect ratio, all on the text's baseline.
#[test]
fn image_glyphs() {
  let mut glyphs = ImageGlyphs::default();

  glyphs.insert("😀", tile(64, [245, 158, 11, 255])).unwrap();
  glyphs
    .insert("👨\u{200D}👩\u{200D}👧", tile(64, [59, 130, 246, 255]))
    .unwrap();
  glyphs.insert("★", tile(32, [236, 72, 153, 255])).unwrap();

  let mut fonts = CONTEXT.clone();

  fonts
    .register(FontResource::new(glyphs.to_font()))
    .expect("registers");

  let node =
    Node::container([
      Node::text("Hi 😀 family 👨\u{200D}👩\u{200D}👧 star ★".to_string()).with_style(Style::from(
        StyleDeclarationBlock::parse_loosy(&format!(
          "font-size: 72px; font-family: Geist, \"{IMAGE_GLYPHS_FAMILY}\"; color: #111"
        )),
      )),
    ])
    .with_tw(
      "flex w-full h-full items-center justify-center bg-white"
        .parse()
        .unwrap(),
    );
  let image = takumi::render(
    RenderOptions::builder()
      .viewport(create_test_viewport())
      .node(node)
      .fonts(&fonts)
      .build(),
  )
  .unwrap();
  let mut encoded = Vec::new();

  takumi::write_image(&image, &mut encoded, OutputFormat::Png).unwrap();
  std::fs::write(generated_path("image_glyphs.png"), &encoded).unwrap();

  let colored = |color: [u8; 3]| {
    image
      .as_raw()
      .as_chunks::<4>()
      .0
      .iter()
      .filter(|pixel| pixel[..3] == color)
      .count()
  };

  assert!(
    colored([245, 158, 11]) > 1000,
    "the single-codepoint image draws"
  );
  assert!(
    colored([59, 130, 246]) > 1000,
    "the ZWJ sequence draws as one image"
  );
  assert!(
    colored([236, 72, 153]) > 1000,
    "the 32px image scales to the em"
  );
}

/// Renders `text` at 64px with `glyphs` as the only fallback past Geist.
fn render_with(glyphs: &ImageGlyphs, text: &str) -> Vec<u8> {
  let mut fonts = CONTEXT.clone();

  fonts
    .register(FontResource::new(glyphs.to_font()))
    .expect("registers");

  let node = Node::container([Node::text(text.to_string()).with_style(Style::from(
    StyleDeclarationBlock::parse_loosy(&format!(
      "font-size: 64px; font-family: Geist, \"{IMAGE_GLYPHS_FAMILY}\""
    )),
  ))]);

  takumi::render(
    RenderOptions::builder()
      .viewport(Viewport::new((800, 200)))
      .node(node)
      .fonts(&fonts)
      .build(),
  )
  .unwrap()
  .into_raw()
}

/// The fullest font draws the last of its longest clusters, which its ligature reaches past every
/// other.
#[test]
fn image_glyphs_draw_the_last_cluster_of_the_fullest_font() {
  let mut glyphs = ImageGlyphs::default();
  let mut next = 0xF0000u32;
  let mut last = String::new();

  for index in 0..MAX_IMAGE_GLYPHS {
    last = (0..MAX_CLUSTER_CHARS)
      .map(|_| {
        next += 1;
        char::from_u32(next).unwrap()
      })
      .collect();
    let color = if index + 1 == MAX_IMAGE_GLYPHS {
      [0, 200, 0, 255]
    } else {
      [200, 0, 0, 255]
    };

    glyphs.insert(&last, tile(8, color)).unwrap();
  }

  let pixels = render_with(&glyphs, &last);

  assert!(
    pixels
      .as_chunks::<4>()
      .0
      .iter()
      .any(|pixel| pixel[..3] == [0, 200, 0])
  );
  assert!(
    !pixels
      .as_chunks::<4>()
      .0
      .iter()
      .any(|pixel| pixel[..3] == [200, 0, 0])
  );
}

/// A PNG whose header parses but whose data does not draws nothing, without failing the render.
#[test]
fn image_glyphs_skip_a_png_that_does_not_decode() {
  let mut glyphs = ImageGlyphs::default();
  let mut broken = tile(8, [0, 0, 255, 255]);

  broken.truncate(40);
  glyphs.insert("★", broken).unwrap();

  let pixels = render_with(&glyphs, "a★b");

  assert!(
    !pixels
      .as_chunks::<4>()
      .0
      .iter()
      .any(|pixel| pixel[..3] == [0, 0, 255])
  );
}

/// A codepoint that only appears inside another font's cluster falls back past that font on its
/// own, while the whole cluster still draws its image there.
#[test]
fn image_glyphs_leave_an_unjoined_component_to_the_next_font() {
  let man = "\u{1F468}";
  let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
  let mut families = ImageGlyphs::default();
  let mut people = ImageGlyphs::default();

  families.insert(family, tile(8, [0, 0, 200, 255])).unwrap();
  people.insert(man, tile(8, [0, 200, 0, 255])).unwrap();

  let mut fonts = CONTEXT.clone();

  fonts
    .register(FontResource::new(families.to_font()))
    .expect("registers");
  fonts
    .register(
      FontResource::new(people.to_font()).override_info(FontOverride {
        family_name: Some("People".into()),
        ..FontOverride::default()
      }),
    )
    .expect("registers");

  let draw = |text: &str| {
    let node = Node::container([Node::text(text.to_string()).with_style(Style::from(
      StyleDeclarationBlock::parse_loosy(&format!(
        "font-size: 64px; font-family: Geist, \"{IMAGE_GLYPHS_FAMILY}\", People"
      )),
    ))]);

    takumi::render(
      RenderOptions::builder()
        .viewport(Viewport::new((400, 200)))
        .node(node)
        .fonts(&fonts)
        .build(),
    )
    .unwrap()
    .into_raw()
  };
  let has = |pixels: &[u8], color: [u8; 3]| {
    pixels
      .as_chunks::<4>()
      .0
      .iter()
      .any(|pixel| pixel[..3] == color)
  };
  let alone = draw(man);
  let joined = draw(family);

  assert!(has(&alone, [0, 200, 0]), "the lone codepoint falls back");
  assert!(
    has(&joined, [0, 0, 200]),
    "the cluster still draws its image"
  );
  assert!(
    !has(&joined, [0, 200, 0]),
    "the joined codepoint does not fall back"
  );
}
