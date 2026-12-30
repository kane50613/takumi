use std::{collections::BTreeSet, fs, sync::Arc};

use takumi::{needs, prelude::*, render};
use takumi_core::resources::{font::FontLoad, image::to_data_url};

use crate::test_utils::{CONTEXT, repo_base_path};

const MANROPE: &str = "assets/fonts/manrope/manrope-latin-wght-normal.woff2";
const CODE: &str = "assets/fonts/google-sans-code/GoogleSansCode-VariableFont_wght.woff2";

/// The `@font-face` files a render of `text` in `family` reaches under `css`, with `fonts`.
fn reached(fonts: &Fonts, css: &str, family: &str, text: &str) -> BTreeSet<String> {
  read(fonts, css, family, text).font_files
}

/// What a render of `text` in `family` needs under `css`, with `fonts`.
fn read(fonts: &Fonts, css: &str, family: &str, text: &str) -> RenderNeeds {
  let node = Node::text(text.to_string()).with_style(Style::default().with(
    StyleDeclaration::font_family(FontFamily::from_css_str(family).unwrap()),
  ));

  needs(
    RenderOptions::builder()
      .viewport(Viewport::new((400, 100)))
      .node(node)
      .fonts(fonts)
      .stylesheet(StyleSheet::parse(css).unwrap().into())
      .build(),
  )
}

fn urls<const N: usize>(urls: [&str; N]) -> BTreeSet<String> {
  urls.into_iter().map(str::to_owned).collect()
}

#[test]
fn needs_reports_the_files_the_text_reaches() {
  let css = format!(
    "@font-face {{ font-family: Face; src: url({MANROPE}); }}
     @font-face {{ font-family: Face; src: url({CODE}); unicode-range: U+30-39; }}
     @font-face {{ font-family: Unused; src: url(unused.woff2); }}"
  );

  assert_eq!(reached(&CONTEXT, &css, "Face", "abc"), urls([MANROPE]));
  assert_eq!(reached(&CONTEXT, &css, "Face", "a1"), urls([MANROPE, CODE]));
  assert_eq!(reached(&CONTEXT, &css, "Geist", "abc"), urls([]));
}

#[test]
fn needs_reports_the_url_a_rule_names_and_no_other_of_the_same_file() {
  let bytes = fs::read(repo_base_path(MANROPE)).unwrap();
  let mut fonts = CONTEXT.clone();

  for url in ["one.woff2", "two.woff2"] {
    fonts
      .load_font_file(url, FontSource::from(bytes.clone()))
      .unwrap();
  }

  let css = "@font-face { font-family: Face; src: url(two.woff2); }";

  assert_eq!(
    read(&fonts, css, "Face", "abc").loaded_font_files,
    urls(["two.woff2"])
  );
}

#[test]
fn needs_reports_the_loaded_files_the_text_draws_with() {
  let css = format!(
    "@font-face {{ font-family: Face; src: url({MANROPE}); }}
     @font-face {{ font-family: Face; src: url({CODE}); unicode-range: U+30-39; }}"
  );
  let mut fonts = CONTEXT.clone();

  for url in [MANROPE, CODE] {
    fonts
      .load_font_file(
        url,
        FontSource::from(fs::read(repo_base_path(url)).unwrap()),
      )
      .unwrap();
  }

  let loaded = |text| read(&fonts, &css, "Face", text);

  assert_eq!(loaded("abc").font_files, urls([]));
  assert_eq!(loaded("abc").loaded_font_files, urls([MANROPE]));
  assert_eq!(loaded("a1").loaded_font_files, urls([MANROPE, CODE]));
  assert_eq!(
    read(&fonts, &css, "Geist", "abc").loaded_font_files,
    urls([])
  );
}

/// `fonts` with the `@font-face` files at `urls` loaded.
fn loaded_fonts<const N: usize>(urls: [&str; N]) -> Fonts {
  let mut fonts = CONTEXT.clone();

  for url in urls {
    fonts
      .load_font_file(
        url,
        FontSource::from(fs::read(repo_base_path(url)).unwrap()),
      )
      .unwrap();
  }

  fonts
}

#[test]
fn needs_keeps_the_url_for_repeated_uses_of_one_font_file() {
  let bytes = fs::read(repo_base_path(MANROPE)).unwrap();
  let url = to_data_url("font/woff2", &bytes);
  let css = format!("@font-face {{ font-family: Face; src: url({url}); }}");
  let mut fonts = CONTEXT.clone();

  assert_eq!(reached(&fonts, &css, "Face", "abc"), urls([&url]));

  for name in [url.as_str(), MANROPE] {
    fonts
      .load_font_file(name, FontSource::from(bytes.clone()))
      .unwrap();
  }

  let expected = urls([&url]);

  for text in ["abc", "xyz"] {
    assert_eq!(read(&fonts, &css, "Face", text).loaded_font_files, expected);
  }
}

