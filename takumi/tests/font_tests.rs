use std::{assert_matches, fs, sync::Arc, time::Instant};

use takumi::{prelude::*, render, render_svg};

use crate::test_utils::{rasterize_svg, repo_base_path, write_goldens};

fn read_font(path: &str) -> Vec<u8> {
  fs::read(repo_base_path("assets/fonts").join(path)).unwrap()
}

const LATIN: UnicodeRange = UnicodeRange::new(0x0000, 0x00FF);
const LATIN_EXTENDED: UnicodeRange = UnicodeRange::new(0x0100, 0x024F);
const CYRILLIC: UnicodeRange = UnicodeRange::new(0x0400, 0x04FF);
const DEVANAGARI: UnicodeRange = UnicodeRange::new(0x0900, 0x097F);

/// Registers `path` under `family`, serving only `range`, as one `@font-face` subset would.
fn register_subset(fonts: &mut Fonts, path: &str, family: &str, range: UnicodeRange) {
  fonts
    .register(
      FontResource::new(read_font(path))
        .override_info(FontOverride {
          family_name: Some(family.into()),
          ..Default::default()
        })
        .generic_family(GenericFamily::SANS_SERIF)
        .unicode_range(UnicodeRangeSet::from_iter([range])),
    )
    .unwrap();
}

fn render_devanagari(fonts: &Fonts, family: &str) -> Bitmap {
  let node = Node::text("नमस्ते".to_string()).with_style(
    Style::default()
      .with(StyleDeclaration::font_size(FontSize::Length(Length::Px(
        72.0,
      ))))
      .with(StyleDeclaration::font_family(
        FontFamily::from_css_str(family).unwrap(),
      )),
  );

  render(
    RenderOptions::builder()
      .viewport(Viewport::new((400, 140)))
      .node(node)
      .fonts(fonts)
      .build(),
  )
  .unwrap()
}

fn inked_pixels(bitmap: &Bitmap) -> u32 {
  let (pixels, _) = bitmap.as_raw().as_chunks::<4>();

  pixels.iter().filter(|p| p[3] > 0).count() as u32
}

fn pixel_diff(a: &Bitmap, b: &Bitmap) -> u32 {
  let (a_pixels, _) = a.as_raw().as_chunks::<4>();
  let (b_pixels, _) = b.as_raw().as_chunks::<4>();

  a_pixels
    .iter()
    .zip(b_pixels)
    .filter(|(x, y)| x != y)
    .count() as u32
}

/// Two logical families, each with its OWN Devanagari subset, must route per family:
/// `font-family: Alpha` shapes with Alpha's Devanagari (Noto), `Beta` with Beta's
/// (Poppins). The pre-fix global fallback bucket was family-blind and gave both the same.
#[test]
fn subsets_route_per_family() {
  let mut fonts = Fonts::default();
  register_subset(&mut fonts, "geist/Geist[wght].woff2", "Alpha", LATIN);
  register_subset(
    &mut fonts,
    "noto-sans/noto-sans-devanagari-v30-devanagari-regular.woff2",
    "Alpha",
    DEVANAGARI,
  );
  register_subset(
    &mut fonts,
    "archivo/Archivo-VariableFont_wdth,wght.ttf",
    "Beta",
    LATIN,
  );
  register_subset(
    &mut fonts,
    "poppins/poppins-v24-devanagari_latin-regular.woff2",
    "Beta",
    DEVANAGARI,
  );

  let alpha = render_devanagari(&fonts, "Alpha");
  let beta = render_devanagari(&fonts, "Beta");

  assert!(inked_pixels(&alpha) > 500, "Alpha must render real glyphs");
  assert!(inked_pixels(&beta) > 500, "Beta must render real glyphs");
  assert!(
    pixel_diff(&alpha, &beta) > 1000,
    "per-family routing: Alpha (Noto) and Beta (Poppins) Devanagari must differ"
  );
}

