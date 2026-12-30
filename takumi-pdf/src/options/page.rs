use super::*;
/// A page margin.
#[derive(Clone, Copy, Default)]
pub enum PageMargin {
  /// A length in px.
  Px(f32),
  /// The space a side's band takes, at least [`PageOptions::DEFAULT_MARGIN`] on an axis longer
  /// than an inch and zero otherwise.
  #[default]
  Auto,
}

impl PageMargin {
  /// `axis` is the paper's length along the side's own axis: a page narrower
  /// or shorter than an inch keeps nothing back for a margin there.
  fn resolve(self, axis: f32, band_height: Option<f32>) -> f32 {
    match self {
      Self::Px(value) => value,
      Self::Auto if axis <= ONE_IN_PX => 0.0,
      Self::Auto => band_height.map_or(PageOptions::DEFAULT_MARGIN, |height| {
        (height + BAND_EDGE_PADDING).max(PageOptions::DEFAULT_MARGIN)
      }),
    }
  }
}

/// Per-side page margins. The header band draws in the top margin and the
/// footer band in the bottom.
#[derive(Clone, Copy, Default)]
pub struct PageMargins {
  /// Top margin, where the header band draws.
  pub top: PageMargin,
  /// Right margin.
  pub right: PageMargin,
  /// Bottom margin, where the footer band draws.
  pub bottom: PageMargin,
  /// Left margin.
  pub left: PageMargin,
}

impl PageMargins {
  /// [`Default`] in a const context.
  pub const AUTO: Self = Self {
    top: PageMargin::Auto,
    right: PageMargin::Auto,
    bottom: PageMargin::Auto,
    left: PageMargin::Auto,
  };

  /// The same margin on all four sides.
  pub const fn uniform(value: f32) -> Self {
    Self {
      top: PageMargin::Px(value),
      right: PageMargin::Px(value),
      bottom: PageMargin::Px(value),
      left: PageMargin::Px(value),
    }
  }

  /// Whether a band's height can move a margin, which is when an `auto` margin sits under one.
  pub(crate) fn follow_bands(self) -> bool {
    matches!(self.top, PageMargin::Auto) || matches!(self.bottom, PageMargin::Auto)
  }

  /// These margins with each side an `@page` rule sets replaced, its lengths resolving against
  /// `sizing`. A percentage takes `page`'s size on its own axis, as Blink's
  /// `SetUpSpaceBuilderForPageBox` resolves a page box's margins, and `auto` is zero, as Blink's
  /// `ResolveAutoMargins` gives a page box without a `width` or `height`.
  fn overlaid(
    self,
    sides: Rect<Option<Length>>,
    page: &PageOptions,
    sizing: &SizingContext,
  ) -> Self {
    let side = |current: PageMargin, length: Option<Length>, basis: f32| match length {
      None => current,
      Some(Length::Auto) => PageMargin::Px(0.0),
      Some(length) => PageMargin::Px(length.to_px(sizing, basis)),
    };

    Self {
      top: side(self.top, sides.top, page.height),
      right: side(self.right, sides.right, page.width),
      bottom: side(self.bottom, sides.bottom, page.height),
      left: side(self.left, sides.left, page.width),
    }
  }

  /// Margins with every [`PageMargin::Auto`] replaced by the band it sits under.
  pub(crate) fn resolve(
    self,
    size: Size<f32>,
    header: Option<f32>,
    footer: Option<f32>,
  ) -> Rect<f32> {
    Rect {
      top: self.top.resolve(size.height, header),
      right: self.right.resolve(size.width, None),
      bottom: self.bottom.resolve(size.height, footer),
      left: self.left.resolve(size.width, None),
    }
  }
}

/// Paged output geometry: fixed page size with margins. Content lays out at
/// the width inside the margins and flows across as many pages as it needs.
#[derive(Clone, Copy)]
pub struct PageOptions {
  /// Page width in px (A4 at 96 dpi ≈ 794).
  pub width: f32,
  /// Page height in px (A4 at 96 dpi ≈ 1123).
  pub height: f32,
  /// Page margins in px.
  pub margin: PageMargins,
}

/// CSS px (96 dpi) to PDF pt (72 dpi).
pub(crate) const PT_PER_PX: f32 = 1.0 / ONE_PT_IN_PX;

