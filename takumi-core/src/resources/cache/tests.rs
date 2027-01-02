use std::{hash::Hasher, sync::Arc};

use super::*;
#[cfg(feature = "png")]
use crate::resources::deflate::{PngDeflate, Search};
#[cfg(feature = "svg-raster")]
use crate::{
  Fonts,
  context::{BoxStyle, RenderResources},
  diagnostics::Warning,
  geometry::Size,
  resources::image::{SvgOp, SvgRaster, SvgRasterizer},
  style::{Affine, SizingContext},
  viewport::Viewport,
};
use crate::{
  content_key::tests::with_one_key,
  geometry::{CoverageMask, Placement},
};

/// PNG bytes that decode to a tiny bitmap.
fn png_bytes() -> Vec<u8> {
  ImageBuffer::new(2, 2).unwrap().encode_png().unwrap()
}

fn sized(width: u32, height: u32) -> SizedKey {
  SizedKey::new(0, width, height, ImageScalingAlgorithm::Auto)
}

/// Keeps a `side`×`side` buffer for `source`, `width × height × 4` bytes.
fn keep_buffer(cache: &Cache, source: u64, side: u32) {
  let _ = cache.sized(
    Some(ContentKey::exact(source.into())),
    sized(side, side),
    || Ok(Arc::new(ImageBuffer::new(side, side).unwrap())),
  );
}

/// A miss on a rayon worker whose same-key computation sits below it on the stack computes its
/// own copy instead of waiting for itself.
#[cfg(feature = "rayon")]
#[test]
fn a_worker_never_waits_on_a_key_below_it_on_its_stack() {
  let (done, finished) = std::sync::mpsc::channel();

  std::thread::spawn(move || {
    let pool = rayon::ThreadPoolBuilder::new()
      .num_threads(1)
      .build()
      .unwrap();
    let cache = Cache::default();

    pool.install(|| {
      let _ = cache.sized(Some(ContentKey::exact(1)), sized(2, 2), || {
        rayon::scope(|scope| scope.spawn(|_| keep_buffer(&cache, 1, 2)));
        Ok(Arc::new(ImageBuffer::new(2, 2).unwrap()))
      });
    });
    let _ = done.send(());
  });

  assert!(
    finished
      .recv_timeout(std::time::Duration::from_secs(10))
      .is_ok()
  );
}

/// Runs `run` on a pool of `threads` and fails instead of hanging.
#[cfg(feature = "rayon")]
fn on_pool(threads: usize, run: impl FnOnce() + Send + 'static) {
  let (done, finished) = std::sync::mpsc::channel();
  let worker = std::thread::spawn(move || {
    rayon::ThreadPoolBuilder::new()
      .num_threads(threads)
      .build()
      .unwrap()
      .install(run);
    let _ = done.send(());
  });
  let waited = finished.recv_timeout(std::time::Duration::from_secs(30));

  assert!(
    waited != Err(std::sync::mpsc::RecvTimeoutError::Timeout),
    "a decode waits for itself"
  );
  worker.join().unwrap();
}

/// Frames drawn at once decode their image once, also where nothing is kept, and all take the error
/// of a decode that fails, which the next miss runs again.
#[cfg(feature = "rayon")]
#[test]
fn concurrent_misses_on_workers_share_one_decode() {
  use std::sync::atomic::{AtomicUsize, Ordering};

  use rayon::prelude::*;

  for threads in [1, 2] {
    for max_bytes in [0, CacheOptions::DEFAULT_MAX_BYTES] {
      for fails in [false, true] {
        on_pool(threads, move || {
          let cache: Cache = CacheOptions::builder().max_bytes(max_bytes).build();
          let decodes = AtomicUsize::new(0);
          let draw = || {
            cache.decoded(Some(ContentKey::exact(1)), sized(2, 2), || {
              decodes.fetch_add(1, Ordering::Relaxed);
              // Long enough for every worker to miss while this one decodes.
              std::thread::sleep(std::time::Duration::from_millis(200));
              if fails {
                return Err(ImageError::InvalidAnimation);
              }
              Ok(Arc::new(ImageBuffer::new(2, 2).unwrap()))
            })
          };
          let drawn: Vec<_> = (0..threads).into_par_iter().map(|_| draw()).collect();

          assert!(drawn.iter().all(|image| image.is_err() == fails));

          // On one worker the calls follow each other, so only a kept image spares a decode.
          if threads > 1 {
            assert_eq!(decodes.load(Ordering::Relaxed), 1);
          }

          let before = decodes.load(Ordering::Relaxed);

          if fails {
            assert!(draw().is_err());
            assert_eq!(decodes.load(Ordering::Relaxed), before + 1);
          }
        });
      }
    }
  }
}

