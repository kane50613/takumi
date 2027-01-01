//! Renders the same content repeatedly and asserts live heap bytes stay flat,
//! so cache-budget regressions and allocator-retention bugs fail a test
//! instead of surfacing as server memory growth.

mod cache_weights;
mod counting_allocator;
mod test_utils;

use counting_allocator::{LIVE_BYTES, PEAK_BYTES, TOTAL_BYTES};

use std::{
  collections::HashMap,
  sync::{Arc, Mutex, PoisonError, atomic::Ordering},
};

use serde_json::{from_value, json};
use takumi::{
  prelude::{Length::*, *},
  render,
  unstable::raster::render_pages,
};
use takumi_core::{
  geometry::Size,
  resources::{cache::Cache, image::to_data_url, image_buffer::ImageBuffer},
};
use test_utils::{CONTEXT, create_test_viewport};

/// `LIVE_BYTES` is process-wide; serialize tests that measure it.
static MEASURE_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn subgrids_share_the_line_names_of_their_parent() {
  let _guard = MEASURE_LOCK.lock().unwrap();
  let lay_out_subgrids = |columns: String| {
    let subgrid = json!({
      "type": "container",
      "style": { "display": "grid", "gridColumn": "1 / -1", "gridTemplateColumns": "subgrid" },
    });
    let node: Node = from_value(json!({
      "type": "container",
      "style": { "display": "grid", "gridTemplateColumns": columns },
      "children": vec![subgrid; 200],
    }))
    .unwrap();
    let options = RenderOptions::builder()
      .viewport(create_test_viewport())
      .node(node)
      .fonts(&CONTEXT)
      .build();

    peak_bytes(|| {
      render(options).unwrap();
    })
  };
  let plain = lay_out_subgrids("1px ".repeat(300));
  let named = lay_out_subgrids(
    (0..300)
      .map(|line| format!("[a{line} b{line} c{line}] 1px "))
      .collect(),
  );

  assert!(
    named - plain < 4 << 20,
    "named lines take {named} bytes where plain ones take {plain}"
  );
}

#[test]
fn the_uses_of_bitmaps_in_an_svg_decode_each_once() {
  let _guard = MEASURE_LOCK.lock().unwrap();
  let photo = |shade: u8| {
    let png = ImageBuffer::from_rgba_bytes(vec![shade; 512 * 512 * 4], 512, 512)
      .unwrap()
      .encode_png()
      .unwrap();

    to_data_url("image/png", &png)
  };
  let (a, b) = (photo(64), photo(128));
  let allocated = |turns: usize| {
    let svg = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><defs><image id="a" href="{a}" width="8" height="8"/><image id="b" href="{b}" width="8" height="8"/></defs>{}</svg>"##,
      r##"<use href="#a"/><use href="#b"/>"##.repeat(turns)
    );
    let options = RenderOptions::builder()
      .viewport(Viewport::new((8, 8)))
      .node(Node::image(svg.as_str()))
      .fonts(&CONTEXT)
      .build();
    let before = TOTAL_BYTES.load(Ordering::Relaxed);

    render(options).unwrap();
    TOTAL_BYTES.load(Ordering::Relaxed) - before
  };
  let (once, eight) = (allocated(1), allocated(8));

  assert!(
    eight - once < 2 << 20,
    "one use of each allocates {once} bytes, eight turns {eight}"
  );
}

const CSS: &str = ".card { background-color: #1e293b; border-radius: 12px; padding: 24px; }";

const SVG_LOGO: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48"><circle cx="24" cy="24" r="20" fill="#38bdf8"/></svg>"##;

fn content() -> Node {
  Node::container([
    Node::image("logo.svg"),
    Node::image("photo.png"),
    Node::text("Retention check 記憶體迴歸 0123456789")
      .with_style(Style::default().with(StyleDeclaration::font_size(FontSize::Length(Px(32.0))))),
  ])
  .with_class_name("card")
  .with_style(Style::default().with(StyleDeclaration::display(Display::Flex)))
}

