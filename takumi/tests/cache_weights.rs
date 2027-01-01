use std::{
  collections::BTreeSet,
  sync::{Arc, PoisonError, atomic::Ordering},
};

use crate::{MEASURE_LOCK, counting_allocator::LIVE_BYTES, test_utils::CONTEXT};
use takumi::{prelude::*, render, write_image};
use takumi_core::{content_key::ContentKey, geometry::Size, resources::image_buffer::ImageBuffer};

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
  let _guard = MEASURE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
  let new_cache = || CacheOptions::builder().max_bytes(48 << 20).build();
  let empty = released(new_cache());
  let mut covered = BTreeSet::new();
  let mut failures = Vec::new();
  let mut measure = |kinds: &[&'static str], fill: &dyn Fn(&Cache, usize, bool) -> Vec<u8>| {
    covered.extend(kinds.iter().copied());
    // Parsed values weigh the most that their text could hold.
    let most = if matches!(kinds, ["Stylesheet" | "Tailwind"]) {
      5.0
    } else {
      1.3
    };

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
      if charged == 0 || freed <= 0 || (!extreme && !(0.8..=most).contains(&ratio)) {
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
  measure(&["Tailwind"], &|cache, i, extreme| {
    let n = if extreme { 12 } else { 2 };
    let tw = [
      format!("[&.a{i}{}]:block", ".b".repeat(8 * n)),
      format!("[&:is(.a{i},{})]:block", vec![".b"; 5 * n].join(",")),
      format!(
        "[@media(min-width:{i}px){}]:flex",
        "and(min-width:1px)".repeat(n)
      ),
    ];
    draw(
      cache,
      Node::default().with_tw(tw.join(" ").parse().unwrap()),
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
  measure(&["SvgValidity", "SvgBitmap"], &|cache, i, extreme| {
    let side = if extreme { 512 } else { 64 };
    let size = Size::new(side, side);

    cache
      .svg_bitmap(
        ContentKey::exact(i as u128),
        Some(size),
        || ImageBuffer::from_rgba_bytes(vec![0; (side * side * 4) as usize], side, side),
        || Some(()),
        Some,
      )
      .unwrap();
    Vec::new()
  });
  let pixels = ImageBuffer::from_rgba_bytes(vec![0; 64 * 64 * 4], 64, 64).unwrap();
  measure(&["EncodedImage"], &|cache, i, extreme| {
    let bytes = if extreme { 512 << 10 } else { 4096 };
    cache
      .encoded_image(&pixels, i, || Some(Arc::new(vec![0u8; bytes])))
      .unwrap();
    Vec::new()
  });
  // A list of filters that a picture is encoded under.
  measure(&["EncodedImage"], &|cache, i, extreme| {
    let filters = vec![i as u32; if extreme { 100_000 } else { 2000 }];
    cache
      .encoded_image(&pixels, filters, || Some(Arc::new(vec![0u8; 16])))
      .unwrap();
    Vec::new()
  });
  measure(&["Seen", "PngSegment"], &|cache, i, extreme| {
    let (width, height) = if extreme { (512, 256) } else { (96, 80) };
    let mut state = i as u32 + 1;
    let data = (0..width * height)
      .flat_map(|_| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let [r, g, b, _] = state.to_le_bytes();
        [r, g, b, 255]
      })
      .collect();
    let image = ImageBuffer::from_rgba_bytes(data, width, height).unwrap();
    let bitmap = render(
      RenderOptions::builder()
        .viewport(Viewport::new((width, height)))
        .node(Node::image(ImageSource::Bitmap(Arc::new(image))))
        .fonts(&fonts)
        .cache(cache.clone())
        .build(),
    )
    .unwrap();
    write_image(&bitmap, &mut Vec::new(), OutputFormat::Png).unwrap();
    if i % 2 == 1 {
      for _ in 0..2 {
        write_image(&bitmap, &mut Vec::new(), OutputFormat::Png).unwrap();
      }
    }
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

/// Every kind of rule and value, short and repeated, weighs what it holds or more, but for an eighth
/// that rounding of small lists may take.
#[test]
fn no_stylesheet_holds_more_than_it_is_charged() {
  let _guard = MEASURE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
  let r = |s: &str, n: usize| s.repeat(n);
  let j = |s: &str, n: usize| vec![s; n].join(",");
  let mut failures = Vec::new();
  // What the cache holds for `css` beside an empty cache, and what it is charged.
  let weigh = |css: &str| {
    let empty = released(Cache::default());
    let cache = Cache::default();

    cache.parse_stylesheet(vec![css.to_owned()]);

    let charged = cache.stats().memory.current as isize;

    (released(cache) - empty, charged)
  };
  // The room for more entries that the first one makes. A test that ends beside this one can
  // disturb a count, so it is the median, and a sheet that seems too light is weighed again.
  let mut spare = [(); 5].map(|()| {
    let (live, charged) = weigh("a{}");

    live - charged
  });
  spare.sort_unstable();
  let spare = spare[2];
  let is_too_light = |css: &str| {
    let (live, charged) = weigh(css);

    live - spare > charged + charged / 8
  };

  let animated = format!(
    "@keyframes fade{{{} }} *{{animation:fade 1s linear both}}",
    r("50%{opacity:.5}", 257)
  );
  for sampled in [false, true] {
    let empty = released(Cache::default());
    let cache = Cache::default();
    let sheet = cache.parse_stylesheet(vec![animated.clone()]);
    let charged = cache.stats().memory.current as isize;

    if sampled {
      let fonts = Fonts::default();
      let mut options = RenderOptions::new(&fonts, Node::default());
      options.stylesheet = sheet.clone();
      options.time_ms = 500;
      options.cache = Cache::default();
      takumi::measure(options).unwrap();
    }

    assert_eq!(cache.stats().memory.current as isize, charged);
    drop(sheet);
    let live = released(cache) - empty - spare;
    assert!(
      live <= charged + charged / 8,
      "{live} live, {charged} charged, sampled={sampled}"
    );
  }

  for n in [1usize, 2, 5, 9, 17, 33, 100, 1025] {
    let nest =
      |f: &str, inner: &str| format!("{}{inner}{}", f.repeat(n.min(100)), ")".repeat(n.min(100)));
    let mut v: Vec<(&str, String)> = vec![
      ("grid-template-columns", r("1fr ", n)),
      ("grid-template-columns", r("1px ", n)),
      ("grid-template-columns", r("[a]", n) + " 1px"),
      ("grid-template-columns", format!("repeat({n},1px)")),
      ("grid-template-columns", format!("repeat({n},1px 1fr)")),
      ("grid-template-columns", r("repeat(9999,1px)", n)),
      (
        "grid-template-columns",
        format!("repeat(2,{})", r("1px ", n)),
      ),
      ("grid-template-columns", r("repeat(2,[a]1px[b])", n)),
      ("grid-template-columns", r("minmax(0,1fr)", n)),
      ("grid-template-columns", r("calc(1px + 1%)", n)),
      ("grid-auto-columns", r("1fr ", n)),
      ("grid-template-areas", r("'a' ", n)),
      ("grid-template-areas", format!("'{}'", r("a ", n))),
      ("grid-template-areas", format!("'{}'", r(". ", n))),
      ("grid-template", format!("{} / 1fr", r("'a' 1px ", n))),
      ("grid", r("1px ", n) + "/ 1px"),
      ("background-image", j("none", n)),
      ("background-image", j("url(a)", n)),
      (
        "background-image",
        format!("linear-gradient({})", j("red", n + 1)),
      ),
      ("background-image", j("linear-gradient(red,red)", n)),
      (
        "background-image",
        format!("conic-gradient({})", j("red 0 1%", n + 1)),
      ),
      (
        "background-image",
        format!("radial-gradient({})", j("#000", n + 1)),
      ),
      ("background", j("red", 1)),
      ("background", j("0", n)),
      ("background", j("none", n)),
      ("background", j("a", n)),
      ("mask", j("0", n)),
      ("mask", j("none", n)),
      ("mask-image", j("none", n)),
      ("background-size", j("0", n)),
      ("background-position", j("0", n)),
      ("background-repeat", j("round", n)),
      ("background-clip", j("text", n)),
      ("background-origin", j("border-box", n)),
      ("background-blend-mode", j("hue", n)),
      ("box-shadow", j("0 0", n)),
      ("text-shadow", j("0 0", n)),
      ("filter", r("blur()", n)),
      ("filter", r("sepia()", n)),
      ("filter", r("drop-shadow(0 0)", n)),
      ("backdrop-filter", r("blur()", n)),
      ("transform", r("scale(1)", n)),
      ("transform", r("rotate(0)", n)),
      ("transform", r("matrix(1,0,0,1,0,0)", n)),
      ("transform", r("translate(calc(1px + 1%))", n)),
      ("clip-path", format!("polygon({})", j("0 0", n))),
      ("clip-path", format!("path('{}')", r("M0 0", n))),
      ("clip-path", format!("path('M0 0{}')", r("h1", n))),
      (
        "clip-path",
        format!("path('M0 0{}')", r("a1 1 0 0 0 9 9", n)),
      ),
      ("clip-path", format!("shape(from 0 0,{})", j("close", n))),
      ("d", format!("path('M0 0{}')", r("h1", n))),
      ("offset-path", format!("path('M0 0{}')", r("h1", n))),
      ("stroke-dasharray", r("1 ", n)),
      ("font-family", j("a", n)),
      ("font-feature-settings", j("'aaaa'", n)),
      ("font-variation-settings", j("'aaaa' 1", n)),
      ("animation", j("a", n)),
      ("animation-name", j("a", n)),
      ("animation-duration", j("0s", n)),
      ("animation-timing-function", j("ease", n)),
      (
        "animation-timing-function",
        format!("linear({})", j("0", n + 1)),
      ),
      ("animation-timing-function", j("steps(1)", n)),
      ("animation-iteration-count", j("1", n)),
      ("animation-direction", j("normal", n)),
      ("animation-play-state", j("paused", n)),
      ("animation-fill-mode", j("both", n)),
      ("content", r("'a'", n)),
      ("content", r("counter(a)", n)),
      ("content", r("url(a)", n)),
      ("counter-reset", r("a ", n)),
      ("counter-increment", r("a ", n)),
      ("counter-set", r("a ", n)),
      ("width", format!("calc({}1px)", r("1% + ", n))),
      ("width", format!("min({})", j("1%", n + 1))),
      ("width", format!("max({})", j("1em", n + 1))),
      ("width", nest("calc(", "1% + 1px")),
      ("width", nest("min(1%,", "1px")),
      ("width", nest("abs(", "1% - 1em")),
      ("width", format!("clamp({},1em,1%)", nest("max(1%,", "1px"))),
      ("margin", "calc(1px + 1%) ".repeat(4)),
      ("inset", r("min(1%,1px)", 4)),
      ("padding", "min(1%,1em) ".repeat(4)),
      ("border-radius", "min(1%,1px) ".repeat(4)),
      (
        "color",
        format!(
          "{}red,red{}",
          r("color-mix(in srgb,", n.min(60)),
          r(",red)", n.min(60))
        ),
      ),
      ("color", nest("light-dark(red,", "red")),
      ("border-color", "light-dark(red,blue) ".repeat(4)),
      ("background-color", "oklch(from red l c h)".into()),
      ("color", nest("oklch(from ", "red")),
      ("color-scheme", r("a ", n)),
      ("container-name", r("a ", n)),
      ("mask-composite", j("add", n)),
      ("list-style", "a".into()),
      ("quotes", r("'a' ", n)),
      ("will-change", j("a", n)),
      ("transition", j("a", n)),
      ("page", "a".into()),
      ("hyphenate-character", "'a'".into()),
      ("--a", r("a ", n)),
      ("width", r("var(--a)", n)),
      ("border", "var(--a)".into()),
      ("all", "unset".into()),
      ("font", "1px a".into()),
      ("font", format!("1px {}", j("a", n))),
      ("foo", r("a", n)),
    ];
    let mut sheets: Vec<String> = v.drain(..).map(|(p, x)| format!("a{{{p}:{x}}}")).collect();
    sheets.extend([
      r("a{}", n),
      r("a{color:red}", n),
      r("a{margin:0}", n),
      r("a{all:unset}", n),
      r("a{border:0}", n),
      r("a{mask:none}", n),
      r("a{background:0}", n),
      r("a{font:1px a}", n),
      r("a{inset:0}", n),
      r("a{grid:none}", n),
      r("a{flex:1}", n),
      format!("a{{{}}}", r("grid:none;", n)),
      format!("a{{{}}}", r("mask:0;", n)),
      format!("a{{{}}}", r("border:0;", n)),
      format!("a{{{}}}", r("margin:0;", n)),
      format!("a{{{}}}", r("background:0;", n)),
      format!("a{{{}}}", r("font:1px a;", n)),
      j("a", n) + "{color:red}",
      r("a ", n) + "{color:red}",
      r(".a", n) + "{color:red}",
      r("[a]", n) + "{color:red}",
      r("[a=b]", n) + "{color:red}",
      r("[a|b]", n) + "{color:red}",
      r("::before", 1) + "{color:red}",
      format!(":is({}){{color:red}}", j("a", n)),
      format!(":not({}){{color:red}}", j("*", n)),
      format!(":has({}){{color:red}}", j("a", n)),
      format!(":nth-child(1 of {}){{color:red}}", j("a", n)),
      r(":lang(a)", n) + "{color:red}",
      r(":root", n) + "{color:red}",
      format!(
        "{}a{}{{color:red}}",
        r(":is(", n.min(60)),
        r(")", n.min(60))
      ),
      format!(
        "{}a{}{{color:red}}",
        r(":not(", n.min(60)),
        r(")", n.min(60))
      ),
      format!("{}color:red{}", r("a{", n.min(60)), r("}", n.min(60))),
      format!("a,b{{{}}}", r("&,&{color:red}", n)),
      format!(
        "{}{{color:red}}{}",
        vec!["a,b"; n.min(9)].join("{"),
        r("}", n.min(9) - 1)
      ),
      format!("@media {}{{a{{color:red}}}}", j("all", n)),
      format!("@media (width){}{{a{{color:red}}}}", r("and(width)", n)),
      format!(
        "@media {}(width){}{{a{{color:red}}}}",
        r("(not ", n.min(60)),
        r(")", n.min(60))
      ),
      format!("@media {}{{{}}}", j("all", 100), r("a{color:red}", n)),
      format!(
        "{}a{{color:red}}{}",
        r("@media all{", n.min(60)),
        r("}", n.min(60))
      ),
      r("@media all{a{color:red}}", n),
      format!("@container {}{{a{{color:red}}}}", j("a", n)),
      format!(
        "@container (width>1px){}{{a{{color:red}}}}",
        r("and(width>1px)", n)
      ),
      r("@layer a;", n),
      format!("@layer {};", j("a", n)),
      format!(
        "@layer {}{{a{{color:red}}}}",
        vec!["a"; n.min(100)].join(".")
      ),
      format!(
        "{}a{{color:red}}{}",
        r("@layer a{", n.min(60)),
        r("}", n.min(60))
      ),
      format!(
        "@layer {}{{{}}}",
        vec!["a"; 100].join("."),
        r("a{color:red}", n)
      ),
      r("@keyframes a{}", n),
      format!("@keyframes a{{{}}}", r("to{color:red}", n)),
      format!("@keyframes a{{{}{{color:red}}}}", j("0%", n)),
      r("@property --a{syntax:'*';inherits:true}", n),
      format!(
        "@property --a{{syntax:'{}';inherits:true;initial-value:0}}",
        vec!["<length>"; n].join("|")
      ),
      r("@font-face{font-family:a;src:local(a)}", n),
      format!("@font-face{{font-family:a;src:{}}}", j("url(a)", n)),
      format!(
        "@font-face{{font-family:a;src:url(a);unicode-range:{}}}",
        j("U+1", n)
      ),
      r("@page{}", n),
      format!("@page {}{{margin:0}}", j("a", n)),
      format!("@page{{{}}}", r("@top-left{content:''}", n)),
      r("@page a{size:a4}", n),
      r(":root{--breakpoint-a:1px}", n),
      r("a{foo:1}", n),
      r("}", n),
    ]);
    for css in sheets {
      if is_too_light(&css) && is_too_light(&css) {
        failures.push(format!("{:?} for {css:.60}", weigh(&css)));
      }
    }
  }
  assert!(failures.is_empty(), "{failures:#?}");
}

/// The store itself is most of what small entries take.
#[test]
fn small_entries_stay_within_the_budget() {
  let _guard = MEASURE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
  let pixels = ImageBuffer::from_rgba_bytes(vec![0; 4], 1, 1).unwrap();
  let max_bytes = 4 << 20;
  let new_cache = || CacheOptions::builder().max_bytes(max_bytes).build();
  let empty = released(new_cache());
  let cache = new_cache();

  for i in 0..60_000_u32 {
    cache.encoded_image(&pixels, i, || Some(0_u8)).unwrap();
  }
  let live = released(cache) - empty;

  assert!(live as u64 <= max_bytes * 3 / 2, "{live} live");
}