#[test]
fn an_uncached_result_is_only_for_the_callers_already_waiting() {
  for mode in [ImageCacheMode::Auto, ImageCacheMode::None] {
    let cache = CacheOptions::builder()
      .images(mode)
      .max_bytes(u64::MAX)
      .build();
    let key = Some(ContentKey::exact(73));

    assert!(
      cache
        .decoded(key, sized(2, 2), || Err(ImageError::InvalidAnimation))
        .is_err()
    );
    assert_eq!(cache.stats().images.current, 0);
    let first = cache
      .decoded(key, sized(2, 2), || {
        Ok(Arc::new(ImageBuffer::new(2, 2).unwrap()))
      })
      .unwrap();
    let second = cache
      .decoded(key, sized(2, 2), || {
        Ok(Arc::new(ImageBuffer::new(2, 2).unwrap()))
      })
      .unwrap();

    assert_eq!(Arc::ptr_eq(&first, &second), mode == ImageCacheMode::Auto);
  }
}

/// A decode does not wait for that of another image.
#[cfg(feature = "rayon")]
#[test]
fn decodes_of_two_images_run_beside_each_other() {
  on_pool(2, || {
    let cache = Cache::default();
    let (started, other) = std::sync::mpsc::channel();
    let (finish, finished) = std::sync::mpsc::channel();
    let decode = |key, run: Box<dyn FnOnce() + Send + '_>| {
      let _ = cache.decoded(Some(ContentKey::exact(key)), sized(2, 2), || {
        run();
        Ok(Arc::new(ImageBuffer::new(2, 2).unwrap()))
      });
    };

    let decode = &decode;

    rayon::join(
      move || {
        decode(
          1,
          Box::new(move || {
            started.send(()).unwrap();
            finished.recv().unwrap();
          }),
        )
      },
      move || {
        other.recv().unwrap();
        decode(2, Box::new(|| {}));
        finish.send(()).unwrap();
      },
    );
  });
}

/// A sheet large enough to compete with images for the pool.
fn keep_sheet(cache: &Cache, seed: u64) -> Arc<StyleSheet> {
  let source = (0..128)
    .map(|i| format!(".s{seed}-{i} {{ color: red; padding: 4px }}"))
    .collect();
  cache.parse_stylesheet(vec![source])
}

/// Keeps a glyph mask of about `bytes` bytes, unique to `seed`.
fn keep_mask(cache: &Cache, seed: u64, bytes: usize) {
  let placement = Placement {
    left: 0,
    top: 0,
    width: 1,
    height: 1,
  };

  cache
    .glyphs()
    .glyph_mask(ContentKey::exact(seed.into()), || CoverageMask {
      alpha: vec![0; bytes - ENTRY_OVERHEAD],
      placement,
    });
}

/// What `cache` holds of the kinds no mode covers, such as stylesheets.
fn other(cache: &Cache) -> CacheKindStats {
  cache.0.pool.kind_stats()[Kind::Other as usize]
}

fn pool_weight(cache: &Cache) -> u64 {
  cache.0.pool.store.weight()
}

/// Whether `cache` still keeps the buffer [`keep_buffer`] kept for `source`.
fn keeps_buffer(cache: &Cache, source: u64, side: u32) -> bool {
  cache
    .0
    .pool
    .get::<Arc<ImageBuffer>>((ContentKey::exact(source.into()), sized(side, side)))
    .is_some()
}

#[test]
fn decodes_and_reuses_on_hit() {
  let cache = Cache::default();
  let bytes = png_bytes();

  let first = cache.decode_image(&bytes, ImageCacheMode::Auto).unwrap();
  let second = cache.decode_image(&bytes, ImageCacheMode::Auto).unwrap();

  match (&first, &second) {
    (ImageSource::Encoded(x), ImageSource::Encoded(y)) => assert!(Arc::ptr_eq(x, y)),
    _ => panic!("expected encoded bitmaps"),
  }
}

#[test]
fn an_uncached_decode_keeps_nothing() {
  let cache = Cache::default();
  let bytes = png_bytes();

  let a = cache.decode_image(&bytes, ImageCacheMode::None).unwrap();
  let b = cache.decode_image(&bytes, ImageCacheMode::None).unwrap();

  match (&a, &b) {
    (ImageSource::Bitmap(x), ImageSource::Bitmap(y)) => assert!(!Arc::ptr_eq(x, y)),
    _ => panic!("expected bitmaps"),
  }
}