#[test]
fn test_ttc_font_loading() {
  let mut context = Fonts::default();

  assert!(
    context
      .register(FontResource::new(read_font("ubuntu/Ubuntu.ttc")))
      .is_ok()
  );
}

#[test]
fn test_invalid_format_detection() {
  let invalid_data = vec![0x00, 0x01, 0x02, 0x03];
  let mut context = Fonts::default();

  let result = context.register(FontResource::new(invalid_data));
  assert_matches!(result, Err(FontError::UnsupportedFormat));
}

#[test]
fn test_empty_data() {
  let empty_data = Vec::<u8>::new();
  let mut context = Fonts::default();

  let result = context.register(FontResource::new(empty_data));
  assert_matches!(result, Err(FontError::UnsupportedFormat));
}

#[test]
fn test_too_short_data() {
  let short_data = vec![0x00, 0x01, 0x00];
  let mut context = Fonts::default();

  let result = context.register(FontResource::new(short_data));
  assert_matches!(result, Err(FontError::UnsupportedFormat));
}

/// Pixels at or below row 100 that are opaque red.
fn red_rows_below_100(pixels: &[[u8; 4]], width: usize) -> usize {
  pixels
    .iter()
    .enumerate()
    .filter(|(index, pixel)| {
      index / width >= 100 && pixel[0] > 200 && pixel[1] < 50 && pixel[3] > 200
    })
    .count()
}

#[test]
fn a_bitmap_glyph_casts_a_text_shadow() {
  let mut fonts = Fonts::default();

  fonts
    .register(FontResource::new(read_font("noto-sans/NotoColorEmoji.ttf")))
    .unwrap();

  let node = Node::text("😀".to_string()).with_class_name("emoji");
  let stylesheet: Arc<StyleSheet> = StyleSheet::parse(
    ".emoji { font-size: 64px; line-height: 1; text-shadow: 0 100px 0 rgb(255, 0, 0); }",
  )
  .unwrap()
  .into();
  let viewport = Viewport::new((120, 200));
  let bitmap = render(
    RenderOptions::builder()
      .viewport(viewport)
      .node(node.clone())
      .fonts(&fonts)
      .stylesheet(stylesheet.clone())
      .build(),
  )
  .unwrap();
  let svg = render_svg(
    SvgOptions::builder()
      .viewport(viewport)
      .node(node)
      .fonts(&fonts)
      .stylesheet(stylesheet)
      .build(),
  )
  .unwrap();
  let rasterized = rasterize_svg(svg, 120, 200);
  let raster = red_rows_below_100(bitmap.as_raw().as_chunks::<4>().0, 120);
  let vector = red_rows_below_100(rasterized.as_raw().as_chunks::<4>().0, 120);

  assert!(
    raster > 500,
    "the raster emoji casts no shadow: {raster} red pixels"
  );
  assert!(
    vector > 500,
    "the SVG emoji casts no shadow: {vector} red pixels"
  );
}

#[test]
fn an_off_canvas_bitmap_glyph_blurs_its_shadow_onto_the_canvas() {
  let mut fonts = Fonts::default();

  fonts
    .register(FontResource::new(read_font("noto-sans/NotoColorEmoji.ttf")))
    .unwrap();

  let paint = |shadow: &str| {
    let stylesheet: Arc<StyleSheet> = StyleSheet::parse(&format!(
      ".emoji {{ font-size: 64px; line-height: 1; text-shadow: {shadow}; }}"
    ))
    .unwrap()
    .into();

    render(
      RenderOptions::builder()
        .viewport(Viewport::new((120, 80)))
        .node(Node::text("😀".to_string()).with_class_name("emoji"))
        .fonts(&fonts)
        .stylesheet(stylesheet)
        .build(),
    )
    .unwrap()
  };
  let shadowed = paint("-72px 0 16px rgb(255, 0, 0)");
  let plain = paint("none");
  let changed = shadowed
    .as_raw()
    .as_chunks::<4>()
    .0
    .iter()
    .zip(plain.as_raw().as_chunks::<4>().0)
    .filter(|(shadowed, plain)| shadowed != plain)
    .count();

  assert!(
    changed > 500,
    "the shadow loses its off-canvas part before the blur: {changed} pixels"
  );
}

