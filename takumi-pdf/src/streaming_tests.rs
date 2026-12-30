//! A page drawn as soon as no later page paints on it comes out as it does when the layout runs
//! to its end first.

use std::{
  cell::Cell,
  io::{self, ErrorKind, Write},
};
use takumi_core::diagnostics::Warnings;

use takumi_core::{
  Fonts, RenderOptions,
  html::{FromHtmlOptions, from_html},
  layout::paged_layout::PagedLayout,
  resources::font::FontResource,
  viewport::Viewport,
};

use crate::{
  PageMargin, PageMargins, PageOptions, PageRange, PdfError, PdfOptions, RenderedPdf, Tagging,
  render, render_document, render_settling, render_to, test_support::fonts, write_settling,
};

const PAGE: PageOptions = PageOptions {
  width: 320.0,
  height: 240.0,
  margin: PageMargins::uniform(24.0),
};

fn options<'f>(source: &str, fonts: &'f Fonts) -> PdfOptions<'f> {
  PdfOptions::builder()
    .document(RenderOptions::new(
      fonts,
      from_html(source, FromHtmlOptions::default()).expect("parse the document"),
    ))
    .page(PAGE)
    .producer("takumi-pdf test".to_string())
    .build()
}

/// A page of lines for each of `sections`, each starting on a page of its own.
fn sections(head: &str, sections: &[(&str, usize)], tail: &str) -> String {
  let sections: String = sections
    .iter()
    .map(|&(title, lines)| {
      let lines: String = (1..=lines)
        .map(|line| format!("<div>{title}, line {line}</div>"))
        .collect();

      format!(
        r#"<div id="{title}" style="display: flex; flex-direction: column; break-before: page;"><h2 style="font-size: 18px; margin: 0;">{title}</h2>{lines}</div>"#
      )
    })
    .collect();

  format!(
    r#"<div style="display: flex; flex-direction: column; width: 100%; font-size: 14px; color: #141414;">{head}{sections}{tail}</div>"#
  )
}

fn page_count(pdf: &[u8]) -> usize {
  let text = String::from_utf8_lossy(pdf);
  let start = text.find("/Type/Pages/Count ").expect("a page tree") + "/Type/Pages/Count ".len();

  text[start..]
    .chars()
    .take_while(char::is_ascii_digit)
    .collect::<String>()
    .parse()
    .expect("a page count")
}

/// How the document renders, with the pages the last layout had laid out when the first was
/// drawn.
struct Rendered {
  pdf: Vec<u8>,
  pages: usize,
  /// How many times the content was laid out, the last being the one that draws.
  layouts: usize,
  laid_at_first_page: usize,
}

fn render_drawing_as_settled(options: PdfOptions<'_>) -> Rendered {
  let laid_at_first_page = Cell::new(usize::MAX);
  let layouts = Cell::new(0);
  let pdf = render_settling(
    options,
    true,
    &|layout| {
      let settled = layout.settled_pages();

      if layout.page_count() == 1 {
        layouts.set(layouts.get() + 1);
        laid_at_first_page.set(usize::MAX);
      }
      if settled > 0 {
        laid_at_first_page.set(laid_at_first_page.get().min(layout.page_count()));
      }
      settled
    },
    &Warnings::empty(),
  )
  .expect("the document renders");

  assert_eq!(pdf.page_count, page_count(&pdf.bytes));
  Rendered {
    pages: pdf.page_count,
    pdf: pdf.bytes,
    layouts: layouts.get(),
    laid_at_first_page: laid_at_first_page.get(),
  }
}

/// The document with the layout run to its end before the first page is drawn.
fn render_after_layout(options: PdfOptions<'_>) -> RenderedPdf {
  render_settling(
    options,
    true,
    &|layout: &PagedLayout<'_>| {
      if layout.is_finished() {
        layout.page_count()
      } else {
        0
      }
    },
    &Warnings::empty(),
  )
  .expect("the document renders")
}

/// Renders the document both ways and checks the bytes, and returns how the first went.
fn assert_draws_like_after_layout(
  name: &str,
  configure: impl Fn(&Fonts) -> PdfOptions<'_>,
) -> Rendered {
  let fonts = fonts();
  let rendered = render_drawing_as_settled(configure(&fonts));
  let whole = render_after_layout(configure(&fonts));

  assert!(
    rendered.pdf == whole.bytes,
    "{name} draws differently as it is laid out"
  );
  assert_eq!(
    rendered.pdf,
    render(configure(&fonts), &Warnings::empty()).expect("the document renders"),
    "{name} draws differently through render"
  );
  rendered
}