/// A rasterizer that draws nothing, for tests of what the cache keeps.
#[cfg(feature = "svg-raster")]
struct BlankRasterizer;

#[cfg(feature = "svg-raster")]
impl SvgRasterizer for BlankRasterizer {
  fn rasterize(
    &self,
    _ops: &[SvgOp],
    _transform: Affine,
    width: u32,
    height: u32,
  ) -> Option<ImageBuffer> {
    ImageBuffer::new(width, height)
  }
}

/// The raster an SVG draws is kept in the cache of the render that draws it, not the one that
/// decoded it.
#[cfg(feature = "svg-raster")]
#[test]
fn an_svg_raster_is_kept_by_the_render_that_draws_it() {
  let decoding = Cache::default();
  let drawing = Cache::default();
  let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"></svg>"#;
  let source = decoding.decode_image(svg, ImageCacheMode::Auto).unwrap();
  let raster = |cache: &Cache| {
    let host = BoxStyle::root(
      RenderResources::builder()
        .fonts(Fonts::default().snapshot())
        .cache(cache.clone())
        .build(),
      SizingContext::builder()
        .viewport(Viewport::new((4, 4)))
        .build(),
    );

    let ImageSource::Svg(svg) = &source else {
      panic!("expected an svg");
    };
    let viewport = Size {
      width: 4.0,
      height: 4.0,
    };

    svg
      .rasterize_cached(
        SvgRaster::whole(viewport, 4, 4),
        ImageScalingAlgorithm::Auto,
        &host,
        &BlankRasterizer,
      )
      .unwrap()
  };

  assert!(Arc::ptr_eq(&raster(&drawing), &raster(&drawing)));
  assert!(!Arc::ptr_eq(&raster(&drawing), &raster(&Cache::default())));
}

#[cfg(feature = "svg-raster")]
#[test]
fn an_svg_raster_without_pixels_is_refused_before_the_rasterizer_runs() {
  let cache = Cache::default();
  let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"></svg>"#;
  let ImageSource::Svg(source) = cache.decode_image(svg, ImageCacheMode::Auto).unwrap() else {
    panic!("expected an svg");
  };
  let host = BoxStyle::root(
    RenderResources::builder()
      .fonts(Fonts::default().snapshot())
      .cache(cache.clone())
      .build(),
    SizingContext::builder()
      .viewport(Viewport::new((4, 4)))
      .build(),
  );
  let viewport = Size {
    width: 4.0,
    height: 4.0,
  };
  let raster = source.rasterize_cached(
    SvgRaster::whole(viewport, 0, 4),
    ImageScalingAlgorithm::Auto,
    &host,
    &BlankRasterizer,
  );

  assert!(matches!(raster, Err(ImageError::InvalidPixmapSize)));
}

#[test]
#[cfg(feature = "svg")]
fn each_svg_reports_its_own_warnings_once() {
  for mode in [ImageCacheMode::Auto, ImageCacheMode::None] {
    let cache = Cache::default();
    let ((), received) = Warnings::collect(|warnings| {
      for width in [10, 20, 10] {
        let svg = format!(
          r#"<svg width="{width}" height="10"><style>rect {{ colr: red }}</style><rect/></svg>"#
        );
        cache
          .decode_image_with_warnings(svg.as_bytes(), mode, None, warnings)
          .unwrap();
      }
    });
    assert_eq!(received.len(), 2);
    assert!(
      received
        .iter()
        .all(|warning| warning.to_string().contains("colr"))
    );
  }
}

#[test]
#[cfg(feature = "svg")]
fn a_cached_svg_reports_its_styles_to_each_render() {
  let cache = Cache::default();
  let svg=br#"<svg width="10" height="10"><style>rect { unknown-sheet: 1 }</style><rect style="unknown-attr: 2"/></svg>"#;
  for _ in 0..2 {
    let (image, received) = Warnings::collect(|warnings| {
      cache.decode_image_with_warnings(svg, ImageCacheMode::Auto, None, warnings)
    });
    image.unwrap();
    assert_eq!(received.len(), 2);
    assert!(received[0].to_string().contains("unknown-attr"));
    assert!(received[1].to_string().contains("unknown-sheet"));
  }
}