/// A 136 by 128 emoji keeps its pixels for the size it lands at on the canvas, not all of them.
#[test]
fn an_emoji_is_kept_at_the_size_it_is_drawn() {
  let mut fonts = Fonts::default();

  fonts
    .register(FontResource::new(read_font("noto-sans/NotoColorEmoji.ttf")))
    .unwrap();

  let kept = |transform: &str| {
    let cache = Cache::default();
    let stylesheet: Arc<StyleSheet> = StyleSheet::parse(&format!(
      ".emoji {{ font-size: 16px; line-height: 1; transform: {transform}; }}"
    ))
    .unwrap()
    .into();

    render(
      RenderOptions::builder()
        .viewport(Viewport::new((160, 160)))
        .node(Node::text("😀".to_string()).with_class_name("emoji"))
        .fonts(&fonts)
        .stylesheet(stylesheet)
        .cache(cache.clone())
        .build(),
    )
    .unwrap();
    cache.stats().glyphs.current
  };
  let whole = 136 * 128 * 4;

  assert!(kept("none") < whole / 8, "{}", kept("none"));
  assert!(kept("scale(8)") >= whole, "{}", kept("scale(8)"));
}

/// `font` with a damaged picture for each of its glyphs in an `sbix` table.
fn with_damaged_pictures(font: &[u8]) -> Vec<u8> {
  // The start of a PNG of 32 by 32 pixels, whose image data is missing.
  const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0 \0\0\0 \x08\x06\0\0\0szz\xf4";

  let count = usize::from(u16::from_be_bytes([font[4], font[5]]));
  let mut tables: Vec<([u8; 4], &[u8])> = font[12..12 + 16 * count]
    .as_chunks::<16>()
    .0
    .iter()
    .map(|record| {
      let [offset, length] =
        [8, 12].map(|at| u32::from_be_bytes(*record[at..].first_chunk().unwrap()) as usize);

      (
        *record.first_chunk().unwrap(),
        &font[offset..offset + length],
      )
    })
    .collect();
  let maxp = tables.iter().find(|(tag, _)| tag == b"maxp").unwrap().1;
  let glyphs = u32::from(u16::from_be_bytes([maxp[4], maxp[5]]));
  let picture = [&[0; 4], b"png ", PNG].concat();
  let first = 4 + 4 * (glyphs + 1);
  let mut sbix = [0, 1, 0, 1, 0, 0, 0, 1, 0, 0, 0, 12, 0, 32, 0, 72].to_vec();

  for glyph in 0..=glyphs {
    sbix.extend((first + glyph * picture.len() as u32).to_be_bytes());
  }
  sbix.extend(picture.repeat(glyphs as usize));
  tables.push((*b"sbix", &sbix));
  tables.sort_by_key(|&(tag, _)| tag);

  let mut out = [&font[..4], &(tables.len() as u16).to_be_bytes(), &[0; 6]].concat();
  let mut data = Vec::new();

  for (tag, table) in &tables {
    let offset = (12 + 16 * tables.len() + data.len()) as u32;

    out.extend(
      [
        *tag,
        [0; 4],
        offset.to_be_bytes(),
        (table.len() as u32).to_be_bytes(),
      ]
      .concat(),
    );
    data.extend_from_slice(table);
    data.resize(data.len().next_multiple_of(4), 0);
  }
  out.extend(data);
  out
}

#[test]
fn a_glyph_whose_picture_is_damaged_draws_its_outline() {
  let plain = read_font("archivo/Archivo-VariableFont_wdth,wght.ttf");
  let damaged = with_damaged_pictures(&plain);
  let [plain, damaged] = [plain, damaged].map(|font| {
    let mut fonts = Fonts::default();

    fonts.register(FontResource::new(font)).unwrap();

    let options = || {
      RenderOptions::builder()
        .viewport(Viewport::new((120, 40)))
        .node(Node::text("Aa".to_string()))
        .fonts(&fonts)
        .cache(Cache::default())
        .build()
    };

    (
      render(options()).unwrap().as_raw().to_vec(),
      render_svg(options()).unwrap(),
    )
  });

  assert!(plain.0.iter().any(|&channel| channel != 0));
  assert!(plain == damaged);
}