const ALL_SECTIONS: [(&str, usize); 6] =
  [("a", 4), ("b", 4), ("c", 4), ("d", 4), ("e", 4), ("f", 4)];

fn plain_document() -> String {
  sections("", &ALL_SECTIONS, "")
}

#[test]
fn a_plain_long_document_draws_its_first_page_before_layout_ends() {
  let source = plain_document();
  let rendered =
    assert_draws_like_after_layout("a plain document", |fonts| options(&source, fonts));

  assert_eq!(rendered.pages, 6);
  assert!(
    rendered.laid_at_first_page < rendered.pages,
    "{} of {} pages were laid out",
    rendered.laid_at_first_page,
    rendered.pages
  );
}

#[test]
fn headings_and_ids_are_summarized_as_pages_draw() {
  let source = sections(
    r#"<h1 id="top" style="font-size: 22px; margin: 0;">Report</h1>"#,
    &[("a", 4), ("b", 4), ("c", 4), ("d", 4), ("e", 4)],
    "",
  );
  let rendered = assert_draws_like_after_layout("headings and ids", |fonts| {
    let mut options = options(&source, fonts);

    options.outline = true;
    options.tagged = Tagging::On;
    options
  });

  assert!(rendered.laid_at_first_page < rendered.pages);
}

#[test]
fn dropped_pages_draw_nothing_and_still_count() {
  let source = plain_document();
  let rendered = assert_draws_like_after_layout("page ranges", |fonts| {
    let mut options = options(&source, fonts);

    options.page_ranges = Some(vec![
      PageRange::single(1),
      PageRange::single(3),
      PageRange {
        from: Some(5),
        to: None,
      },
    ]);
    options
  });

  assert_eq!(rendered.pages, 4);
  assert!(rendered.laid_at_first_page < 6);
}

#[test]
fn a_total_pages_band_draws_its_first_page_before_the_second_pass_ends() {
  let source = plain_document();
  let rendered = assert_draws_like_after_layout("a total pages band", |fonts| {
    let mut options = options(&source, fonts);

    options.header = Some(
      from_html(
        r#"<div>Page <span class="pageNumber"></span> of <span class="totalPages"></span></div>"#,
        FromHtmlOptions::default(),
      )
      .expect("parse the header"),
    );
    options
  });

  assert_eq!(rendered.pages, 6);
  assert_eq!(rendered.layouts, 2, "one pass counts, one draws");
  assert!(
    rendered.laid_at_first_page < rendered.pages,
    "{} of {} pages were laid out",
    rendered.laid_at_first_page,
    rendered.pages
  );
}

#[test]
fn a_page_number_band_draws_its_first_page_before_layout_ends() {
  let source = plain_document();
  let rendered = assert_draws_like_after_layout("a page number band", |fonts| {
    let mut options = options(&source, fonts);

    options.footer = Some(
      from_html(
        r#"<div style="text-align: right;">Page <span class="pageNumber"></span></div>"#,
        FromHtmlOptions::default(),
      )
      .expect("parse the footer"),
    );
    options
  });

  assert_eq!(rendered.layouts, 2);
  assert!(rendered.laid_at_first_page < rendered.pages);
}