#[test]
fn needs_reports_the_loaded_file_that_sizes_a_box() {
  let css = format!(
    "@font-face {{ font-family: Digits; src: url({CODE}); unicode-range: U+30-39; }}
     @font-face {{ font-family: Latin; src: url({MANROPE}); }}"
  );
  let fonts = loaded_fonts([MANROPE, CODE]);
  let empty = Node::container([]).with_style(Style::default().with(StyleDeclaration::font_family(
    FontFamily::from_css_str("Latin").unwrap(),
  )));
  let empty_needs = needs(
    RenderOptions::builder()
      .viewport(Viewport::new((400, 100)))
      .node(empty)
      .fonts(&fonts)
      .stylesheet(StyleSheet::parse(&css).unwrap().into())
      .build(),
  );

  // Digits draws every glyph, and Latin, the primary font, sets the metrics.
  assert_eq!(
    read(&fonts, &css, "Digits, Latin", "123").loaded_font_files,
    urls([MANROPE, CODE])
  );
  assert_eq!(empty_needs.loaded_font_files, urls([MANROPE]));
}

#[test]
fn needs_reports_every_loaded_file_a_variation_sequence_can_reach() {
  let css = format!(
    "@font-face {{ font-family: Digits; src: url({CODE}); unicode-range: U+20-39; }}
     @font-face {{ font-family: Latin; src: url({MANROPE}); }}"
  );
  let fonts = loaded_fonts([MANROPE, CODE]);

  assert_eq!(
    read(&fonts, &css, "Digits, Latin", "1").loaded_font_files,
    urls([CODE])
  );
  assert_eq!(
    read(&fonts, &css, "Digits, Latin", "1\u{FE00}").loaded_font_files,
    urls([MANROPE, CODE])
  );
}

#[test]
fn a_failed_source_moves_the_rule_on_to_its_next() {
  let css = format!("@font-face {{ font-family: Face; src: url(missing.woff2), url({MANROPE}); }}");
  let mut fonts = CONTEXT.clone();

  assert_eq!(reached(&fonts, &css, "Face", "a"), urls(["missing.woff2"]));

  fonts = fonts.with_failed_font_files(&["missing.woff2".to_string()]);
  assert_eq!(reached(&fonts, &css, "Face", "a"), urls([MANROPE]));

  fonts
    .load_font_file(
      MANROPE,
      FontSource::from(fs::read(repo_base_path(MANROPE)).unwrap()),
    )
    .unwrap();
  assert_eq!(reached(&fonts, &css, "Face", "a"), urls([]));
}

#[test]
fn a_rule_outside_its_media_query_adds_no_face() {
  let css =
    "@media (max-width: 100px) { @font-face { font-family: Face; src: url(narrow.woff2); } }";

  assert_eq!(reached(&CONTEXT, css, "Face", "a"), urls([]));
}

#[test]
fn a_file_that_is_not_a_font_fails_to_load() {
  let css = "@font-face { font-family: Face; src: url(bad.woff2); }";
  let mut fonts = CONTEXT.clone();

  // An sfnt header with no tables parses, but holds nothing to draw with.
  let empty_sfnt = [0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0].to_vec();

  assert!(
    fonts
      .load_font_file("bad.woff2", FontSource::from(b"not a font".to_vec()))
      .is_err()
  );
  assert!(
    fonts
      .load_font_file("bad.woff2", FontSource::from(empty_sfnt))
      .is_err()
  );
  assert_eq!(reached(&fonts, css, "Face", "a"), urls(["bad.woff2"]));
}

#[test]
fn local_matches_a_registered_full_or_postscript_name() {
  let css = format!(
    "@font-face {{ font-family: Face; src: local(Missing Font), local('geistmono-regular'), url({MANROPE}); }}
     @font-face {{ font-family: Other; src: local(Missing Font), url({MANROPE}); }}"
  );

  assert_eq!(reached(&CONTEXT, &css, "Face", "a"), urls([]));
  assert_eq!(reached(&CONTEXT, &css, "Other", "a"), urls([MANROPE]));
}

#[test]
fn failed_files_move_a_rule_on_only_in_the_fonts_they_fail_in() {
  let failed = CONTEXT.with_failed_font_files(&["missing.woff2".to_owned()]);
  let css = format!("@font-face {{ font-family: Face; src: url(missing.woff2), url({MANROPE}); }}");

  assert_eq!(reached(&failed, &css, "Face", "a"), urls([MANROPE]));
  assert_eq!(
    reached(&CONTEXT, &css, "Face", "a"),
    urls(["missing.woff2"])
  );
}