/// Unregistering a family removes every subset of it, so it renders as an unknown family does,
/// and registering it again brings it back.
#[test]
fn unregister_removes_every_subset() {
  let mut fonts = Fonts::default();
  register_subset(&mut fonts, "geist/Geist[wght].woff2", "Alpha", LATIN);
  register_subset(
    &mut fonts,
    "noto-sans/noto-sans-devanagari-v30-devanagari-regular.woff2",
    "Alpha",
    DEVANAGARI,
  );
  register_subset(
    &mut fonts,
    "poppins/poppins-v24-devanagari_latin-regular.woff2",
    "Beta",
    DEVANAGARI,
  );

  let registered = render_devanagari(&fonts, "Alpha");

  assert!(
    fonts.unregister_family("alpha"),
    "family names match without case"
  );
  assert!(
    !fonts.unregister_family("Alpha"),
    "a removed family has nothing left"
  );

  let removed = render_devanagari(&fonts, "Alpha");

  assert_eq!(pixel_diff(&removed, &render_devanagari(&fonts, "Gamma")), 0);
  assert!(pixel_diff(&registered, &removed) > 1000);

  register_subset(&mut fonts, "geist/Geist[wght].woff2", "Alpha", LATIN);
  register_subset(
    &mut fonts,
    "noto-sans/noto-sans-devanagari-v30-devanagari-regular.woff2",
    "Alpha",
    DEVANAGARI,
  );

  assert_eq!(
    pixel_diff(&render_devanagari(&fonts, "Alpha"), &registered),
    0
  );
}

const REREGISTERED_SIZE: (u32, u32) = (360, 180);

fn reregistered_fonts() -> Fonts {
  let mut fonts = Fonts::default();
  let regular = read_font("poppins/poppins-v24-devanagari_latin-regular.woff2");

  for (family, weight, style) in [
    ("Alpha", None, None),
    ("Beta", Some(400.0), None),
    ("Beta", Some(700.0), None),
    ("Beta", None, Some(FontStyle::italic())),
  ] {
    fonts
      .register(
        FontResource::new(regular.clone()).override_info(FontOverride {
          family_name: Some(family.into()),
          weight,
          style,
          ..Default::default()
        }),
      )
      .unwrap();
  }

  fonts
}

fn render_reregistered(fonts: &Fonts, declaration: &str) -> Bitmap {
  let html = format!(
    r#"<div style="display: flex; width: 360px; height: 180px; background-color: white; color: black; font-size: 48px; {declaration}">Ticket 7</div>"#
  );

  render(
    RenderOptions::builder()
      .viewport(Viewport::new(REREGISTERED_SIZE))
      .node(Node::from_html(&html, FromHtmlOptions::default()).unwrap())
      .fonts(fonts)
      .build(),
  )
  .unwrap()
}