fn render_once(cache: &Cache, photo_png: &[u8]) {
  let images: HashMap<Arc<str>, ImageSource> = [
    (
      Arc::from("logo.svg"),
      cache
        .decode_image(SVG_LOGO.as_bytes(), ImageCacheMode::Auto)
        .unwrap(),
    ),
    (
      Arc::from("photo.png"),
      cache.decode_image(photo_png, ImageCacheMode::Auto).unwrap(),
    ),
  ]
  .into();

  let options = RenderOptions::builder()
    .viewport(create_test_viewport())
    .node(content())
    .fonts(&CONTEXT)
    .images(images)
    .stylesheet(cache.parse_stylesheet(vec![CSS.to_string()]))
    .build();

  render(options).unwrap();
}

/// A scaled copy of a photo stays in the cache, unless the host draws the photo once.
#[test]
fn only_a_one_off_photo_leaves_no_scaled_copy() {
  let _guard = MEASURE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
  let photo_png = ImageBuffer::from_rgba_bytes(vec![128; 256 * 256 * 4], 256, 256)
    .unwrap()
    .encode_png()
    .unwrap();
  let kept_after = |cache: Cache, photo: ImageSource| {
    let node = Node::image(photo).with_style(
      Style::default()
        .with(StyleDeclaration::width(Px(40.0)))
        .with(StyleDeclaration::height(Px(40.0))),
    );

    render(
      RenderOptions::builder()
        .viewport(create_test_viewport())
        .node(node)
        .fonts(&CONTEXT)
        .cache(cache.clone())
        .build(),
    )
    .unwrap();
    cache.stats().images.current
  };
  let cache = Cache::default();
  let one_off = cache
    .decode_image(&photo_png, ImageCacheMode::None)
    .unwrap();

  assert_eq!(kept_after(cache, one_off), 0);
  assert!(
    kept_after(
      Cache::default(),
      ImageSource::from_bytes(&photo_png).unwrap()
    ) > 0
  );
}

/// Warm caches with a few renders, then assert many more renders leave live
/// heap bytes where the warmup put them (small slack for allocator noise).
#[test]
fn repeated_renders_keep_live_bytes_flat() {
  const WARMUP_RENDERS: usize = 20;
  const MEASURED_RENDERS: usize = 180;
  const SLACK_BYTES: isize = 4 << 20;

  let _guard = MEASURE_LOCK.lock().unwrap();

  let photo_png = ImageBuffer::from_rgba_bytes(vec![128; 256 * 256 * 4], 256, 256)
    .unwrap()
    .encode_png()
    .unwrap();
  let cache = Cache::default();

  for _ in 0..WARMUP_RENDERS {
    render_once(&cache, &photo_png);
  }
  let baseline = LIVE_BYTES.load(Ordering::Relaxed);

  for _ in 0..MEASURED_RENDERS {
    render_once(&cache, &photo_png);
  }
  let settled = LIVE_BYTES.load(Ordering::Relaxed);

  assert!(
    settled <= baseline + SLACK_BYTES,
    "live bytes grew from {baseline} to {settled} over {MEASURED_RENDERS} renders"
  );
}