#[test]
fn reloading_a_file_gives_the_same_result_without_growing_the_cache() {
  let cache = Cache::default();
  let css = format!("@font-face {{ font-family: Face; src: url({MANROPE}); }}");
  let render = |fonts: &Fonts| {
    let node = Node::text("a".to_string()).with_style(Style::default().with(
      StyleDeclaration::font_family(FontFamily::from_css_str("Face").unwrap()),
    ));

    needs(
      RenderOptions::builder()
        .viewport(Viewport::new((400, 100)))
        .node(node)
        .fonts(fonts)
        .stylesheet(StyleSheet::parse(&css).unwrap().into())
        .cache(cache.clone())
        .build(),
    )
  };
  let mut fonts = loaded_fonts([MANROPE]);

  let before = render(&fonts);

  let held = cache.stats().memory.current;

  assert!(fonts.forget_font_file(MANROPE));
  fonts
    .load_font_file(
      MANROPE,
      FontSource::from(fs::read(repo_base_path(MANROPE)).unwrap()),
    )
    .unwrap();
  assert_eq!(render(&fonts), before);

  assert_eq!(cache.stats().memory.current, held);
}

#[test]
fn cached_faces_follow_the_current_file_urls() {
  let css = format!("@font-face {{ font-family: Face; src: url({MANROPE}); }}");
  let bytes = fs::read(repo_base_path(MANROPE)).unwrap();
  let mut fonts = loaded_fonts([MANROPE]);
  let cache = Cache::default();
  let draw = |fonts: &Fonts, cache: Cache| {
    let options = || {
      RenderOptions::builder()
        .viewport(Viewport::new((96, 32)))
        .node(
          Node::text("abc").with_style(Style::default().with(StyleDeclaration::font_family(
            FontFamily::from_css_str("Face").unwrap(),
          ))),
        )
        .fonts(fonts)
        .stylesheet(StyleSheet::parse(&css).unwrap().into())
        .cache(cache.clone())
        .build()
    };
    (needs(options()), render(options()).unwrap().into_raw())
  };

  for alias in [false, true, false] {
    if alias {
      fonts
        .load_font_file("alias", FontSource::from(bytes.clone()))
        .unwrap();
    } else {
      fonts.forget_font_file("alias");
    }
    let (actual, pixels) = draw(&fonts, cache.clone());
    let (expected, fresh) = draw(&fonts, Cache::default());

    assert_eq!(actual, expected);
    assert_eq!(pixels, fresh);
  }
}

#[test]
fn cached_faces_release_unused_files() {
  let data = Arc::new(
    fs::read(repo_base_path(
      "assets/fonts/geist/geist-latin-wght-300-800.ttf",
    ))
    .unwrap(),
  );
  let held = Arc::downgrade(&data);
  let mut fonts = Fonts::default();
  fonts
    .load_font_file(
      MANROPE,
      FontSource::from(fs::read(repo_base_path(MANROPE)).unwrap()),
    )
    .unwrap();

  fonts
    .load_font_file("unused", FontSource::from_shared(data))
    .unwrap();
  let css = format!("@font-face {{ font-family: Face; src: url({MANROPE}); }}");
  assert_eq!(
    read(&fonts, &css, "Face", "abc").loaded_font_files,
    urls([MANROPE])
  );
  assert!(held.upgrade().is_some());
  assert!(fonts.forget_font_file("unused"));
  assert!(held.upgrade().is_none());
}

#[test]
fn cached_faces_release_the_last_forgotten_url() {
  let data = Arc::new(
    fs::read(repo_base_path(
      "assets/fonts/geist/geist-latin-wght-300-800.ttf",
    ))
    .unwrap(),
  );
  let held = Arc::downgrade(&data);
  let mut fonts = Fonts::default();
  let css = "@font-face { font-family: Face; src: url(used.ttf); }";

  fonts
    .load_font_file("used.ttf", FontSource::from_shared(data))
    .unwrap();
  assert_eq!(
    read(&fonts, css, "Face", "abc").loaded_font_files,
    urls(["used.ttf"])
  );
  assert!(held.upgrade().is_some());
  assert!(fonts.forget_font_file("used.ttf"));
  assert!(held.upgrade().is_none());
}

#[test]
fn needs_lists_the_urls_a_rule_moves_on_to() {
  let css = "@font-face { font-family: Face;
      src: url(a.woff2), local(Missing), url(b.woff2), local(geistmono-regular), url(c.woff2); }
    @font-face { font-family: Face; src: url(digits.woff2); unicode-range: U+30-39; }";
  let list = |urls: &[&str]| urls.iter().map(|&url| url.to_owned()).collect::<Vec<_>>();
  let needs = read(&CONTEXT, css, "Face", "a1");

  assert_eq!(needs.font_files, urls(["a.woff2", "digits.woff2"]));
  assert_eq!(needs.font_file_sources, [list(&["a.woff2", "b.woff2"])]);

  let fonts = CONTEXT.with_failed_font_files(&list(&["a.woff2"]));
  let needs = read(&fonts, css, "Face", "a");

  assert_eq!(needs.font_files, urls(["b.woff2"]));
  assert!(needs.font_file_sources.is_empty());
}