/// The 15pt band inset of Chromium's `print_header_footer_template_page.html`.
pub(crate) const BAND_EDGE_PADDING: f32 = 15.0 * ONE_PT_IN_PX;

/// Presets are portrait with the default margin; chain
/// [`landscape`](Self::landscape) and [`with_margin`](Self::with_margin) to
/// adjust, or fill the fields directly for any other size.
/// The sizes are the page keywords CSS Paged Media defines, portrait as that
/// module writes them.
impl PageOptions {
  /// The margin a page starts with, the centimeter Chromium prints at
  /// (`printing/print_settings.cc`, `MarginType::kDefaultMargins`).
  pub const DEFAULT_MARGIN: f32 = 10.0 * ONE_MM_IN_PX;

  /// ISO A3: 297 × 420 mm.
  pub const A3: Self = Self::preset(297.0 * ONE_MM_IN_PX, 420.0 * ONE_MM_IN_PX);

  /// ISO A4: 210 × 297 mm.
  pub const A4: Self = Self::preset(210.0 * ONE_MM_IN_PX, 297.0 * ONE_MM_IN_PX);

  /// ISO A5: 148 × 210 mm.
  pub const A5: Self = Self::preset(148.0 * ONE_MM_IN_PX, 210.0 * ONE_MM_IN_PX);

  /// ISO B4: 250 × 353 mm.
  pub const B4: Self = Self::preset(250.0 * ONE_MM_IN_PX, 353.0 * ONE_MM_IN_PX);

  /// ISO B5: 176 × 250 mm.
  pub const B5: Self = Self::preset(176.0 * ONE_MM_IN_PX, 250.0 * ONE_MM_IN_PX);

  /// JIS B4: 257 × 364 mm.
  pub const JIS_B4: Self = Self::preset(257.0 * ONE_MM_IN_PX, 364.0 * ONE_MM_IN_PX);

  /// JIS B5: 182 × 257 mm.
  pub const JIS_B5: Self = Self::preset(182.0 * ONE_MM_IN_PX, 257.0 * ONE_MM_IN_PX);

  /// US Ledger: 11 × 17 in.
  pub const LEDGER: Self = Self::preset(11.0 * ONE_IN_PX, 17.0 * ONE_IN_PX);

  /// US Legal: 8.5 × 14 in.
  pub const LEGAL: Self = Self::preset(8.5 * ONE_IN_PX, 14.0 * ONE_IN_PX);

  /// US Letter: 8.5 × 11 in.
  pub const LETTER: Self = Self::preset(8.5 * ONE_IN_PX, 11.0 * ONE_IN_PX);

  const fn preset(width: f32, height: f32) -> Self {
    Self {
      width,
      height,
      margin: PageMargins::AUTO,
    }
  }

  /// Swaps width and height.
  pub const fn landscape(self) -> Self {
    Self {
      width: self.height,
      height: self.width,
      ..self
    }
  }

  /// Replaces the margins with a uniform value.
  pub const fn with_margin(self, margin: f32) -> Self {
    Self {
      margin: PageMargins::uniform(margin),
      ..self
    }
  }

  /// The page size.
  pub(crate) const fn size(&self) -> Size<f32> {
    Size {
      width: self.width,
      height: self.height,
    }
  }

  pub(crate) fn content_size(&self, margin: Rect<f32>) -> Size<f32> {
    Size {
      width: self.width - margin.horizontal(),
      height: self.height - margin.vertical(),
    }
  }

  /// Each kind of page of each name with the `@page` rules of `stylesheet` that match it in
  /// `context` laid over it, as Blink's `StyleForPage` styles a page, CSS winning as Chromium's
  /// `preferCSSPageSize` lets it. Lengths resolve with this page as the viewport, as Blink's
  /// `ViewportSizeChangeScopeForPrinting` sizes it to the default page box.
  pub(crate) fn with_page_rules(
    self,
    stylesheet: &StyleSheet,
    context: &PageContext,
  ) -> PerPage<Self> {
    let viewport = self.viewport();
    let sizing = context.sizing(viewport);

    PerPage::of_names(
      stylesheet.page_names(),
      context.direction(),
      |kind, name| {
        let descriptors = stylesheet.page_descriptors(viewport, kind, name, context);
        let sized = descriptors
          .size
          .map_or(self, |size| self.sized(size, &sizing));
        let page = Self {
          margin: sized.margin.overlaid(descriptors.margin, &sized, &sizing),
          ..sized
        };

        // Blink's `LayoutPageContainer` ignores the author's page style when it leaves no page area.
        if page.has_area() { page } else { self }
      },
    )
  }