/// One file registered under other families, weights and styles draws unsynthesized in each.
#[test]
fn a_font_registered_again_under_other_descriptors_keeps_each_face() {
  let fonts = reregistered_fonts();
  let alpha = render_reregistered(&fonts, "font-family: Alpha");

  for declaration in [
    "font-family: Beta",
    "font-family: Beta; font-weight: 700",
    "font-family: Beta; font-style: italic",
  ] {
    assert_eq!(
      pixel_diff(&render_reregistered(&fonts, declaration), &alpha),
      0,
      "{declaration}"
    );
  }

  let rows = [
    "font-family: Alpha",
    "font-family: Beta; font-weight: 700",
    "font-family: Beta; font-style: italic",
  ]
  .map(|declaration| format!(r#"<span style="{declaration}">Ticket 7</span>"#))
  .join("");
  let html = format!(
    r#"<div style="display: flex; flex-direction: column; width: 360px; height: 180px; background-color: white; color: black; font-size: 40px">{rows}</div>"#
  );

  write_goldens(
    RenderOptions::builder()
      .viewport(Viewport::new(REREGISTERED_SIZE))
      .node(Node::from_html(&html, FromHtmlOptions::default()).unwrap())
      .fonts(&fonts)
      .build(),
    "font_registered_again_under_other_descriptors",
  )
  .unwrap();
}

#[test]
fn uncovered_characters_names_each_character_no_font_draws_once() {
  let uncovered = |text: &str| {
    takumi::uncovered_characters(
      RenderOptions::builder()
        .viewport(Viewport::new((400, 200)))
        .node(Node::container([
          Node::text(text.to_string()),
          Node::text(text.to_string()),
        ]))
        .fonts(&crate::test_utils::CONTEXT)
        .build(),
    )
    .unwrap()
  };

  assert!(uncovered("Plain Latin text, with punctuation.").is_empty());
  // Tibetan, which no test font draws.
  assert_eq!(
    uncovered("Hi \u{0F40}\u{0F41}\u{0F40}"),
    ['\u{0F40}', '\u{0F41}']
  );
}

/// A WOFF file and a WOFF2 collection with transformed horizontal metrics.
#[cfg(any(feature = "woff", feature = "woff2"))]
#[test]
fn a_woff_face_draws_the_same_glyphs_as_its_sfnt() {
  let draw = |data: &[u8]| {
    let mut fonts = Fonts::default();
    fonts.register(FontResource::new(data)).unwrap();
    let options = RenderOptions::builder()
      .viewport(Viewport::new((160, 48)))
      .node(Node::text("Geist 0123".to_owned()))
      .fonts(&fonts)
      .build();
    render(options).unwrap()
  };
  let plain = draw(&read_font("geist/geist-latin-wght-300-800.ttf"));
  assert!(inked_pixels(&plain) > 0);
  #[cfg(feature = "woff")]
  assert_eq!(
    pixel_diff(
      &plain,
      &draw(include_bytes!("fixtures/fonts/geist-latin.woff"))
    ),
    0
  );
  #[cfg(feature = "woff2")]
  assert_eq!(
    pixel_diff(
      &plain,
      &draw(include_bytes!("fixtures/fonts/geist-collection.woff2"))
    ),
    0
  );
}

/// A family registered under the name of a system font draws before it, and the system font
/// still draws what the family lacks.
#[test]
fn a_registered_family_draws_before_a_last_resort_font_of_its_name() {
  let mut fonts =
    Fonts::with_system_fonts([
      FontResource::new(read_font("geist/geist-latin-wght-300-800.ttf")).override_info(
        FontOverride {
          family_name: Some("Geist".into()),
          ..Default::default()
        },
      ),
    ])
    .unwrap();
  register_subset(
    &mut fonts,
    "geist/Geist[wght].woff2",
    "Geist",
    LATIN_EXTENDED,
  );
  register_subset(&mut fonts, "geist/Geist[wght].woff2", "Geist", CYRILLIC);

  let rows = ["Hi", "Łódź", "Файли"]
    .map(|text| format!("<span>{text}</span>"))
    .join("");
  let html = format!(
    r#"<div style="display: flex; flex-direction: column; width: 240px; height: 180px; background-color: white; color: black; font-family: Geist; font-size: 40px">{rows}</div>"#
  );
  let options = || {
    RenderOptions::builder()
      .viewport(Viewport::new((240, 180)))
      .node(Node::from_html(&html, FromHtmlOptions::default()).unwrap())
      .fonts(&fonts)
      .build()
  };
  let uncovered = takumi::uncovered_characters(options()).unwrap();

  assert!(uncovered.is_empty(), "no font drew {uncovered:?}");

  write_goldens(options(), "font_registered_before_last_resort").unwrap();
}

/// A line end whose last safe break lies past the break once reshaped a reversed range and panicked.
#[test]
fn test_render_last_safe_break_past_the_line_break_does_not_panic() {
  let mut fonts = Fonts::default();

  fonts
    .register(FontResource::new(read_font(
      "geist/geist-latin-wght-300-800.ttf",
    )))
    .unwrap();

  let html = "\u{640}kc\u{640}-<U>-<\u{1}\u{4}\u{640}-<U";
  let options = RenderOptions::builder()
    .viewport(Viewport::new((96, 64)))
    .node(Node::from_html(html, FromHtmlOptions::default()).unwrap())
    .fonts(&fonts)
    .build();

  render(options).unwrap();
}

/// Fonts whose `morx` state tables claim billions of classes, found by fuzzing, render promptly in
/// takumi's build, which leaves the AAT tables out. The fork's own
/// `class_count_is_bounded_by_the_state_array` covers the bound for builds with `aat` on.
#[test]
fn fuzzed_morx_fonts_render_promptly() {
  for name in ["morx-class-count-1.bin", "morx-class-count-2.bin"] {
    let bytes = fs::read(repo_base_path(&format!(
      "takumi/tests/fixtures/fonts/{name}"
    )))
    .unwrap();
    let mut fonts = Fonts::default();
    let Ok(families) = fonts.register(FontResource::new(bytes)) else {
      continue;
    };
    let Some(family) = families.first() else {
      continue;
    };
    let node =
      Node::text(format!("Fuzz 字 é ﬁ {}", family.name)).with_style(Style::default().with(
        StyleDeclaration::font_family(FontFamily::from_names([family.name.to_string()])),
      ));
    let started = Instant::now();
    let _ = render(
      RenderOptions::builder()
        .viewport(Viewport::new((96, 64)))
        .node(node)
        .fonts(&fonts)
        .build(),
    );

    assert!(
      started.elapsed().as_secs() < 10,
      "{name} took {:?}",
      started.elapsed()
    );
  }
}

/// Without `GPOS` anchors, a mark clears the box of the outline its base is drawn with.
#[test]
fn marks_without_anchors_follow_the_drawn_outline() {
  let mut bytes = read_font("archivo/Archivo-VariableFont_wdth,wght.ttf");
  let tag = bytes.windows(4).position(|tag| tag == b"GPOS").unwrap();

  bytes[tag..tag + 4].copy_from_slice(b"GPOX");

  let mut fonts = Fonts::default();

  fonts.register(FontResource::new(bytes)).unwrap();

  let rows = ["100", "400", "900", "italic 400"]
    .map(|font| {
      format!(
        r#"<span style="font: {font} 56px/100px Archivo">X&#x301; q&#x323; M&#x308; b&#x327; i&#x30a;</span>"#
      )
    })
    .join("");
  let html = format!(
    r#"<div style="display: flex; flex-direction: column; width: 360px; height: 400px; background-color: white; color: black">{rows}</div>"#
  );

  write_goldens(
    RenderOptions::builder()
      .viewport(Viewport::new((360, 400)))
      .node(Node::from_html(&html, FromHtmlOptions::default()).unwrap())
      .fonts(&fonts)
      .build(),
    "font_marks_without_anchors",
  )
  .unwrap();
}

/// The syllables of this font have outlines only in its `VARC` table.
#[test]
fn draws_variable_composites() {
  let mut fonts = Fonts::default();

  fonts
    .register(FontResource::new(read_font("varc-test/varc-ac00-ac01.ttf")))
    .unwrap();

  let [ga, gag] = ["가", "각"].map(|text| {
    let node = Node::text(text.to_string()).with_style(Style::default().with(
      StyleDeclaration::font_size(FontSize::Length(Length::Px(72.0))),
    ));

    render(
      RenderOptions::builder()
        .viewport(Viewport::new((100, 120)))
        .node(node)
        .fonts(&fonts)
        .build(),
    )
    .unwrap()
  });

  assert!(inked_pixels(&ga) > 0);
  assert!(inked_pixels(&gag) > inked_pixels(&ga));
}