/// The nested document is read when the outer one is laid out.
#[test]
#[cfg(feature = "svg")]
fn a_kept_svg_layout_repeats_its_warnings_to_each_render() {
  let cache = Cache::default();
  let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><image width='4' height='4' href=\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'><rect style='unknown-nested: 1'/></svg>\"/></svg>";
  let Ok(ImageSource::Svg(source)) = cache.decode_image(svg.as_bytes(), ImageCacheMode::Auto)
  else {
    unreachable!("valid svg");
  };

  for _ in 0..3 {
    let ((), warnings) = Warnings::collect(|warnings| {
      let host = BoxStyle::root(
        RenderResources::builder()
          .warnings(warnings.clone())
          .fonts(Fonts::default().snapshot())
          .cache(cache.clone())
          .build(),
        SizingContext::builder()
          .viewport(Viewport::new((10, 10)))
          .build(),
      );

      source.picture(
        &host,
        Size {
          width: 10.0,
          height: 10.0,
        },
      );
    });

    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].to_string().contains("unknown-nested"));
  }
}

#[test]
fn a_stylesheet_counts_its_parse_warnings() {
  let cache = Cache::default();
  let css = "div { unknown: 1 }";
  cache.parse_stylesheet(vec![css.to_owned()]);
  assert!(other(&cache).current as usize >= css.len() * 3 + size_of::<Warning>() + "unknown".len());
}

#[test]
fn a_stylesheet_is_parsed_once() {
  let cache = Cache::default();
  let sources = vec![".a { color: red; }".to_string()];

  let first = cache.parse_stylesheet(sources.clone());
  let second = cache.parse_stylesheet(sources);

  assert!(Arc::ptr_eq(&first, &second));
}

#[test]
fn an_image_is_encoded_once_for_its_pixels_and_variant() {
  let cache = Cache::default();
  let image = |pixel: u8| ImageBuffer::from_premultiplied_rgba(vec![pixel; 16], 2, 2).unwrap();
  let encode = |label: &'static str| move || Some(label);

  assert_eq!(
    cache.encoded_image(&image(0), 0_u32, encode("first")),
    Some("first")
  );
  assert_eq!(
    cache.encoded_image(&image(0), 0_u32, || unreachable!()),
    Some("first")
  );
  assert_eq!(
    cache.encoded_image(&image(0), 1_u32, encode("variant")),
    Some("variant")
  );
  assert_eq!(
    cache.encoded_image(&image(1), 0_u32, encode("pixels")),
    Some("pixels")
  );
  assert_eq!(cache.encoded_image(&image(2), 0_u32, || None::<u8>), None);
}

/// A hit compares the source an entry still holds, so each source comes back as itself.
#[test]
fn each_source_comes_back_as_itself() {
  let png = |side| ImageBuffer::new(side, side).unwrap().encode_png().unwrap();
  let svg = |side: u32| {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{side}" height="{side}"/>"#)
      .into_bytes()
  };
  let images = [png(2), png(3), svg(4), svg(5)];
  let classes = ["p-1", "p-2 m-2"].map(Arc::<str>::from);
  let compiled = |cache: &Cache| {
    classes
      .each_ref()
      .map(|source| cache.tailwind().compile(source))
  };
  let apart = compiled(&Cache::default());

  with_one_key(|| {
    let cache = Cache::default();

    for mode in [
      ImageCacheMode::Auto,
      ImageCacheMode::None,
      ImageCacheMode::Auto,
    ] {
      for (bytes, side) in images.iter().zip([2.0, 3.0, 4.0, 5.0]) {
        let source = cache.decode_image(bytes, mode).unwrap();

        assert_eq!(source.dimensions(), (side, side));
      }
    }

    let cache = Cache::default();

    assert_eq!(compiled(&cache), apart);
    assert_eq!(compiled(&cache), apart);
  });
}

/// Two variants that hash alike still encode apart, since a hit compares the variant itself.
#[test]
fn a_variant_hash_collision_encodes_anew() {
  #[derive(PartialEq, Eq)]
  struct Colliding(u8);

  impl HeapSize for Colliding {
    fn heap_bytes(&self) -> usize {
      0
    }
  }

  impl Hash for Colliding {
    fn hash<H: Hasher>(&self, state: &mut H) {
      state.write_u8(0);
    }
  }

  let cache = Cache::default();
  let image = ImageBuffer::from_premultiplied_rgba(vec![0; 4], 1, 1).unwrap();

  assert_eq!(
    cache.encoded_image(&image, Colliding(1), || Some("one")),
    Some("one")
  );
  assert_eq!(
    cache.encoded_image(&image, Colliding(2), || Some("two")),
    Some("two")
  );
  assert_eq!(
    cache.encoded_image(&image, Colliding(1), || unreachable!()),
    Some("one")
  );
}