#[test]
fn a_band_that_grows_with_the_page_count_settles_before_the_pages_draw() {
  let lines: String = (0..110)
    .map(|line| format!("<div>line {line}</div>"))
    .collect();
  let source = format!(r#"<div style="font-size: 14px">{lines}</div>"#);
  let rendered = assert_draws_like_after_layout("a band that wraps at ten pages", |fonts| {
    let mut options = options(&source, fonts);

    options.page = Some(PageOptions {
      margin: PageMargins {
        bottom: PageMargin::Auto,
        ..PageMargins::uniform(24.0)
      },
      ..PAGE
    });
    options.footer = Some(
      from_html(
        r#"<div style="width: 80px; font-size: 14px;">Page <span class="pageNumber"></span> of <span class="totalPages"></span></div>"#,
        FromHtmlOptions::default(),
      )
      .expect("parse the footer"),
    );
    options
  });

  assert!(rendered.pages >= 10, "{} pages", rendered.pages);
  assert_eq!(rendered.layouts, 3, "two passes count, one draws");
  assert!(rendered.laid_at_first_page < rendered.pages);
}

#[test]
fn a_band_that_grows_under_a_fixed_margin_does_not_count_the_pages_again() {
  let lines: String = (0..110)
    .map(|line| format!("<div>line {line}</div>"))
    .collect();
  let source = format!(r#"<div style="font-size: 14px">{lines}</div>"#);
  let rendered = assert_draws_like_after_layout(
    "a band that wraps under a fixed margin",
    |fonts| {
      let mut options = options(&source, fonts);

      options.page = Some(PageOptions {
        margin: PageMargins::uniform(24.0),
        ..PAGE
      });
      options.footer = Some(
      from_html(
        r#"<div style="width: 80px; font-size: 14px;">Page <span class="pageNumber"></span> of <span class="totalPages"></span></div>"#,
        FromHtmlOptions::default(),
      )
      .expect("parse the footer"),
    );
      options
    },
  );

  assert!(rendered.pages >= 10, "{} pages", rendered.pages);
  assert_eq!(rendered.layouts, 2, "one pass counts, one draws");
  assert!(rendered.laid_at_first_page < rendered.pages);
}

#[test]
fn a_link_to_a_later_page_draws_its_first_page_before_layout_ends() {
  let source = sections(
    r##"<a href="#f" style="display: flex;">To the end</a><a href="#missing" style="display: flex;">Nowhere</a>"##,
    &ALL_SECTIONS,
    "",
  );
  let rendered = assert_draws_like_after_layout("a forward link", |fonts| options(&source, fonts));

  assert_eq!(rendered.layouts, 2, "one pass finds the anchors, one draws");
  assert!(rendered.laid_at_first_page < rendered.pages);
}

#[test]
fn a_link_to_an_earlier_page_draws_its_first_page_before_layout_ends() {
  let source = sections(
    "",
    &ALL_SECTIONS,
    r##"<a href="#a" style="display: flex;">Back to the start</a>"##,
  );
  let rendered = assert_draws_like_after_layout("a backward link", |fonts| options(&source, fonts));

  assert_eq!(rendered.layouts, 2);
  assert!(rendered.laid_at_first_page < rendered.pages);
}

#[test]
fn a_link_to_a_dropped_page_loses_its_annotation() {
  let source = sections(
    r##"<a href="#f" style="display: flex;">To the end</a><a href="#a" style="display: flex;">To the start</a>"##,
    &ALL_SECTIONS,
    "",
  );
  let rendered = assert_draws_like_after_layout("a link to a dropped page", |fonts| {
    let mut options = options(&source, fonts);

    options.page_ranges = Some(vec![
      PageRange {
        from: None,
        to: Some(3),
      },
      PageRange::single(5),
    ]);
    options
  });

  assert_eq!(rendered.pages, 4);
  assert_eq!(
    String::from_utf8_lossy(&rendered.pdf)
      .matches("/Subtype/Link")
      .count(),
    1,
    "only the link to the start keeps its annotation"
  );
  assert!(rendered.laid_at_first_page < 6);
}

#[test]
fn a_tagged_document_with_an_outline_and_links_draws_before_layout_ends() {
  let source = sections(
    r##"<h1 id="top" style="font-size: 22px; margin: 0;">Report</h1><a href="#e" style="display: flex;">To the fifth section</a><a href="https://example.com/report" style="display: flex;">Online</a>"##,
    &ALL_SECTIONS,
    r##"<a href="#top" style="display: flex;">Back to the top</a>"##,
  );
  let rendered = assert_draws_like_after_layout("a tagged document with links", |fonts| {
    let mut options = options(&source, fonts);

    options.outline = true;
    options.tagged = Tagging::On;
    options
  });

  assert_eq!(rendered.layouts, 2);
  assert!(rendered.laid_at_first_page < rendered.pages);
  assert!(String::from_utf8_lossy(&rendered.pdf).contains("/StructTreeRoot"));
}

#[test]
fn a_link_beside_a_total_pages_band_and_target_counters_draws_before_layout_ends() {
  let source = sections(
    r##"<a href="#d" style="display: flex; column-gap: 4px;">Section d on page <span class="targetPageNumber"></span></a>"##,
    &ALL_SECTIONS,
    r#"<div>Page <span class="pageNumber"></span> of <span class="totalPages"></span></div>"#,
  );
  let rendered = assert_draws_like_after_layout("links and counters", |fonts| {
    let mut options = options(&source, fonts);

    options.footer = Some(
      from_html(
        r#"<div>Page <span class="pageNumber"></span> of <span class="totalPages"></span></div>"#,
        FromHtmlOptions::default(),
      )
      .expect("parse the footer"),
    );
    options
  });

  assert_eq!(rendered.layouts, 3, "two passes number, one draws");
  assert!(rendered.laid_at_first_page < rendered.pages);
}

#[test]
fn content_counters_draw_their_first_page_before_the_last_layout_ends() {
  let source = sections(
    "",
    &[("a", 4), ("b", 4), ("c", 4)],
    r#"<div>Page <span class="pageNumber"></span> of <span class="totalPages"></span></div>"#,
  );
  let rendered =
    assert_draws_like_after_layout("content counters", |fonts| options(&source, fonts));

  assert_eq!(rendered.pages, 3);
  assert_eq!(rendered.layouts, 3, "two passes number, one draws");
  assert!(rendered.laid_at_first_page < rendered.pages);
}

/// `lines` lines, then a tail whose width fits the page count in roman numerals only up to a
/// point, so that numbering the page count can move it.
fn numbered_tail(lines: usize, tail_width: usize) -> String {
  let lines: String = (1..=lines)
    .map(|line| format!("<div>line {line}</div>"))
    .collect();

  format!(
    r#"<div style="width: 100%; font-size: 14px;">{lines}<div style="width: {tail_width}px;">Total <span class="totalPages lower-roman"></span></div></div>"#
  )
}

#[test]
fn counters_that_move_the_page_count_are_numbered_again_before_the_pages_draw() {
  let source = numbered_tail(83, 40);
  let rendered =
    assert_draws_like_after_layout("counters that move", |fonts| options(&source, fonts));

  assert_eq!(rendered.layouts, 4, "three passes number, one draws");
  assert!(rendered.laid_at_first_page < rendered.pages);
}

#[test]
fn counters_that_never_settle_lay_out_to_the_end() {
  let source = numbered_tail(95, 46);
  let rendered = assert_draws_like_after_layout("counters that never settle", |fonts| {
    options(&source, fonts)
  });

  assert_eq!(rendered.layouts, 3, "the last layout never asks the hook");
}

#[test]
fn a_transform_that_paints_pages_back_holds_every_page_until_layout_ends() {
  let source = sections("", &[("a", 3), ("b", 3), ("c", 3), ("d", 3)], "").replace(
    "d, line 3</div>",
    r#"d, line 3</div><div style="width: 120px; height: 30px; background-color: rgb(200, 40, 40); transform: translateY(-576px);"></div>"#,
  );
  let rendered = assert_draws_like_after_layout("a transform", |fonts| options(&source, fonts));

  assert_eq!(rendered.laid_at_first_page, rendered.pages);
}

#[test]
fn a_child_held_to_the_bottom_of_a_relative_root_holds_every_page_until_layout_ends() {
  let lines: String = (1..=40)
    .map(|line| format!("<div>Line {line}</div>"))
    .collect();
  let source = format!(
    r#"<div style="position: relative; display: flex; flex-direction: column; width: 100%; font-size: 14px;">{lines}<div style="position: absolute; bottom: 0; height: 24px;">Held</div></div>"#
  );
  let rendered = assert_draws_like_after_layout("a held child", |fonts| options(&source, fonts));

  assert_eq!(rendered.laid_at_first_page, rendered.pages);
}

#[test]
fn a_long_document_of_every_kind_of_box_draws_like_after_layout() {
  let rows: String = (0..110)
    .map(|row| format!("<tr><td>row {row}</td><td>cell</td></tr>"))
    .collect();
  let blocks: String = (0..120)
    .map(|index| {
      format!(
        r#"<section><h2 style="margin: 0">Section {index}</h2><p style="margin: 0">Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor</p><div style="position: relative; height: 20px"><span style="position: absolute; right: 0; top: 0">badge {index}</span></div><div style="display: flex"><div>left {index}</div><div>right</div></div><div style="float: left; width: 40px">float</div><span style="display: inline-block; width: 60px">inline {index}</span></section>"#
      )
    })
    .collect();
  let source = format!(
    r#"<div style="font-size: 14px"><table><thead><tr><th>Name</th><th>Value</th></tr></thead><tfoot><tr><td>Sum</td><td>0</td></tr></tfoot><tbody>{rows}</tbody></table>{blocks}<p>The end</p></div>"#
  );
  let rendered = assert_draws_like_after_layout("a long document", |fonts| options(&source, fonts));

  assert!(
    rendered.pages > 60,
    "the document has {} pages",
    rendered.pages
  );
  assert!(
    rendered.laid_at_first_page < rendered.pages,
    "{} of {} pages were laid out",
    rendered.laid_at_first_page,
    rendered.pages
  );
}

#[test]
fn a_long_document_with_a_fixed_box_draws_like_after_layout() {
  let lines: String = (0..200)
    .map(|line| format!("<div>line {line}</div>"))
    .collect();
  let source = format!(
    r#"<div style="font-size: 14px"><div style="position: fixed; top: 0; left: 0"><div>Running head</div></div>{lines}</div>"#
  );
  let rendered = assert_draws_like_after_layout("a fixed box", |fonts| options(&source, fonts));

  assert!(
    rendered.pages > 10,
    "the document has {} pages",
    rendered.pages
  );
}

#[test]
fn an_absolute_box_found_on_a_later_page_holds_the_pages_of_its_containing_block_until_then() {
  let lines = |range: std::ops::RangeInclusive<usize>| -> String {
    range
      .map(|line| format!("<div>Line {line}</div>"))
      .collect()
  };
  let source = format!(
    r#"<div style="position: relative; width: 100%; font-size: 14px;">{}<div style="position: absolute; top: 10px; left: 0; width: 60px; height: 20px; background-color: rgb(200, 40, 40);"></div>{}</div>"#,
    lines(1..=40),
    lines(41..=50)
  );
  let rendered = assert_draws_like_after_layout("an absolute box of a long block", |fonts| {
    options(&source, fonts)
  });
  let fonts = fonts();
  let next_page_laid = render_settling(
    options(&source, &fonts),
    true,
    &|layout| {
      if layout.is_finished() {
        layout.page_count()
      } else {
        layout.page_count() - 1
      }
    },
    &Warnings::empty(),
  )
  .expect("the document renders");

  assert!(rendered.pages > 3);
  assert_ne!(
    next_page_laid.bytes, rendered.pdf,
    "the box paints on a page before the one that lays it out"
  );
  assert!(rendered.laid_at_first_page > 3);
}

#[test]
fn an_invalid_page_range_fails_before_any_page_is_laid_out() {
  let source = plain_document();
  let fonts = fonts();

  for range in [
    PageRange::single(0),
    PageRange {
      from: Some(3),
      to: Some(2),
    },
  ] {
    let asked = Cell::new(0);
    let mut options = options(&source, &fonts);

    options.page_ranges = Some(vec![range]);

    let result = render_settling(
      options,
      true,
      &|layout| {
        asked.set(asked.get() + 1);
        layout.settled_pages()
      },
      &Warnings::empty(),
    );

    assert!(
      matches!(result, Err(PdfError::InvalidPageRange(_))),
      "{result:?}"
    );
    assert_eq!(asked.get(), 0);
  }
}

#[test]
fn named_boxes_use_output_pages_and_page_points() {
  let fonts = fonts();
  let source = r#"<div><div id="first" style="height:40px"></div><div id="second" style="break-before:page;width:100px;height:40px;transform:translateX(8px)"></div></div>"#;
  let mut input = options(source, &fonts);
  input.page_ranges = Some(vec![PageRange::single(2)]);
  let result = render_document(input, &Warnings::empty()).unwrap();
  let [rect] = result.rects.as_slice() else {
    panic!("expected one fragment, got {:?}", result.rects);
  };
  assert_eq!(rect.id, "second");
  assert_eq!((rect.page, rect.x, rect.y), (1, 24.0, 18.0));
  assert_eq!((rect.width, rect.height), (75.0, 30.0));
}

#[test]
fn repeated_table_rows_and_split_elements_have_a_rect_on_each_page() {
  let fonts = fonts();
  let rows = "<tr><td style='height:36px'>row</td></tr>".repeat(25);
  let source = format!(
    r#"<div id="body"><table><thead><tr id="head"><th>Header</th></tr></thead><tbody>{rows}</tbody></table></div>"#
  );
  let result = render_document(options(&source, &fonts), &Warnings::empty()).unwrap();
  assert!(result.page_count > 2);
  for id in ["body", "head"] {
    let pages: Vec<_> = result
      .rects
      .iter()
      .filter(|rect| rect.id == id)
      .map(|rect| rect.page)
      .collect();
    assert_eq!(pages, (1..=result.page_count).collect::<Vec<_>>(), "{id}");
  }
  assert_eq!(
    result.bytes,
    render(options(&source, &fonts), &Warnings::empty()).unwrap()
  );
}

#[test]
fn inline_rects_follow_the_lines_of_a_span() {
  let fonts = fonts();
  let source = r#"<div style="width:100px">a <span id="words">one two three four five six seven eight</span></div>"#;
  let result = render_document(options(source, &fonts), &Warnings::empty()).unwrap();
  assert!(result.rects.len() > 1, "{:?}", result.rects);
  assert!(
    result
      .rects
      .iter()
      .all(|rect| rect.id == "words" && rect.page == 1)
  );
  assert!(result.rects.windows(2).all(|pair| pair[0].y < pair[1].y));
}

#[test]
fn inline_rects_unite_the_text_of_each_named_span() {
  let fonts = fonts();
  let source = r#"<div><span id="outer">a<span id="inner">b<span>c</span></span>d</span></div>"#;
  let result = render_document(options(source, &fonts), &Warnings::empty()).unwrap();
  let [outer, inner] = result.rects.as_slice() else {
    panic!("{:?}", result.rects);
  };
  assert_eq!((outer.id.as_str(), inner.id.as_str()), ("outer", "inner"));
  assert_eq!(
    (outer.x, outer.y, outer.height),
    (18.0, inner.y, inner.height)
  );
  assert!(inner.x > outer.x && inner.x + inner.width < outer.x + outer.width);
  let plain = render_document(
    options("<div><span id='plain'>bc</span></div>", &fonts),
    &Warnings::empty(),
  )
  .unwrap();
  assert_eq!(inner.width, plain.rects[0].width);
}

#[test]
fn inline_rects_follow_subscripts_superscripts_and_relative_offsets() {
  let fonts = fonts();
  let source = r#"<div><span id="base">x</span><sub id="sub">x</sub><sup id="sup">x</sup><span style="position:relative;top:8px"><span id="moved">x</span></span></div>"#;
  let result = render_document(options(source, &fonts), &Warnings::empty()).unwrap();
  let [base, sub, sup, moved] = result.rects.as_slice() else {
    panic!("{:?}", result.rects);
  };
  assert!(sub.y > base.y && sup.y < base.y, "{:?}", result.rects);
  assert_eq!((moved.y, moved.height), (base.y + 6.0, base.height));
}

#[test]
fn inline_rects_keep_the_border_box_around_an_image() {
  let fonts = fonts();
  let source = r#"<div><span id="outer"><span id="padded" style="padding:4px"><img style="width:32px;height:48px" src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAYAAADED76LAAAAEklEQVR42mOwbvr2Hx9mGBkKAKAwrIFG5bLTAAAAAElFTkSuQmCC"></span></span></div>"#;
  let result = render_document(options(source, &fonts), &Warnings::empty()).unwrap();
  let [outer, padded] = result.rects.as_slice() else {
    panic!("{:?}", result.rects);
  };
  assert_eq!((outer.id.as_str(), padded.id.as_str()), ("outer", "padded"));
  assert_eq!((padded.x, padded.width), (18.0, 30.0));
  assert!(padded.height < 36.0);
  assert_eq!(
    (outer.x, outer.y, outer.width, outer.height),
    (padded.x, padded.y, padded.width, padded.height)
  );
}

#[test]
fn inline_rects_use_visual_positions_in_rtl_text() {
  let mut fonts = Fonts::default();
  let arabic =
    include_bytes!("../../assets/fonts/noto-sans/noto-sans-arabic-space-kern.subset.ttf");
  fonts
    .register(FontResource::new(arabic.as_slice()))
    .unwrap();
  let source = r#"<div dir="rtl" style="width:160px;font-family:Noto Sans Arabic"><span id="first">يلعب</span> <span id="second">الأطفال</span></div>"#;
  let result = render_document(options(source, &fonts), &Warnings::empty()).unwrap();
  let [first, second] = result.rects.as_slice() else {
    panic!("{:?}", result.rects);
  };
  assert_eq!(first.x + first.width, 138.0);
  assert!(second.x + second.width < first.x);
}

#[test]
fn inline_rects_skip_hidden_and_out_of_flow_items() {
  let fonts = fonts();
  let source = r#"<div><span id="outer"><span id="shown">x</span><span style="visibility:hidden">hidden</span><span style="float:right;width:50px;height:30px"></span><span style="position:absolute;left:80px">abs</span></span></div>"#;
  let result = render_document(options(source, &fonts), &Warnings::empty()).unwrap();
  let [outer, shown] = result.rects.as_slice() else {
    panic!("{:?}", result.rects);
  };
  assert_eq!((outer.x, outer.width), (shown.x, shown.width));
}

#[test]
fn inline_rects_exclude_the_text_replaced_by_an_ellipsis() {
  let fonts = fonts();
  let source = r#"<div style="width:60px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis"><span id="start">abcdefghijklmno</span><span id="end">hidden</span></div>"#;
  let result = render_document(options(source, &fonts), &Warnings::empty()).unwrap();
  let [start] = result.rects.as_slice() else {
    panic!("{:?}", result.rects);
  };
  assert_eq!(start.id, "start");
  assert!(start.width > 0.0 && start.width < 45.0);
}

#[test]
fn inline_rects_leave_decorated_text_unchanged() {
  let fonts = fonts();
  let source = r#"<div><span id="line" style="text-decoration:line-through green"><sub id="low" style="text-decoration:overline gray">subscript text</sub> <sup id="high" style="text-decoration:underline blue">superscript text</sup></span></div>"#;
  let plain = source
    .replace(" id=\"line\"", "")
    .replace(" id=\"low\"", "")
    .replace(" id=\"high\"", "");
  let named = render_document(options(source, &fonts), &Warnings::empty()).unwrap();
  let unnamed = render_document(options(&plain, &fonts), &Warnings::empty()).unwrap();
  assert_eq!(named.rects.len(), 3);
  assert!(unnamed.rects.is_empty());
  assert!(named.bytes == unnamed.bytes);
}

#[test]
fn inline_rects_follow_layer_fragments() {
  let fonts = fonts();
  let source = r#"<div style="width:100px">prefix <span id="words">one two three four five six seven eight</span> suffix</div>"#;
  let plain = render_document(options(source, &fonts), &Warnings::empty()).unwrap();
  assert!(plain.rects.len() > 1);
  for style in [
    "position:relative",
    "opacity:.9",
    "position:relative;opacity:.9",
  ] {
    let layered = source.replace("<span", &format!(r#"<span style="{style}""#));
    let result = render_document(options(&layered, &fonts), &Warnings::empty()).unwrap();
    assert_eq!(result.rects, plain.rects, "{style}");
  }
}

#[test]
fn rects_keep_empty_markers_at_their_layout_position() {
  let fonts = fonts();
  let source = r#"<div><div style="height:40px"></div><div id="sign-here" style="transform:translateX(8px)"></div><div style="height:20px"></div></div>"#;
  let result = render_document(options(source, &fonts), &Warnings::empty()).unwrap();
  let [marker] = result.rects.as_slice() else {
    panic!("{:?}", result.rects);
  };
  assert_eq!(marker.id, "sign-here");
  assert_eq!((marker.page, marker.x, marker.y), (1, 24.0, 48.0));
  assert_eq!((marker.width, marker.height), (0.0, 0.0));
}

#[test]
fn a_span_at_a_page_edge_has_a_rect_on_the_page_that_draws_it() {
  let fonts = fonts();
  let lines = "<div>Line</div>".repeat(12);
  for style in ["", "opacity:.9"] {
    let source = format!(
      r#"<div style="font-size:16px;line-height:1">{lines}<b id="total" style="{style}">Total</b></div>"#
    );
    let result = render_document(options(&source, &fonts), &Warnings::empty()).unwrap();
    let [total] = result.rects.as_slice() else {
      panic!("{style}: {:?}", result.rects);
    };
    assert_eq!((result.page_count, total.page, total.y), (2, 2, 18.0));
  }
}

#[test]
fn markers_reach_the_page_their_transform_moves_them_to() {
  let fonts = fonts();
  for (offset, shift, page) in [(0, 208, 2), (208, -192, 1)] {
    let source = format!(
      r#"<div><div style="height:{offset}px"></div><div id="m" style="transform:translateY({shift}px)"></div><div style="height:400px"></div></div>"#
    );
    let streamed = render_document(options(&source, &fonts), &Warnings::empty()).unwrap();
    let complete = render_after_layout(options(&source, &fonts));
    for result in [streamed, complete] {
      let [marker] = result.rects.as_slice() else {
        panic!("{source}: {:?}", result.rects);
      };
      assert_eq!(
        (marker.id.as_str(), marker.page, marker.y),
        ("m", page, 30.0)
      );
    }
  }
}

#[test]
fn viewport_rects_include_fixed_boxes_and_html_headers_and_footers() {
  let fonts = fonts();
  let source = r#"<div><header id="head">A</header><footer id="foot">B</footer><div id="fixed" style="position:fixed;top:0">C</div></div>"#;
  let mut viewport = options(source, &fonts);
  viewport.page = None;
  viewport.document.viewport = Viewport::new((320, 240));
  let result = render_document(viewport, &Warnings::empty()).unwrap();
  let mut ids: Vec<_> = result.rects.iter().map(|rect| rect.id.as_str()).collect();
  ids.sort_unstable();
  assert_eq!(ids, ["fixed", "foot", "head"]);
}

#[test]
fn rects_keep_markers_on_the_edges_of_clips_and_pages() {
  let fonts = fonts();
  for (source, page, x, y) in [
    (
      r#"<div style="overflow:hidden"><div style="height:40px"></div><div id="m"></div></div>"#,
      1,
      18.0,
      48.0,
    ),
    (
      r#"<div style="overflow:hidden"><div id="m"></div></div>"#,
      1,
      18.0,
      18.0,
    ),
    (
      r#"<div style="position:relative;height:20px"><div id="m" style="position:absolute;right:0;top:0"></div></div>"#,
      1,
      222.0,
      18.0,
    ),
    (
      r#"<div><div style="height:192px"></div><div id="m"></div></div>"#,
      1,
      18.0,
      162.0,
    ),
    (
      r#"<div><div style="height:192px"></div><div id="m"></div><div style="height:20px"></div></div>"#,
      1,
      18.0,
      162.0,
    ),
    (
      r#"<div><div style="height:192px"></div><div id="m" style="break-before:page"></div><div style="height:20px"></div></div>"#,
      2,
      18.0,
      18.0,
    ),
  ] {
    let result = render_document(options(source, &fonts), &Warnings::empty()).unwrap();
    let [marker] = result.rects.as_slice() else {
      panic!("{source}: {:?}", result.rects);
    };
    assert_eq!((marker.page, marker.x, marker.y), (page, x, y), "{source}");
    assert_eq!((marker.width, marker.height), (0.0, 0.0), "{source}");
  }
}

#[test]
fn inline_rects_cover_the_line_of_a_block_inside_them() {
  let fonts = fonts();
  for (source, y) in [
    (
      r#"<div><a id="card"><div style="width:100px;height:40px"></div></a></div>"#,
      18.0,
    ),
    (
      r#"<div><a id="card"><div style="height:20px"></div><div style="height:20px"></div></a></div>"#,
      18.0,
    ),
    (
      r#"<div style="border-top:4px solid"><a id="card"><b><div style="height:40px"></div></b></a></div>"#,
      21.0,
    ),
  ] {
    let result = render_document(options(source, &fonts), &Warnings::empty()).unwrap();
    let [card] = result.rects.as_slice() else {
      panic!("{source}: {:?}", result.rects);
    };
    assert_eq!(
      (card.x, card.y, card.width, card.height),
      (18.0, y, 204.0, 30.0),
      "{source}"
    );
  }
  let split = r#"<div><a id="card"><div style="height:300px"></div></a></div>"#;
  let result = render_document(options(split, &fonts), &Warnings::empty()).unwrap();
  let pages: Vec<_> = result
    .rects
    .iter()
    .map(|rect| (rect.page, rect.height))
    .collect();
  assert_eq!(pages, [(1, 144.0), (2, 81.0)]);
}

#[test]
fn writes_pages_to_a_non_seekable_sink() {
  let fonts = fonts();
  let source = plain_document();
  let wrote_page = Cell::new(false);
  let before_end = Cell::new(false);
  let mut sink = ShortWriter {
    bytes: Vec::new(),
    wrote_page: &wrote_page,
  };
  write_settling(
    options(&source, &fonts),
    false,
    &|layout| {
      if !layout.is_finished() && wrote_page.get() {
        before_end.set(true);
      }
      layout.settled_pages()
    },
    &mut sink,
    &Warnings::empty(),
  )
  .unwrap();
  assert!(
    before_end.get(),
    "the first page reached the writer only at finish"
  );
  assert_eq!(
    sink.bytes,
    render(options(&source, &fonts), &Warnings::empty()).unwrap()
  );
  assert!(page_count(&sink.bytes) > 1);
}

struct ShortWriter<'a> {
  wrote_page: &'a Cell<bool>,
  bytes: Vec<u8>,
}

impl Write for ShortWriter<'_> {
  fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
    const PAGE_TYPE: &[u8] = b"/Type/Page/";
    if !self.wrote_page.get() && bytes.windows(PAGE_TYPE.len()).any(|w| w == PAGE_TYPE) {
      self.wrote_page.set(true);
    }
    let n = bytes.len().min(7);
    self.bytes.extend_from_slice(&bytes[..n]);
    Ok(n)
  }

  fn flush(&mut self) -> io::Result<()> {
    Ok(())
  }
}

#[test]
fn preserves_the_first_write_error() {
  let fonts = fonts();
  let mut bytes = [0; 64];
  let result = render_to(
    options("<p>One</p>", &fonts),
    &mut bytes.as_mut_slice(),
    &Warnings::empty(),
  );
  assert!(matches!(result,Err(PdfError::Io(error)) if error.kind()==ErrorKind::WriteZero));
}