#[test]
fn failed_sources_advance_to_the_next_url_before_a_local_face() {
  let css = "@font-face { font-family: Face;
      src: url(a.woff2), local(Missing), url(b.woff2), local(geistmono-regular), url(c.woff2); }
    @font-face { font-family: Face; src: url(digits.woff2); unicode-range: U+30-39; }";
  let list = |urls: &[&str]| urls.iter().map(|&url| url.to_owned()).collect::<Vec<_>>();
  let load = FontLoad::default();
  let needs = read(&load.watch(&CONTEXT), css, "Face", "a1");

  assert_eq!(needs.font_files, urls(["a.woff2", "digits.woff2"]));
  assert_eq!(
    load
      .next(&CONTEXT, &list(&["a.woff2"]))
      .collect::<BTreeSet<_>>(),
    urls(["b.woff2", "digits.woff2"])
  );

  let fonts = CONTEXT.with_failed_font_files(&list(&["a.woff2"]));
  let needs = read(&fonts, css, "Face", "a");

  assert_eq!(needs.font_files, urls(["b.woff2"]));
  assert_eq!(
    load
      .next(&fonts, &list(&["b.woff2"]))
      .collect::<BTreeSet<_>>(),
    urls(["digits.woff2"])
  );
}

#[test]
fn one_read_reaches_every_family_that_fails_or_lacks_the_character() {
  let names: Vec<_> = (0..400).map(|i| format!("f{i}")).collect();
  let css: String = names
    .iter()
    .map(|name| format!("@font-face {{font-family:{name};src:url({name}.ttf)}}"))
    .collect();
  let stack = names.join(",");
  let bytes = fs::read(repo_base_path(MANROPE)).unwrap();
  for period in [0, 1, 2] {
    let mut fonts = CONTEXT.clone();
    let load = FontLoad::default();
    let mut pending = read(&load.watch(&fonts), &css, &stack, "漢").font_files;
    for (index, name) in names.iter().enumerate() {
      let url = format!("{name}.ttf");
      assert_eq!(pending, urls([&url]));
      pending = if period != 0 && index % period == 0 {
        fonts
          .load_font_file(url, FontSource::from(bytes.clone()))
          .unwrap();
        load.next(&fonts, &[]).collect()
      } else {
        load.next(&fonts, &[url]).collect()
      };
    }
    assert!(pending.is_empty());
  }
}

#[test]
fn a_shared_failure_advances_each_rule_independently() {
  let css = "@font-face {font-family:f;src:url(shared),url(a);unicode-range:U+61}
           @font-face {font-family:f;src:url(shared),url(b);unicode-range:U+62}";
  let load = FontLoad::default();
  assert_eq!(
    read(&load.watch(&CONTEXT), css, "f", "ab").font_files,
    urls(["shared"])
  );
  assert_eq!(
    load
      .next(&CONTEXT, &["shared".into()])
      .collect::<BTreeSet<_>>(),
    urls(["a", "b"])
  );
}

#[test]
fn simultaneous_retries_keep_the_original_rule_order() {
  let css = "@font-face {font-family:f;src:url(a),url(z);unicode-range:U+61}
             @font-face {font-family:f;src:url(b),url(y);unicode-range:U+62}";
  let load = FontLoad::default();
  let needs = read(&load.watch(&CONTEXT), css, "f", "ab");
  assert_eq!(needs.font_files, urls(["a", "b"]));
  assert_eq!(
    load
      .next(&CONTEXT, &["a".into(), "b".into()])
      .collect::<Vec<_>>(),
    ["z", "y"]
  );
}

#[test]
fn a_retry_precedes_the_first_url_of_another_family() {
  let css = "@font-face {font-family:f;src:url(a),url(z);unicode-range:U+61}
             @font-face {font-family:f;src:url(b);unicode-range:U+62}
             @font-face {font-family:g;src:url(c);unicode-range:U+62}";
  let load = FontLoad::default();
  let needs = read(&load.watch(&CONTEXT), css, "f,g", "ab");
  assert_eq!(needs.font_files, urls(["a", "b"]));
  assert_eq!(
    load
      .next(&CONTEXT, &["a".into(), "b".into()])
      .collect::<Vec<_>>(),
    ["z", "c"]
  );
}
