//! Style recalc for an SVG document, after Blink's `StyleResolver`.

use std::{
  cell::{Cell, RefCell},
  rc::Rc,
  sync::Arc,
};

use super::{SvgDocument, SvgHost};
use crate::{
  context::RenderContext,
  geometry::Size,
  layout::node::Node,
  matching::{MatchRoot, NodeMatchedDeclarations, match_stylesheets_in_containers},
  resources::{cache::Cache, font::Fonts},
  style::{AbsoluteColor, ComputedStyle, LonghandId, SizingContext},
  viewport::Viewport,
};
use rustc_hash::FxHashMap;

/// What Blink's `LayoutSVGRoot` paints as an inline `svg`'s box. Approximate: the page's styles
/// win over the document's.
const ROOT_BOX_EFFECTS: [LonghandId; 8] = [
  LonghandId::BackgroundColor,
  LonghandId::Opacity,
  LonghandId::Transform,
  LonghandId::Isolation,
  LonghandId::MixBlendMode,
  LonghandId::ClipPath,
  LonghandId::Filter,
  LonghandId::MaskImage,
];

/// Resolves the style of the elements of one document.
pub(super) struct StyleResolver<'a> {
  document: &'a SvgDocument,
  nodes: Vec<&'a Node>,
  matched: Vec<NodeMatchedDeclarations<'a>>,
  root_context: RenderContext,
  /// Whether the document is an inline `svg`, whose root the box it is drawn in already paints.
  inline: bool,
  /// The contexts of elements resolved where they stand in the document.
  in_place: RefCell<FxHashMap<usize, RenderContext>>,
  /// Set once a length of the document resolves against the host's font metrics.
  font_read: Rc<Cell<bool>>,
  /// Set when a `color` resolves a colour function against its parent's colour.
  current_color_read: Rc<Cell<bool>>,
}

impl<'a> StyleResolver<'a> {
  /// A resolver whose root inherits from `host`, laid out at `viewport`, which the viewport units
  /// of an image measure.
  pub(super) fn new(document: &'a SvgDocument, host: SvgHost<'a>, viewport: Size<f32>) -> Self {
    let font_read = Rc::default();
    let current_color_read: Rc<Cell<bool>> = Rc::default();
    let (root_context, matched, inline) = match host {
      SvgHost::Image {
        current_color,
        fonts,
        cache,
        warnings,
      } => {
        let viewport = Viewport::new((
          viewport.width.round() as u32,
          viewport.height.round() as u32,
        ));
        // The parent's `color` stays `currentColor`, so an element whose own `color` is still
        // `currentColor` takes the host's, which `SvgLayout::resolve_color` notes.
        let root_context = RenderContext::builder()
          .warnings(warnings.clone())
          .fonts(
            fonts
              .cloned()
              .unwrap_or_else(|| Fonts::default().snapshot()),
          )
          .sizing(
            SizingContext::builder()
              .viewport(viewport)
              .build()
              .noting_font_reads(Rc::clone(&font_read))
              .noting_current_color_reads(Rc::clone(&current_color_read)),
          )
          .current_color(current_color.unwrap_or(AbsoluteColor::BLACK))
          .style(ComputedStyle::default())
          .cache(cache.cloned().unwrap_or_else(Cache::shared))
          .stylesheet(Arc::clone(&document.stylesheet))
          .build();

        let matched = match_stylesheets_in_containers(
          (&document.root, MatchRoot::Element),
          &[&document.stylesheet],
          viewport,
          root_context.cache().tailwind(),
          None,
          None,
          root_context.warnings(),
        );

        (root_context, matched, false)
      }
      SvgHost::Inline(host) => {
        let page = host.stylesheet();
        let mut root_context = RenderContext::builder()
          .warnings(host.warnings().clone())
          .fonts(host.fonts().clone())
          .sizing(
            host
              .sizing
              .in_css_pixels()
              .noting_font_reads(Rc::clone(&font_read))
              .noting_current_color_reads(Rc::clone(&current_color_read)),
          )
          .current_color(host.current_color)
          .style(Rc::clone(&host.style))
          .cache(host.cache().clone())
          .stylesheet(Arc::clone(page))
          .build();

        root_context.share_clock(host);

        let matched = match_stylesheets_in_containers(
          (&document.root, MatchRoot::Element),
          &[page, &document.stylesheet],
          host.sizing.viewport,
          root_context.cache().tailwind(),
          None,
          host.style.inherited_language(),
          root_context.warnings(),
        );

        (root_context, matched, true)
      }
    };

    Self {
      document,
      nodes: document.nodes(),
      matched,
      root_context,
      inline,
      in_place: RefCell::default(),
      font_read,
      current_color_read,
    }
  }

  /// Whether a length of the document resolved against the host's font metrics.
  pub(super) fn read_fonts(&self) -> bool {
    self.font_read.get()
  }

  /// Whether a `color` of the document resolved a colour function against its parent's colour,
  /// which can be the host's.
  pub(super) fn read_current_color(&self) -> bool {
    self.current_color_read.get()
  }

  /// The context the root element inherits from.
  pub(super) fn root_context(&self) -> &RenderContext {
    &self.root_context
  }

  /// The node of the element at `index`.
  pub(super) fn node(&self, index: usize) -> &'a Node {
    self.nodes[index]
  }

  /// The context of the element at `index` inheriting from `parent`.
  pub(super) fn resolve(&self, index: usize, parent: &RenderContext) -> RenderContext {
    let mut shell = self.nodes[index].styling_clone();
    let (mut style, sizing, current_color) =
      parent.resolve_child_style(&mut shell, index, &self.matched);

    if self.inline && index == 0 {
      let host = &self.root_context.style;

      for property in ROOT_BOX_EFFECTS {
        if !host.is_initial_longhand(property) {
          Rc::make_mut(&mut style).reset_longhand(property);
        }
      }
    }

    RenderContext::from_parent(parent, style, sizing, current_color)
  }

  /// The context of the element at `index` where it stands in the document, inheriting along its
  /// ancestors. Resources such as gradients and markers style their content this way.
  pub(super) fn in_place(&self, index: usize) -> RenderContext {
    if let Some(context) = self.in_place.borrow().get(&index) {
      return context.clone();
    }

    let context = match self.document.elements[index].parent {
      Some(parent) => self.resolve(index, &self.in_place(parent)),
      None => self.resolve(index, &self.root_context),
    };

    self.in_place.borrow_mut().insert(index, context.clone());
    context
  }
}
