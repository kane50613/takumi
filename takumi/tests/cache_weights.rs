use std::{
  collections::BTreeSet,
  sync::{Arc, atomic::Ordering},
};

use crate::{MEASURE_LOCK, counting_allocator::LIVE_BYTES, test_utils::CONTEXT};
use takumi::{prelude::*, render};
use takumi_core::{content_key::ContentKey, resources::image_buffer::ImageBuffer};

/// Count what dropping the owners frees, excluding setup, temporary allocations and
/// anything the renderer put in a process-wide cache.
fn released<T>(owners: T) -> isize {
  let before = LIVE_BYTES.load(Ordering::Relaxed);
  drop(owners);
  before - LIVE_BYTES.load(Ordering::Relaxed)
}

fn draw(cache: &Cache, node: Node, css: &str, fonts: &Fonts) {
  render(
    RenderOptions::builder()
      .viewport(Viewport::new((96, 64)))
      .node(node)
      .fonts(fonts)
      .stylesheet(StyleSheet::parse(css).unwrap().into())
      .cache(cache.clone())
      .build(),
  )
  .unwrap();
}

fn svg(i: usize, n: usize) -> String {
  let shapes = (0..n)
    .map(|j| format!(r##"<rect x="{j}" width="12" height="10" fill="#{i:06x}"/>"##))
    .collect::<String>();
  format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40">{shapes}</svg>"#)
}

#[test]
fn charged_bytes_track_the_allocations_kept_by_the_cache() {
  let _guard = MEASURE_LOCK.lock().unwrap();
  let new_cache = || CacheOptions::builder().max_bytes(48 << 20).build();
  let empty = released(new_cache());
  let mut covered = BTreeSet::new();
  let mut failures = Vec::new();
  let mut measure = |kinds: &[&'static str], fill: &dyn Fn(&Cache, usize, bool) -> Vec<u8>| {
    covered.extend(kinds.iter().copied());
    for extreme in [false, true] {
      let cache = new_cache();
      // The host holds the data that a font lease accounts for.
      let held: Vec<_> = (0..if extreme { 8 } else { 64 })
        .map(|i| fill(&cache, i, extreme))
        .filter(|bytes| !bytes.is_empty())
        .collect();
      let charged = cache.stats().memory.current;
      let bookkeeping = (held.capacity() * size_of::<Vec<u8>>()) as isize;
      let freed = released((cache, held)) - empty - bookkeeping;
      let ratio = charged as f64 / freed as f64;
      eprintln!("{kinds:?} extreme={extreme} {charged} charged, {freed} live, ratio {ratio:.3}");
      if charged == 0 || freed <= 0 || (!extreme && !(0.8..=1.3).contains(&ratio)) {
        failures.push((kinds.join("/"), extreme, ratio));
      }
    }
  };
  let fonts = Fonts::default();
  measure(&["Stylesheet"], &|cache, i, extreme| {
    let n = if extreme { 256 } else { 12 };
    let css = (0..n)
      .map(|j| format!(".a{i}-{j}{{color:rgb({i} {j} 9);--x{i}-{j}:{j}px;padding:3px}}"))
      .collect::<String>();
    cache.parse_stylesheet(vec![css]);
    Vec::new()
  });
  measure(&["Stylesheet"], &|cache, i, extreme| {
    let text = "x".repeat(if extreme { 20_000 } else { 200 });
    let css = (0..12)
      .map(|j| {
        format!(
          "@media (min-width:1px) and (min-height:{j}px){{@property --p{i}-{j}{{syntax:'*';\
           inherits:false;initial-value:{text}}}}}"
        )
      })
      .collect::<String>();
    cache.parse_stylesheet(vec![css]);
    Vec::new()
  });
  measure(&["Stylesheet"], &|cache, i, extreme| {
    let text = "x".repeat(if extreme { 20_000 } else { 200 });
    let boxes = ["top-left", "top-center", "bottom-left", "bottom-right"]
      .map(|name| format!("@{name}{{content:'{text}';color:red;padding:1px 2px 3px 4px}}"))
      .concat();
    let css = format!("@page p{i}{{size:A4;margin:1cm;{boxes}}}").repeat(12);
    cache.parse_stylesheet(vec![css]);
    Vec::new()
  });
  measure(&["Tailwind"], &|cache, i, extreme| {
    let tw = if extreme {
      (0..128).map(|j| format!("p-[{i}px] m-[{j}px] ")).collect()
    } else {
      format!("p-[{i}px] m-[{i}px] text-[{}px] bg-[#{i:06x}]", i + 10)
    };
    draw(
      cache,
      Node::default().with_tw(tw.parse().unwrap()),
      "",
      &fonts,
    );
    Vec::new()
  });
  measure(&["Image"], &|cache, i, extreme| {
    cache
      .decode_image(
        svg(i, if extreme { 512 } else { 12 }).as_bytes(),
        ImageCacheMode::Auto,
      )
      .unwrap();
    Vec::new()
  });
  measure(
    &["Picture", "HostReads", "SizedImage"],
    &|cache, i, extreme| {
      let image =
        ImageSource::from_bytes(svg(i, if extreme { 512 } else { 12 }).as_bytes()).unwrap();
      draw(cache, Node::image(image), "", &fonts);
      Vec::new()
    },
  );
  let pixels = ImageBuffer::from_rgba_bytes(vec![0; 64 * 64 * 4], 64, 64).unwrap();
  measure(&["EncodedImage"], &|cache, i, extreme| {
    let bytes = if extreme { 512 << 10 } else { 4096 };
    cache
      .encoded_image(&pixels, i, || Some((Arc::new(vec![0u8; bytes]), bytes)))
      .unwrap();
    Vec::new()
  });
  measure(&["Glyph", "Intercept"], &|cache, i, extreme| {
    let px = if extreme { 140 + i } else { 8 + i };
    draw(
      cache,
      Node::container([Node::text("gjpqy")]).with_class_name("g"),
      &format!(".g{{text-decoration:underline;font-size:{px}px}}"),
      &CONTEXT,
    );
    Vec::new()
  });
  measure(&["FontFaces"], &|cache, i, extreme| {
    let n = if extreme { 128 } else { 8 };
    let css = (0..n)
      .map(|j| format!("@font-face{{font-family:f{i}x{j};src:url(f{i}x{j}.ttf)}}"))
      .collect::<String>();
    draw(cache, Node::default(), &css, &fonts);
    Vec::new()
  });
  measure(&["Font"], &|cache, i, extreme| {
    let bytes = if extreme { 1 << 20 } else { 32 << 10 };
    let data = vec![0u8; bytes];
    drop(
      cache
        .fonts()
        .keep(ContentKey::exact(i as u128), bytes as u64),
    );
    data
  });
  let kinds = include_str!("../../takumi-core/src/resources/cache.rs")
    .split_once("kinds! {")
    .unwrap()
    .1
    .split_once('}')
    .unwrap()
    .0
    .lines()
    .filter(|line| line.contains("=>"))
    .map(|line| line.trim().split_once('(').unwrap().0)
    .collect::<BTreeSet<_>>();
  assert_eq!(kinds, covered, "exercise each kind the pool stores");
  assert!(failures.is_empty(), "{failures:?}");
}