  /// Whether the margins leave at least a pixel of page area on each axis, before any band.
  fn has_area(&self) -> bool {
    let area = self.content_size(self.margin.resolve(self.size(), None, None));

    area.width >= 1.0 && area.height >= 1.0
  }

  /// The page at a `size` value, its lengths resolving against `sizing`.
  fn sized(self, size: PageSize, sizing: &SizingContext) -> Self {
    let Size { width, height } = size.resolve(self.size(), sizing);

    Self {
      width,
      height,
      ..self
    }
  }

  /// The page as the viewport an `@page` rule's `@media` and lengths resolve against.
  pub(crate) fn viewport(&self) -> Viewport {
    Viewport::print_page(self.size())
  }
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use takumi_core::{
    Fonts,
    context::{BoxStyle, RenderResources},
    geometry::Rect,
    layout::node::Node,
    style::{PageName, SizingContext, StyleSheet, page_rule::PageContext},
  };

  use super::{PageMargin, PageOptions};

  /// The left and right margins of the first three pages `css` gives an A4 page whose root has
  /// the class `root`.
  fn side_margins(css: &str) -> Vec<(f32, f32)> {
    let stylesheet = Arc::new(StyleSheet::parse(css).expect("parses"));
    let page = PageOptions::A4;
    let context = BoxStyle::root(
      RenderResources::builder()
        .fonts(Fonts::default().snapshot())
        .stylesheet(Arc::clone(&stylesheet))
        .build(),
      SizingContext::builder().viewport(page.viewport()).build(),
    );
    let roots = Node::container([Node::container([]).with_class_name("root")]);
    let root = PageContext::from_initial_containing_block(&context, &roots);
    let pages = page.with_page_rules(&stylesheet, &root);

    (0..3)
      .map(|index| {
        let page = pages.get(index, &PageName::default());
        let margin = page.margin.resolve(page.size(), None, None);

        (margin.left, margin.right)
      })
      .collect()
  }

  #[test]
  fn a_margin_percentage_takes_the_page_size_on_its_own_axis() {
    let stylesheet =
      StyleSheet::parse("@page { size: 600px 300px; margin: 10% 5% }").expect("parses");
    let page = *PageOptions::A4
      .with_page_rules(&stylesheet, &PageContext::default())
      .first();

    assert_eq!(
      page.margin.resolve(page.size(), None, None),
      Rect {
        top: 30.0,
        right: 30.0,
        bottom: 30.0,
        left: 30.0,
      }
    );
  }

  #[test]
  fn an_rtl_root_makes_the_first_page_a_left_page() {
    const CSS: &str =
      "@page { margin: 0 } @page :left { margin-left: 30px } @page :right { margin-right: 20px }";

    assert_eq!(side_margins(CSS), [(0.0, 20.0), (30.0, 0.0), (0.0, 20.0)]);
    assert_eq!(
      side_margins(&format!("{CSS} .root {{ direction: rtl }}")),
      [(30.0, 0.0), (0.0, 20.0), (30.0, 0.0)]
    );
  }

  #[test]
  fn em_and_var_read_the_root_and_vw_the_page_before_size() {
    let (left, right) = side_margins(
      ".root { font-size: 20px; --right: 2em } @page { size: 400px 300px; margin: 0 var(--right) 0 10vw }",
    )[0];

    assert!((left - PageOptions::A4.width / 10.0).abs() < 0.1, "{left}");
    assert_eq!(right, 40.0);
  }

  #[test]
  fn an_auto_margin_in_an_at_page_rule_is_zero() {
    let stylesheet = StyleSheet::parse("@page { margin: auto }").expect("parses");
    let page = *PageOptions::A4
      .with_page_rules(&stylesheet, &PageContext::default())
      .first();

    assert!(matches!(PageOptions::A4.margin.top, PageMargin::Auto));
    assert_eq!(
      page.margin.resolve(page.size(), Some(50.0), Some(50.0)),
      Rect::default()
    );
  }
}
