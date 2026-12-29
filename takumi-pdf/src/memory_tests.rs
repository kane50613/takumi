//! A render's live heap bytes stay flat across the pages of each pass over a long document.

use std::{
  alloc::{GlobalAlloc, Layout, System},
  cell::{Cell, RefCell},
};
use takumi_core::diagnostics::Warnings;

use takumi_core::{
  RenderOptions,
  html::{FromHtmlOptions, from_html},
  viewport::Viewport,
};

use crate::{PageMargins, PageOptions, PdfOptions, render_settling, test_support::load_fonts};

thread_local! {
  static LIVE_BYTES: Cell<isize> = const { Cell::new(0) };
}

fn live_bytes() -> isize {
  LIVE_BYTES.with(Cell::get)
}

fn add_live_bytes(delta: isize) {
  LIVE_BYTES.with(|live| live.set(live.get() + delta));
}

/// Counts the bytes the current thread holds, so tests running beside this one do not move it.
struct CountingAllocator;

// SAFETY: every method forwards to `System` with the caller's arguments, only counting bytes.
unsafe impl GlobalAlloc for CountingAllocator {
  unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
    add_live_bytes(layout.size() as isize);
    // SAFETY: the caller meets `GlobalAlloc::alloc`'s contract, which `System` shares.
    unsafe { System.alloc(layout) }
  }

  unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
    add_live_bytes(-(layout.size() as isize));
    // SAFETY: `ptr` came from `System` through this allocator, with the same `layout`.
    unsafe { System.dealloc(ptr, layout) }
  }

  unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
    add_live_bytes(layout.size() as isize);
    // SAFETY: the caller meets `GlobalAlloc::alloc_zeroed`'s contract, which `System` shares.
    unsafe { System.alloc_zeroed(layout) }
  }

  unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
    add_live_bytes(new_size as isize - layout.size() as isize);
    // SAFETY: `ptr` came from `System` with `layout`, and the caller meets `realloc`'s contract.
    unsafe { System.realloc(ptr, layout, new_size) }
  }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn sections(count: usize) -> String {
  let sections: String = (0..count)
    .map(|index| {
      format!(
        "<section><h2>Section {index}</h2><p>Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua.</p></section>"
      )
    })
    .collect();

  format!(r#"<div style="font-size: 12px">{sections}</div>"#)
}

/// Live bytes after the early and the late page of each layout pass over the document.
fn live_bytes_per_pass(source: &str, early: usize, late: usize) -> Vec<[isize; 2]> {
  let (fonts, _) = load_fonts();
  let options = PdfOptions::builder()
    .document(RenderOptions::new(
      &fonts,
      from_html(source, FromHtmlOptions::default()).expect("parse the document"),
    ))
    .page(PageOptions {
      width: 320.0,
      height: 240.0,
      margin: PageMargins::uniform(24.0),
    })
    .header(
      from_html(
        r#"<div>Page <span class="pageNumber"></span> of <span class="totalPages"></span></div>"#,
        FromHtmlOptions::default(),
      )
      .expect("parse the header"),
    )
    .build();
  let passes = RefCell::new(Vec::new());

  render_settling(
    options,
    false,
    &|layout| {
      let pages = layout.page_count();
      let mut passes = passes.borrow_mut();

      if pages == 1 {
        passes.push([0, 0]);
      }
      if let Some(pass) = passes.last_mut() {
        if pages == early {
          pass[0] = live_bytes();
        } else if pages == late {
          pass[1] = live_bytes();
        }
      }
      layout.settled_pages()
    },
    &Warnings::empty(),
  )
  .expect("the document renders");
  passes.into_inner()
}

#[test]
fn a_total_pages_document_keeps_live_bytes_flat_through_both_passes() {
  const EARLY_PAGE: usize = 50;
  const LATE_PAGE: usize = 200;

  let passes = live_bytes_per_pass(&sections(700), EARLY_PAGE, LATE_PAGE);

  assert_eq!(passes.len(), 2, "one pass counts, one draws");
  for (pass, [early, late]) in passes.into_iter().enumerate() {
    assert!(
      early > 0 && late > 0,
      "pass {pass} has fewer than {LATE_PAGE} pages"
    );
    assert!(
      late <= early + early / 10,
      "pass {pass} grew from {early} bytes after page {EARLY_PAGE} to {late} after page {LATE_PAGE}"
    );
  }
}

/// Live bytes a render of `source` leaves behind once its PDF is dropped, after a warm-up render
/// fills the caches it shares with later renders.
fn live_bytes_left_by(source: &str) -> isize {
  let (fonts, _) = load_fonts();
  let render_once = || {
    let options = PdfOptions::from(
      RenderOptions::builder()
        .node(from_html(source, FromHtmlOptions::default()).expect("parse the document"))
        .viewport(Viewport::new((200, 100)))
        .fonts(&fonts)
        .build(),
    );

    drop(crate::render(options, &Warnings::empty()).expect("the document renders"));
  };

  render_once();
  let before = live_bytes();
  render_once();
  live_bytes() - before
}

#[test]
fn a_gradient_with_many_stops_frees_its_function_once_written() {
  let left = live_bytes_left_by(
    r#"<div style="width: 200px; height: 100px; background-image: conic-gradient(red 0%, yellow 25%, green 50%, blue 75%, red 100%)"></div>"#,
  );

  assert!(left <= 0, "the render left {left} bytes behind");
}