#[test]
fn an_entry_can_fill_the_entire_budget() {
  let probe = Cache::default();

  keep_buffer(&probe, 1, 5000);

  let cache = CacheOptions::builder()
    .max_bytes(pool_weight(&probe))
    .build();

  keep_buffer(&cache, 1, 5000);

  assert!(keeps_buffer(&cache, 1, 5000));
}

#[test]
fn pinned_and_leased_fonts_leave_the_budget_available_for_images() {
  let cache = CacheOptions::builder().max_bytes(2 << 20).build();
  let lease = cache.fonts().keep(ContentKey::exact(1), 64 << 20);

  drop(cache.fonts().keep(ContentKey::exact(2), 64 << 20));
  drop(cache.fonts().keep(ContentKey::exact(3), 1 << 20));
  assert!(cache.fonts().pin(ContentKey::exact(3), true));
  keep_buffer(&cache, 1, 700);

  assert!(keeps_buffer(&cache, 1, 700));
  assert!(cache.fonts().is_held(ContentKey::exact(1)));
  assert_eq!(cache.stats().fonts.current, 65 << 20);

  drop(lease);

  assert!(keeps_buffer(&cache, 1, 700));
  assert_eq!(cache.fonts().take_evicted(), [2, 1].map(ContentKey::exact));
  assert_eq!(cache.stats().fonts.current, 1 << 20);
}

#[test]
fn a_zero_size_keeps_nothing() {
  let cache = CacheOptions::builder().max_bytes(0).build();
  let bytes = png_bytes();
  let sheet = || cache.parse_stylesheet(vec![".a { color: red }".to_owned()]);

  let a = cache.decode_image(&bytes, ImageCacheMode::Auto).unwrap();
  let b = cache.decode_image(&bytes, ImageCacheMode::Auto).unwrap();

  match (&a, &b) {
    (ImageSource::Encoded(x), ImageSource::Encoded(y)) => assert!(!Arc::ptr_eq(x, y)),
    _ => panic!("expected encoded bitmaps"),
  }
  assert!(!Arc::ptr_eq(&sheet(), &sheet()));
}

#[test]
fn a_kind_of_mode_none_keeps_none_of_its_kind() {
  let cache = CacheOptions::builder().images(ImageCacheMode::None).build();
  let bytes = png_bytes();
  let sheet = || cache.parse_stylesheet(vec![".a { color: red }".to_owned()]);

  let a = cache.decode_image(&bytes, ImageCacheMode::Auto).unwrap();
  let b = cache.decode_image(&bytes, ImageCacheMode::Auto).unwrap();

  match (&a, &b) {
    (ImageSource::Encoded(x), ImageSource::Encoded(y)) => assert!(!Arc::ptr_eq(x, y)),
    _ => panic!("expected encoded bitmaps"),
  }
  assert!(Arc::ptr_eq(&sheet(), &sheet()));
}

#[test]
fn eviction_stays_within_the_size() {
  let max_bytes = 4096;
  let cache = CacheOptions::builder().max_bytes(max_bytes).build();

  for source in 0..64 {
    keep_buffer(&cache, source, 16);
  }

  assert!(pool_weight(&cache) <= max_bytes);
}

#[test]
fn kinds_share_the_pool() {
  let max_bytes = 4 << 20;
  let cache = CacheOptions::builder().max_bytes(max_bytes).build();
  let images_kept = || {
    (0..4)
      .filter(|&source| keeps_buffer(&cache, source, 512))
      .count()
  };

  // An image drawn once would only be on trial.
  for source in (0..4).flat_map(|source| [source; 2]) {
    keep_buffer(&cache, source, 512);
  }
  assert!(pool_weight(&cache) > 3 << 20);

  for seed in 0..64 {
    keep_sheet(&cache, seed);
  }

  assert!(images_kept() < 4);
  assert!(Arc::ptr_eq(
    &keep_sheet(&cache, 63),
    &keep_sheet(&cache, 63)
  ));
  assert!(pool_weight(&cache) <= max_bytes);
}