const UNIQUE_TEXT_CSS: &str = "
.bg { width: 2400px; height: 1260px; background-image: radial-gradient(circle at 0% 0%, #e94560 0%, transparent 60%), radial-gradient(circle at 100% 100%, #533483 0%, #1a1a2e 70%); padding: 96px; }
.title { background-image: linear-gradient(90deg, #ffffff, #e94560); background-clip: text; color: transparent; }";

/// Eight CJK codepoints never rendered before, so every glyph is a fresh
/// mask-cache key and a guaranteed miss; repeated Latin strings would re-hit
/// the same glyph keys after the first few renders.
fn unique_text_card(index: usize) -> Node {
  let title: String = (0..8)
    .map(|offset| char::from_u32(0x4E00 + (index * 8 + offset) as u32).unwrap())
    .collect();

  Node::container([Node::container([Node::text(title)]).with_class_name("title")])
    .with_class_name("bg")
    .with_style(Style::default().with(StyleDeclaration::font_size(FontSize::Length(Px(128.0)))))
}

/// Every render inserts glyph masks under keys the cache has never seen, so
/// entries accumulate until eviction kicks in. Retained bytes must track the
/// glyph-cache byte budget: each entry is charged the capacity it actually
/// holds, so unique-text floods plateau near the budget instead of growing by
/// whatever allocation each mask arrived in (issue #1023).
#[test]
#[cfg_attr(debug_assertions, ignore = "takes 90 seconds unoptimized")]
fn unique_text_renders_stay_near_glyph_cache_budget() {
  const WARMUP_RENDERS: usize = 8;
  const MEASURED_RENDERS: usize = 120;
  const SLACK_BYTES: isize = 20 << 20;

  let _guard = MEASURE_LOCK.lock().unwrap();

  let cache = Cache::default();
  let stylesheet = cache.parse_stylesheet(vec![UNIQUE_TEXT_CSS.to_string()]);
  let viewport = Viewport::new((2400, 1260));
  let render_card = |index: usize| {
    let options = RenderOptions::builder()
      .viewport(viewport)
      .node(unique_text_card(index))
      .fonts(&CONTEXT)
      .stylesheet(stylesheet.clone())
      .build();

    render(options).unwrap();
  };

  for _ in 0..WARMUP_RENDERS {
    render_card(0);
  }
  let baseline = LIVE_BYTES.load(Ordering::Relaxed);

  for index in 1..=MEASURED_RENDERS {
    render_card(index);
  }
  let settled = LIVE_BYTES.load(Ordering::Relaxed);

  assert!(
    settled <= baseline + SLACK_BYTES,
    "live bytes grew from {baseline} to {settled} over {MEASURED_RENDERS} unique-text renders"
  );
}

/// Sections of text, an absolute badge, and a table with a header, which lay out across many pages.
fn sections(count: usize) -> String {
  (0..count)
    .map(|index| {
      format!(
        "<section><h2>Section {index}</h2><p>Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua.</p><div style=\"position: relative; height: 24px\"><span style=\"position: absolute; right: 0; top: 0\">badge {index}</span></div><table><thead><tr><th>A</th><th>B</th></tr></thead><tbody><tr><td>1</td><td>2</td></tr></tbody></table></section>"
      )
    })
    .collect()
}

#[test]
fn a_streamed_document_keeps_live_bytes_flat_across_pages() {
  const EARLY_PAGE: usize = 50;
  const LATE_PAGE: usize = 200;
  const PAGE_SIZE: Size<f32> = Size::new(400.0, 300.0);

  let _guard = MEASURE_LOCK.lock().unwrap();

  let html = format!("<body style=\"font-size: 12px\">{}</body>", sections(2000));
  let options = RenderOptions::builder()
    .viewport(Viewport::new((400, 300)))
    .node(Node::from_html(&html, FromHtmlOptions::default()).unwrap())
    .fonts(&CONTEXT)
    .build();
  let (mut pages, mut early, mut late) = (0, 0, 0);

  render_pages(options, PAGE_SIZE, usize::MAX, |_| {
    pages += 1;
    match pages {
      EARLY_PAGE => early = LIVE_BYTES.load(Ordering::Relaxed),
      LATE_PAGE => late = LIVE_BYTES.load(Ordering::Relaxed),
      _ => {}
    }
    Ok(())
  })
  .unwrap();

  assert!(pages > LATE_PAGE, "the document has {pages} pages");
  assert!(
    late <= early + early / 20,
    "live bytes grew from {early} after page {EARLY_PAGE} to {late} after page {LATE_PAGE}"
  );
}

/// The most bytes `run` holds beyond those live before it.
fn peak_bytes(run: impl FnOnce()) -> isize {
  let baseline = LIVE_BYTES.load(Ordering::Relaxed);

  PEAK_BYTES.store(baseline, Ordering::Relaxed);
  run();
  PEAK_BYTES.load(Ordering::Relaxed) - baseline
}

#[test]
fn has_selectors_hold_little_for_each_element() {
  let _guard = MEASURE_LOCK.lock().unwrap();
  let render_list = |css: &str| {
    let items: Vec<Node> = (0..4000)
      .map(|_| {
        Node::container([Node::container([]).with_class_name("mark")]).with_class_name("item")
      })
      .collect();
    let node = Node::container(items)
      .with_style(Style::default().with(StyleDeclaration::display(Display::None)));
    let options = RenderOptions::builder()
      .viewport(create_test_viewport())
      .node(node)
      .fonts(&CONTEXT)
      .stylesheet(Cache::default().parse_stylesheet(vec![css.to_owned()]))
      .build();

    peak_bytes(|| {
      render(options).unwrap();
    })
  };
  let plain = render_list(".item { color: red } .item { color: blue }");
  let has = render_list(".item:has(.a) { color: red } .item:has(.b) { color: blue }");

  assert!(
    has - plain < 6 << 20,
    "`:has()` takes {has} bytes where a class takes {plain}"
  );
}