#[test]
fn stats_count_each_kind_apart() {
  let cache = CacheOptions::builder().max_bytes(1 << 20).build();
  let bytes = png_bytes();

  for _ in 0..2 {
    cache.decode_image(&bytes, ImageCacheMode::Auto).unwrap();
    keep_sheet(&cache, 0);
  }

  let stats = cache.stats();

  assert_eq!((stats.images.hits, stats.images.misses), (1, 1));
  let sheets = other(&cache);

  assert_eq!((sheets.hits, sheets.misses), (1, 1));
  assert_eq!(sheets.evictions, 0);
  assert!(sheets.current > 0);
  assert_eq!(stats.memory.current, stats.images.current + sheets.current);

  for source in 0..8 {
    keep_buffer(&cache, source, 256);
  }

  let stats = cache.stats();

  assert!(stats.images.evictions >= 4, "{}", stats.images.evictions);
  assert!(stats.memory.current <= 1 << 20);
  assert!(stats.memory.high >= stats.memory.current);
}

/// Sets the old process-wide glyph size, which every cache built after it in this process takes.
#[test]
fn the_old_glyph_setter_turns_glyphs_off_at_zero() {
  let keeps_glyphs = |cache: Cache| {
    keep_mask(&cache, 0, 4 << 10);
    cache.stats().glyphs.current > 0
  };

  #[allow(deprecated)]
  glyph_cache::set_glyph_cache_max_bytes(0);

  let off = keeps_glyphs(Cache::default());
  let kept = keeps_glyphs(CacheOptions::builder().glyphs(ImageCacheMode::Auto).build());

  #[allow(deprecated)]
  glyph_cache::set_glyph_cache_max_bytes(8 << 20);

  assert!(!off);
  assert!(kept);
  assert!(keeps_glyphs(Cache::default()));
}

#[test]
fn a_shared_cache_is_one_cache() {
  let bytes = png_bytes();
  let first = Cache::shared()
    .decode_image(&bytes, ImageCacheMode::Auto)
    .unwrap();
  let second = Cache::shared()
    .decode_image(&bytes, ImageCacheMode::Auto)
    .unwrap();

  match (&first, &second) {
    (ImageSource::Encoded(x), ImageSource::Encoded(y)) => assert!(Arc::ptr_eq(x, y)),
    _ => panic!("expected encoded bitmaps"),
  }
}

/// Images nobody draws twice take an eighth of the cache, and one that returns is kept.
#[test]
fn images_drawn_once_leave_room() {
  let side = 512;
  let bytes = u64::from(side) * u64::from(side) * 4;
  let cache = CacheOptions::builder().max_bytes(bytes * 32).build();
  let decoded = std::cell::Cell::new(0);
  let draw = |id: u128| {
    let _ = cache.decoded(Some(ContentKey::exact(id)), sized(side, side), || {
      decoded.set(decoded.get() + 1);
      Ok(Arc::new(
        ImageBuffer::from_premultiplied_rgba(vec![0; bytes as usize], side, side).unwrap(),
      ))
    });
  };

  (0..40).for_each(draw);
  assert!(cache.stats().images.current <= bytes * 4);

  // Image 0 has left. It decodes once more, and stays through the images after it.
  draw(0);
  (100..140).for_each(draw);
  draw(0);
  assert_eq!(decoded.get(), 40 + 1 + 40);

  // An image drawn again while it is still on trial stays too.
  draw(139);
  (200..240).for_each(draw);
  draw(139);
  assert_eq!(decoded.get(), 40 + 1 + 40 + 40);
}

#[cfg(feature = "png")]
#[test]
fn buffer_reserve_bounds_kept_bytes_and_reports_in_stats() {
  let mut pool = Pool::new(CacheOptions::default());
  let s = Search {
    good: 4,
    lazy: 4,
    nice: 16,
    chain: 6,
  };
  let r = pool.reserve.get_or_insert_with(Reserve::default);
  r.put_bytes(Vec::with_capacity(4 << 20));
  r.put_deflate(PngDeflate::new(s));
  pool.kept_one();
  let kept = pool.stats().memory.current;
  assert!((4 << 20..=RESERVE_BYTES).contains(&kept) && pool.stats().memory.high == kept);
  let r = pool.reserve.as_ref().unwrap();
  assert!(r.take_bytes(3 << 20).is_some() && r.take_deflate(s).is_some());
  assert_eq!(pool.stats().memory.current, 0);
  for _ in 0..8 {
    r.put_bytes(Vec::with_capacity(3 << 20));
    r.put_deflate(PngDeflate::new(s));
  }
  assert!(pool.reserve_bytes() <= RESERVE_BYTES);
  let small = CacheOptions {
    max_bytes: CacheOptions::DEFAULT_MAX_BYTES - 1,
    ..Default::default()
  };
  assert!(Pool::new(small).reserve.is_none());
}
