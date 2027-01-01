//! Builds the box tree from the element tree, as Blink's
//! [`LayoutTreeBuilder`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/dom/layout_tree_builder.h)
//! does.

use rustc_hash::FxHashMap;
use std::{mem::take, rc::Rc, sync::Arc, vec::IntoIter};

#[cfg(feature = "fragmentation")]
use crate::layout::counters::PageObject;
use crate::layout::widget::{adjust_control, adjust_menu_list_inner, render_widgets, shown_child};
use crate::{
  context::{BoxStyle, ResolvedStyle},
  diagnostics::WarningKind,
  form_control::{ControlPart, is_drop_down_select, text_content},
  geometry::Size,
  layout::{
    counters::{CountersAttachmentContext, ListItemCounter},
    inline::InlineContentKind,
    layout_style::{LayoutLength, LayoutStyle},
    list_marker::{
      ListItemCounts, ListItemOrdinals, counts_list_items, is_list_owner, list_marker,
    },
    node::{HtmlTag, Node, NodeKind, TextData, select_image_sources},
    text_control::{TextControl, TextControlBox},
  },
  matching::{
    MatchRoot, MatchedDeclarations, MatchedDeclarationsView, QueryContainer, QueryContainers,
    QueryFont, match_stylesheets_in_containers,
  },
  style::{
    BackgroundClip, BackgroundImage, BackgroundImages, ComputedStyle, ContainerType, ContentItem,
    ContentValue, CounterTarget, Direction, Display, Float, MatchedStyleCache, TextAlign, fragment,
  },
};

use super::{
  BoxBuilder, Boxes, DraftId, LayoutBox, LayoutTree,
  boxes::{BoxFlags, NodeOrigin},
};

/// Only the stacks actually read by generated content, indexed by destination and name.
#[derive(Default)]
pub(super) struct TargetCounters(FxHashMap<String, TargetStacks>);

type TargetStacks = FxHashMap<Arc<str>, Vec<i32>>;

impl BoxBuilder {
  pub(in crate::layout) fn anonymous_text_item(
    &mut self,
    parent_context: &BoxStyle,
    text: String,
  ) -> DraftId {
    self.text_item(BoxStyle::for_anonymous(parent_context), text)
  }

  fn text_item(&mut self, context: BoxStyle, text: String) -> DraftId {
    let layout_style = block_style(&context);
    let mut item = LayoutBox::new(context, NodeOrigin::Anonymous, None);

    item.anonymous_text_content = Some(text);
    item.flags |= BoxFlags::FORCES_INLINE_LAYOUT | BoxFlags::TEXT_RUN;
    self.push_styled(item, Vec::new(), layout_style)
  }

  /// An anonymous block holding `children`, which takes the direction of the box it is in.
  fn anonymous_block(
    &mut self,
    parent_context: &BoxStyle,
    children: Vec<DraftId>,
    flags: BoxFlags,
  ) -> DraftId {
    let context = BoxStyle::for_anonymous(parent_context);
    let layout_style = block_style(&context);
    let mut block = LayoutBox::new(context, NodeOrigin::Anonymous, None);

    block.flags |= flags;
    self.push_styled(block, children, layout_style)
  }

  pub(in crate::layout) fn anonymous_image_item(
    &mut self,
    parent_context: &BoxStyle,
    image: BackgroundImage,
  ) -> DraftId {
    let mut context = BoxStyle::for_anonymous(parent_context);
    let mut layout_style = LayoutStyle {
      // Cap image content to the parent pseudo's box so explicit `width` / `height`
      // on the pseudo wins over intrinsic / default sizing.
      max_size: Size::all(LayoutLength::Percent(1.0)),
      ..LayoutStyle::default()
    };
    // Blink's `LayoutImage` for generated content sits in the lines beside the text.
    let (node, display) = match image {
      BackgroundImage::Url(url) => (Node::image(url), Display::Inline),
      gradient => {
        // css-images-3 §5.1 default object size when the parent is auto.
        layout_style.size = Size {
          width: LayoutLength::Fixed(300.0),
          height: LayoutLength::Fixed(150.0),
        };
        context.style_mut().background_data_mut().background_image =
          Some(BackgroundImages::from([gradient]));
        (Node::container([]), Display::InlineBlock)
      }
    };

    layout_style.display = display;
    context.style_mut().base_data_mut().display = display;
    self.push_styled(
      LayoutBox::new(context, NodeOrigin::Anonymous, Some(node)),
      Vec::new(),
      Rc::new(layout_style),
    )
  }

  /// An element's own text, moved into a child so generated content can precede it or its
  /// content can align.
  fn generated_sibling_text(&mut self, parent_context: &BoxStyle, text: String) -> DraftId {
    let resolved = parent_context.resolve_pseudo_style(MatchedDeclarationsView::default());
    let context = BoxStyle::from_resolved(parent_context, Rc::new(resolved));

    self.text_item(context, text)
  }

  /// Blink's `CreateAnonymousPageLayoutObject`: an anonymous block of the page context, styled as
  /// `context` and laid out as `layout_style`, holding `children`.
  #[cfg(feature = "fragmentation")]
  pub(in crate::layout) fn page_box(
    mut self,
    context: BoxStyle,
    children: Vec<DraftId>,
    layout_style: LayoutStyle,
  ) -> Boxes {
    let page = LayoutBox::new(context, NodeOrigin::Anonymous, Some(Node::container([])));
    let page = self.push_styled(page, children, Rc::new(layout_style));

    self.finish(page)
  }

  /// Blink's `CreateBlockNodeIfNeeded`: the children the `content` of a page-margin box styled
  /// as `context` generates, none when it is `normal` or `none`.
  #[cfg(feature = "fragmentation")]
  pub(in crate::layout) fn page_margin_content(
    &mut self,
    context: &BoxStyle,
    counters: &mut CountersAttachmentContext,
  ) -> Vec<DraftId> {
    let ContentValue::Items(items) = &context.style.misc1_data.content else {
      return Vec::new();
    };

    counters.enter_page_object(&context.style, PageObject::MarginBox);

    let children =
      self.pseudo_content_children(&Node::container([]), context, items.clone(), counters);

    counters.leave_page_object(&context.style, PageObject::MarginBox);
    children
  }

  /// The children `items` generate: an image each, and the text between them as one anonymous
  /// text item, as Blink wraps adjacent generated text in one anonymous flex or grid item.
  fn pseudo_content_children(
    &mut self,
    originating_node: &Node,
    pseudo_context: &BoxStyle,
    items: Box<[ContentItem]>,
    counters: &mut CountersAttachmentContext,
  ) -> Vec<DraftId> {
    let mut children = Vec::with_capacity(items.len());
    let mut text = String::new();
    let mut alternative = None;
    let flush = |builder: &mut Self, text: &mut String, children: &mut Vec<DraftId>| {
      if !text.is_empty() {
        children.push(builder.anonymous_text_item(pseudo_context, take(text)));
      }
    };

    for item in items {
      match item {
        ContentItem::Image(image) => {
          flush(self, &mut text, &mut children);
          children.push(self.anonymous_image_item(pseudo_context, *image));
        }
        ContentItem::Alternative(items) => {
          let mut resolved = String::new();

          for item in &items {
            self.push_content_text(
              &mut resolved,
              item,
              originating_node,
              pseudo_context,
              counters,
            );
          }

          alternative = Some(Rc::<str>::from(resolved));
        }
        item => {
          self.push_content_text(&mut text, &item, originating_node, pseudo_context, counters);
        }
      }
    }

    flush(self, &mut text, &mut children);

    // The boxes share one string, which is read once for all of them.
    if let Some(alternative) = alternative {
      for &child in &children {
        self[child].alternative_text = Some(Rc::clone(&alternative));
      }
    }

    children
  }

  /// An oversized item leaves room for a shorter item after it.
  fn push_content_text(
    &mut self,
    text: &mut String,
    item: &ContentItem,
    originating_node: &Node,
    pseudo_context: &BoxStyle,
    counters: &mut CountersAttachmentContext,
  ) {
    let counted;
    let generated = match item {
      ContentItem::Text(content) => content,
      ContentItem::Attr(attr) => originating_node
        .attribute(&attr.name)
        .unwrap_or(&attr.fallback),
      ContentItem::Counter(counter) => {
        let values = counters.get_counter_values(&counter.name, counter.separator.is_none());
        let direction = pseudo_context.style.inherited_data.direction;

        counted = counter.text(&values, direction);
        &counted
      }
      ContentItem::Target(target) => {
        let (target, counter) = target.as_ref();
        let url = match target {
          CounterTarget::Url(url) => url,
          CounterTarget::Attr(attr) => originating_node
            .attribute(&attr.name)
            .unwrap_or(&attr.fallback),
        };
        let direction = pseudo_context.style.inherited_data.direction;
        let pages = pseudo_context.resources.target_pages.borrow();
        counted = if let Some(pages) = pages.as_ref()
          && counter.is_page_counter()
        {
          let Some(page) = pages.page(url) else {
            return;
          };
          let value = if &*counter.name == "pages" {
            pages.count
          } else {
            page
          };
          counter.text(&[value as i32], direction)
        } else {
          let Some(id) = fragment(url) else {
            return;
          };
          let values = self
            .targets
            .0
            .entry(id)
            .or_default()
            .entry(counter.name.clone())
            .or_default();
          counter.text(values, direction)
        };
        &counted
      }
      ContentItem::Image(_) | ContentItem::Alternative(_) => return,
    };

    let bytes = generated.len() as u64;

    if self
      .generated_text
      .remaining()
      .is_ok_and(|left| bytes <= left)
      && self.generated_text.spend(bytes).is_ok()
    {
      text.push_str(generated);
    } else {
      pseudo_context
        .resources
        .warnings()
        .push_once("generated text", || WarningKind::DroppedValue {
          message:
            "left out generated text, since the `content` of a document gives at most 2 MiB."
              .to_owned(),
        });
    }
  }

  /// The box of `pseudo`, entering and leaving it in `counters` around its content.
  fn push_pseudo(
    &mut self,
    pseudo: PendingPseudo,
    originating_node: &Node,
    counters: &mut CountersAttachmentContext,
  ) -> Vec<DraftId> {
    let PendingPseudo {
      context: mut pseudo_context,
      items,
    } = pseudo;

    counters.enter_object(&pseudo_context.style, ListItemCounter::None);

    let mut children =
      self.pseudo_content_children(originating_node, &pseudo_context, items, counters);

    counters.leave_object(&pseudo_context.style, ListItemCounter::None);

    if pseudo_context.style.base_data.display == Display::Contents {
      return children;
    }

    // A flex or grid pseudo-element lays its content out as items, as a table one fixes up its
    // parts.
    if LayoutBox::holds_table_parts(&pseudo_context)
      || pseudo_context
        .style
        .base_data
        .display
        .should_blockify_children()
    {
      children = self.normalize_children(&mut pseudo_context, children, false);
    }

    let pseudo = LayoutBox::new(
      pseudo_context,
      NodeOrigin::Pseudo,
      Some(Node::container([])),
    );

    vec![self.push(pseudo, children)]
  }

  /// The marker as the first child of `item`, as Blink's `::marker` is.
  fn attach_marker(&mut self, item: DraftId, mut marker: DraftId) {
    if !self.lays_out_inline(item) {
      let has_block_content = self
        .children(item)
        .iter()
        .any(|&child| !self[child].participates_in_inline_formatting_context());

      if !has_block_content {
        // Text of its own, or nothing at all: the marker shares that line.
        self[item].flags |= BoxFlags::FORCES_INLINE_LAYOUT;
      } else if !self[marker].is_outside_list_marker() {
        // Block-level content an inside marker may not join, so it gets a line of its own.
        let context = self[item].context.clone();

        marker = self.anonymous_block(&context, vec![marker], BoxFlags::FORCES_INLINE_LAYOUT);
      }
    }

    self.children_mut(item).insert(0, marker);
  }
}

impl Boxes {
  /// Builds the boxes of a node under the given parent context.
  pub fn from_node(parent_context: &BoxStyle, node: Node) -> Self {
    Self::build(parent_context, node, MatchRoot::Element)
  }

  /// Builds the boxes of `initial_containing_block`, a box that stands in for the initial
  /// containing block: each node it holds is a root element.
  pub fn from_initial_containing_block(
    parent_context: &BoxStyle,
    initial_containing_block: Node,
  ) -> Self {
    Self::build(
      parent_context,
      initial_containing_block,
      MatchRoot::InitialContainingBlock,
    )
  }

  pub(super) fn build(parent_context: &BoxStyle, mut node: Node, root: MatchRoot) -> Self {
    render_widgets(&mut node);
    select_image_sources(&mut node, parent_context.cascade_sizing().viewport);

    if !parent_context.resources.stylesheet().may_query_containers()
      && !node.may_query_containers(parent_context.resources.cache().tailwind())
    {
      return Self::build_in_containers(parent_context, node, root, None);
    }

    let mut tree = Self::build_in_containers(parent_context, node.clone(), root, None);

    if !parent_context
      .resources
      .stylesheet()
      .has_container_queries()
      && !node.has_tw_container_queries(parent_context.resources.cache().tailwind())
      && !(tree.holds_query_container() && tree.reads_query_container())
    {
      return tree;
    }

    // `@container` rules and container units read the sizes a layout gives their containers, as
    // Blink lays a container out before it styles the boxes in it. Size containment keeps a
    // container's size from its contents, so it follows only from the queries of the containers
    // around it: each build settles one more level of them, and the sizes settle within a build
    // more than the most containers a build found.
    let mut containers: Option<QueryContainers> = None;
    let mut pass = 0;
    let mut budget = 0;

    loop {
      if pass > 0 {
        tree = Self::build_in_containers(parent_context, node.clone(), root, containers.as_ref());
      }
      let Some(sizes) = tree.query_containers() else {
        tree.query_exhausted = true;
        return tree;
      };

      budget = budget.max(sizes.len());
      // A build past one per container settled nothing more; its tree stands.
      if containers.as_ref() == Some(&sizes) || pass > budget {
        return tree;
      }
      containers = Some(sizes);
      pass += 1;
    }
  }

  fn build_in_containers(
    parent_context: &BoxStyle,
    node: Node,
    root: MatchRoot,
    containers: Option<&QueryContainers>,
  ) -> Self {
    // The initial containing block's children are the root elements, which CSS Display 3 blockifies.
    let blockifies_children = root == MatchRoot::InitialContainingBlock;
    let matched_styles = match_stylesheets_in_containers(
      (&node, root),
      &[parent_context.resources.stylesheet()],
      parent_context.cascade_sizing().viewport,
      parent_context.resources.cache().tailwind(),
      containers,
      parent_context.style.inherited_language(),
      parent_context.resources.warnings(),
    );
    let mut list_item_counts = ListItemCounts::default();

    // An `ol` with `reversed` and no `start` numbers its items down from their count, which a first
    // build finds before the second numbers them.
    let mut builder = BoxBuilder::default();
    let resources = &parent_context.resources;
    if counts_list_items(&node)
      || resources
        .stylesheet()
        .reads_targets(resources.target_pages.borrow().is_some())
    {
      let mut collect = |targets| {
        let mut pass = BoxBuilder::default();
        pass.targets = targets;
        pass.push_tree(
          parent_context,
          node.clone(),
          &matched_styles,
          containers,
          blockifies_children,
          &mut list_item_counts,
        );
        pass.targets
      };
      // Discover the referenced stacks first. A forward reference needs its
      // destination's scope before the final build shapes the generated text.
      let targets = collect(TargetCounters::default());
      if !targets.0.is_empty() {
        builder.targets = collect(targets);
      }
    }
    let tree = builder.push_tree(
      parent_context,
      node,
      &matched_styles,
      containers,
      blockifies_children,
      &mut list_item_counts,
    );

    builder.make_root_element(tree);
    if blockifies_children {
      let roots = builder.children(tree).to_vec();

      for &root in &roots {
        builder.make_root_element(root);
      }
      if let Some(&root) = roots.first() {
        builder.propagate_background_to_canvas(root);
      }
    } else {
      builder.propagate_background_to_canvas(tree);
    }
    builder.finish(tree)
  }

  /// Whether a box in it is a query container.
  fn holds_query_container(&self) -> bool {
    self
      .root()
      .descendants()
      .any(|node| node.context.style.misc_data.container_type != ContainerType::Normal)
  }

  /// Whether a length of a box in it resolved against a query container while the tree built.
  pub(super) fn reads_query_container(&self) -> bool {
    self
      .root()
      .descendants()
      .any(|node| node.context.cascade_sizing().container_read.get())
  }

  /// The query containers among its boxes, sized by laying it out in its viewport, which a renderer
  /// lays the tree out in too. Approximate: a PDF finds them in its first page area, so a later
  /// page kind of another content width reads the first one's container sizes, where Blink sizes
  /// each fragment's containers in its own page.
  fn query_containers(&self) -> Option<QueryContainers> {
    let mut tree = LayoutTree::new(self);
    let viewport = self.root().context.cascade_sizing().viewport;
    let available_space = tree.initial_containing_block(viewport.into());

    tree.compute_layout(available_space);

    let results = tree.into_results();
    if results.work_exhausted {
      return None;
    }

    Some(
      self
        .root()
        .descendants()
        .filter_map(|node| {
          let source_order = node.source_order()?;
          let style = &node.context.style.misc_data;

          // An inline box in lines has no size to query.
          if (style.container_type == ContainerType::Normal && style.container_name.0.is_empty())
            || node.flags.contains(BoxFlags::IN_LINES)
          {
            return None;
          }

          Some((
            source_order,
            QueryContainer {
              // Blink's `ContainerQueryEvaluator::UpdateContainerSize` keeps the axes it contains.
              container_type: node.layout_style().contained_container_type(),
              name: style.container_name.clone(),
              size: results.layout(node.id).content_box_size(),
              font: QueryFont::of(node.context.cascade_sizing()),
            },
          ))
        })
        .collect(),
    )
  }
}

impl LayoutBox {
  fn is_element(&self, tag: HtmlTag) -> bool {
    self.node.as_ref().is_some_and(|node| node.is_element(tag))
  }
}

impl BoxBuilder {
  /// Moves the background of an `<html>` root element, or of its first `<body>` when it has none, to
  /// the canvas, as Blink's `StyleResolver::PropagateStyleToViewport` does. A tree rooted in a
  /// `<body>` moves that one's, and any other tree has no canvas background.
  /// <https://drafts.csswg.org/css-backgrounds/#special-backgrounds>
  fn propagate_background_to_canvas(&mut self, root: DraftId) {
    let layout_box = &self[root];
    let is_html = layout_box.is_element(HtmlTag::Html);
    let source =
      if layout_box.is_element(HtmlTag::Body) || (is_html && layout_box.context.has_background()) {
        Some(root)
      } else if is_html && !layout_box.context.style.has_containment() {
        self
          .first_body(root)
          .filter(|&body| !self[body].context.style.has_containment())
      } else {
        None
      };

    if let Some(background) = source.and_then(|source| self.take_background(source)) {
      self.set_canvas_background(root, background);
    }
  }

  /// The first `<body>` among its children, looking through the anonymous boxes around them.
  fn first_body(&self, parent: DraftId) -> Option<DraftId> {
    self.children(parent).iter().find_map(|&child| {
      if self[child].is_element(HtmlTag::Body) {
        Some(child)
      } else if self[child].origin == NodeOrigin::Anonymous {
        self.first_body(child)
      } else {
        None
      }
    })
  }

  /// Leaves the box without a background and returns a box that has it, clipped to its border box
  /// whatever its `background-clip`.
  fn take_background(&mut self, source: DraftId) -> Option<DraftId> {
    let source = &mut self[source];

    if !source.context.has_background() {
      return None;
    }

    let mut context = source.context.clone();

    context.style_mut().background_data_mut().background_clip = BackgroundClip::BorderBox;
    source.context.style_mut().background_data = ComputedStyle::default().background_data;

    let background = LayoutBox::new(context, NodeOrigin::Anonymous, source.node.clone());

    Some(self.push(background, Vec::new()))
  }

  /// The root blockified and establishing a formatting context, per
  /// [CSS Display §2.7](https://drafts.csswg.org/css-display/#transformations).
  fn make_root_element(&mut self, id: DraftId) {
    let root = &mut self[id];

    if root.is_inline_level() {
      root.context.blockify();
    }
    root.flags |= BoxFlags::ROOT_ELEMENT;
  }

  /// Takes in the boxes of `root` and its descendants, and returns the first.
  fn push_tree(
    &mut self,
    parent_context: &BoxStyle,
    root: Node,
    matched_declarations: &MatchedDeclarations<'_>,
    containers: Option<&QueryContainers>,
    root_blockifies_children: bool,
    list_item_counts: &mut ListItemCounts,
  ) -> DraftId {
    let mut walk = TreeWalk {
      styles: MatchedStyleCache::default(),
      matched_declarations,
      containers,
      source_cursor: 0,
      counters: CountersAttachmentContext::default(),
      list_item_counts,
    };
    let mut stack = vec![PendingBox::build(
      self,
      parent_context,
      root,
      &mut walk,
      &mut ListItemOrdinals::default(),
      false,
      true,
    )];

    if let Some(root) = stack.first_mut() {
      root.make_root_element();
    }

    loop {
      let at_root = stack.len() == 1;
      let Some(current) = stack.last_mut() else {
        return self.push_empty(parent_context);
      };

      if let Some(child) = current.pending_children.next() {
        let index = current.next_child;

        current.next_child += 1;

        // HTML renders a closed `<details>` as its summary alone: what its shadow tree slots
        // elsewhere gets no box, whatever its style, though its source order is still passed.
        if current.shown_child.is_some_and(|shown| shown != index) {
          walk.source_cursor += child.subtree_len();
          continue;
        }

        let display = current.context.style.base_data.display;
        let mut child_pending = PendingBox::build(
          self,
          current
            .container_context
            .as_ref()
            .unwrap_or(&current.context),
          child,
          &mut walk,
          &mut current.list_ordinals,
          current.inside_list,
          (root_blockifies_children && at_root)
            || if display == Display::Contents {
              current.blockifies
            } else {
              display.should_blockify_children()
            },
        );

        if root_blockifies_children && at_root {
          child_pending.make_root_element();
        }

        if is_drop_down_select(&current.node) {
          adjust_menu_list_inner(&mut child_pending.context, &current.context);
        }

        // Blink's `Element::LayoutObjectIsNeeded`: a `display: none` element gets no box, so its
        // descendants are never styled or counted, though their source order is still passed.
        if child_pending.context.style.base_data.display == Display::None {
          walk.source_cursor += child_pending
            .pending_children
            .as_slice()
            .iter()
            .map(Node::subtree_len)
            .sum::<usize>();
          continue;
        }

        stack.push(child_pending);
        continue;
      }

      let Some(finished) = stack.pop() else {
        return self.push_empty(parent_context);
      };

      if finished.owns_list_ordinals {
        finished
          .list_ordinals
          .record_count(finished.source_order, walk.list_item_counts);
      } else if let Some(parent) = stack.last_mut() {
        parent.list_ordinals = finished.list_ordinals;
      }

      let mut roots = Vec::new();
      let boxes = stack
        .last_mut()
        .map_or(&mut roots, |parent| &mut parent.rendered_children);

      finished.finish(self, &mut walk.counters, boxes);
      if stack.is_empty() {
        return roots
          .into_iter()
          .next()
          .unwrap_or_else(|| self.push_empty(parent_context));
      }
    }
  }

  fn push_empty(&mut self, parent_context: &BoxStyle) -> DraftId {
    self.push(
      LayoutBox::new(
        parent_context.clone(),
        NodeOrigin::Anonymous,
        Some(Node::container([])),
      ),
      Vec::new(),
    )
  }

  /// Blockifies, trims, and wraps `children` as their parent's display requires.
  pub(in crate::layout) fn normalize_children(
    &mut self,
    context: &mut BoxStyle,
    mut children: Vec<DraftId>,
    blockifies: bool,
  ) -> Vec<DraftId> {
    let makes_items = context.style.base_data.display.should_blockify_children();

    // CSS Flexbox L1 §4 and Grid L1 §6: each contiguous sequence of child text runs is one
    // anonymous item. Only `display: contents` leaves runs beside each other.
    if makes_items {
      children = self.wrap_runs(
        children,
        |child| child.flags.contains(BoxFlags::TEXT_RUN) || child.is_br(),
        |builder, run| {
          if matches!(run[..], [text] if !builder[text].is_br()) {
            run
          } else if run
            .iter()
            .all(|&child| builder[child].is_collapsible_whitespace_only_text_node())
          {
            Vec::new()
          } else {
            vec![builder.anonymous_block(context, run, BoxFlags::default())]
          }
        },
      );
      for &child in &children {
        self[child].flags |= BoxFlags::FLEX_OR_GRID_ITEM;
      }
    }

    if LayoutBox::holds_table_parts(context) {
      return self.fix_up_table_children(context, children);
    }

    if makes_items {
      // CSS Flexbox L1 §4 / Grid L1 §6: collapsible whitespace-only text
      // between items is not rendered; every remaining child blockifies.
      children.retain(|&child| !self[child].is_collapsible_whitespace_only_text_node());
      for &child in &children {
        self[child].context.blockify();
      }

      return children;
    }

    let mut children = self.wrap_orphan_table_parts(context, children);

    self.drop_collapsible_boundary_whitespace(
      &mut children,
      context.style.base_data.display.is_inline(),
    );

    // Out-of-flow boxes and floats stay out of anonymous blocks, as Blink's
    // `LayoutBlockFlow::AddChild` keeps them (#738).
    let has_inline = children
      .iter()
      .any(|&child| self[child].participates_in_inflow_inline_formatting_context());
    let has_block = children
      .iter()
      .any(|&child| !self[child].participates_in_inline_formatting_context());
    let has_out_of_flow = has_inline
      && children
        .iter()
        .any(|&child| self[child].is_out_of_flow() || self.holds_inline_out_of_flow(child));
    let parent_is_inline = context.style.base_data.display.is_inline();

    if parent_is_inline && has_block {
      if !blockifies {
        // Blink's `LayoutInline::CreateAnonymousContainerForBlockChildren`.
        return self.wrap_runs(
          children,
          |child| !child.participates_in_inline_formatting_context(),
          |builder, run| vec![builder.anonymous_block(context, run, BoxFlags::BLOCK_IN_INLINE)],
        );
      }

      context.blockify();
    }

    // A block parent wraps inline content holding out-of-flow boxes, so they lay out against a block.
    if !(has_inline && (has_block || (!parent_is_inline && has_out_of_flow))) {
      return children;
    }

    // Blink's `MakeChildrenNonInline`: an out-of-flow box or float stays in the run of inline
    // content around it, and a run of them alone stays among the block children.
    let mut wrapped = Vec::with_capacity(children.len());
    let mut has_prior_inflow = false;

    for run in children
      .chunk_by(|&a, &b| {
        self[a].participates_in_inline_formatting_context()
          == self[b].participates_in_inline_formatting_context()
      })
      .map(<[_]>::to_vec)
      .collect::<Vec<_>>()
    {
      if self[run[0]].participates_in_inline_formatting_context() {
        if run
          .iter()
          .any(|&child| self[child].participates_in_inflow_inline_formatting_context())
        {
          let flags = if has_prior_inflow {
            BoxFlags::TEXT_INDENT_CONTINUATION
          } else {
            BoxFlags::default()
          };

          has_prior_inflow = true;
          wrapped.push(self.anonymous_block(context, run, flags));
        } else {
          wrapped.extend(run);
        }
      } else {
        has_prior_inflow |= run.iter().any(|&child| !self[child].is_out_of_flow());
        wrapped.extend(run);
      }
    }
    wrapped
  }

  /// `children` with each run of the ones `in_run` picks replaced by what `wrap` makes of it.
  fn wrap_runs(
    &mut self,
    children: Vec<DraftId>,
    in_run: impl Fn(&LayoutBox) -> bool,
    wrap: impl Fn(&mut Self, Vec<DraftId>) -> Vec<DraftId>,
  ) -> Vec<DraftId> {
    if !children.iter().any(|&child| in_run(&self[child])) {
      return children;
    }

    let mut wrapped = Vec::with_capacity(children.len());

    for run in children
      .chunk_by(|&a, &b| in_run(&self[a]) == in_run(&self[b]))
      .map(<[_]>::to_vec)
      .collect::<Vec<_>>()
    {
      if in_run(&self[run[0]]) {
        wrapped.extend(wrap(self, run));
      } else {
        wrapped.extend(run);
      }
    }
    wrapped
  }

  /// Blink's `Text::TextLayoutObjectIsNeeded` (#711, #992), minus the ends-with-space refinement
  /// (inline collapsing already merges adjacent spaces).
  fn drop_collapsible_boundary_whitespace(
    &self,
    children: &mut Vec<DraftId>,
    parent_is_inline: bool,
  ) {
    let mut after_in_flow_inline = parent_is_inline;

    children.retain(|&child| {
      let child = &self[child];

      if child.is_collapsible_whitespace_only_text_node() && !after_in_flow_inline {
        return false;
      }

      if !child.is_out_of_flow() && child.context.style.base_data.float == Float::None {
        after_in_flow_inline = child.participates_in_inflow_inline_formatting_context();
      }
      true
    });
  }
}

/// The layout of an anonymous block box in `context`, whose direction it inherits, with a
/// `text-align` that moves the blocks it holds.
fn block_style(context: &ResolvedStyle) -> Rc<LayoutStyle> {
  let inherited = &context.style.inherited_data;
  let index = usize::from(inherited.direction == Direction::Rtl);
  let shared = BLOCK_STYLES.with(|styles| Rc::clone(&styles[index]));

  match inherited.text_align {
    text_align @ (TextAlign::WebkitLeft | TextAlign::WebkitCenter | TextAlign::WebkitRight) => {
      Rc::new(LayoutStyle {
        text_align,
        ..(*shared).clone()
      })
    }
    _ => shared,
  }
}

/// What building a render tree carries from node to node in document order: each node's matched
/// declarations by source order, the query containers by source order, the next source order, the
/// counters in scope, and the item count of each list that numbers its items from it.
struct TreeWalk<'a, 'm> {
  styles: MatchedStyleCache,
  matched_declarations: &'a MatchedDeclarations<'m>,
  containers: Option<&'a QueryContainers>,
  source_cursor: usize,
  counters: CountersAttachmentContext,
  list_item_counts: &'a mut ListItemCounts,
}

/// A `::before` or `::after` styled, its content still to be generated.
struct PendingPseudo {
  context: BoxStyle,
  items: Box<[ContentItem]>,
}

impl PendingPseudo {
  /// The pseudo-element `pseudo_matched` styles under `parent_context`, when it generates a box.
  pub(super) fn resolve(
    parent_context: &BoxStyle,
    pseudo_matched: MatchedDeclarationsView<'_>,
  ) -> Option<Self> {
    let mut resolved = parent_context.resolve_pseudo_style(pseudo_matched);

    if matches!(resolved.style.base_data.display, Display::None) {
      return None;
    }

    let items = match take(&mut resolved.style.misc1_data_mut().content) {
      ContentValue::Items(items) => items,
      _ => return None,
    };

    Some(Self {
      context: BoxStyle::from_resolved(parent_context, Rc::new(resolved)),
      items,
    })
  }
}

/// A node whose context is resolved while its children are still being built.
struct PendingBox {
  context: BoxStyle,
  /// The context its children resolve under when it is a query container, whose container units
  /// read it.
  container_context: Option<BoxStyle>,
  node: Node,
  source_order: usize,
  children_is_some: bool,
  pending_children: IntoIter<Node>,
  /// The index of the next of its children to build.
  next_child: usize,
  /// The one child a closed `<details>` shows, its summary.
  shown_child: Option<usize>,

  rendered_children: Vec<DraftId>,
  /// The `::after`, whose content reads the counters its siblings leave.
  pseudo_after: Option<PendingPseudo>,
  /// The `list-item` counter the node entered with, `None` when it gets no box.
  entered_counters: Option<ListItemCounter>,
  /// The ordinals of the items it encloses, its own when it owns them, else its enclosing list's.
  list_ordinals: ListItemOrdinals,
  marker_ordinal: Option<i32>,
  inside_list: bool,
  owns_list_ordinals: bool,
  /// Whether its parent blockifies it, as a flex or grid item or the tree's root.
  blockifies: bool,
  is_text_run: bool,
}

impl PendingBox {
  /// Blink's `AdjustStyleForDisplay` for the document element, whose `display: contents` computes
  /// to `block`.
  fn make_root_element(&mut self) {
    if self.context.style.base_data.display == Display::Contents {
      self.context.blockify();
    }
  }

  fn build(
    builder: &mut BoxBuilder,
    parent_context: &BoxStyle,
    mut node: Node,
    walk: &mut TreeWalk<'_, '_>,
    enclosing_ordinals: &mut ListItemOrdinals,
    inside_list: bool,
    blockifies: bool,
  ) -> Self {
    let source_order = walk.source_cursor;
    let is_text_run = node.is_text_run();

    walk.source_cursor += 1;
    let is_rule = node.is_rule();
    let resolved = parent_context.resolve_child_style(
      &mut node,
      source_order,
      walk.matched_declarations,
      Some(&mut walk.styles),
    );
    // A textarea's value is its text content, which its children stop carrying once taken.
    if node.is_element(HtmlTag::Textarea) && matches!(node.kind, NodeKind::Container { .. }) {
      walk.source_cursor += node.subtree_len() - 1;
      node.kind = NodeKind::Text(TextData {
        text: text_content(&node),
      });
    }

    let children = node.take_children();
    let children_is_some = children.is_some();
    let children = children.map_or_else(Vec::new, <[Node]>::into_vec);
    let shown_child = shown_child(&node, &children);
    let mut context = BoxStyle::from_resolved(parent_context, resolved);

    context.is_rule = is_rule;
    if let Some(mut control) = node.metadata.control {
      if let ControlPart::Radio { checked } = &mut control.part {
        *checked &= !walk
          .matched_declarations
          .get(source_order)
          .is_some_and(|matched| matched.unchecked_radio());
      }
      context.control = Some(control);
      adjust_control(&mut context, control);
    }
    if node.is_element(HtmlTag::Table) {
      context.table_cell_style = node.table_cell_style();
    }
    context.image_density = node.image_density();
    if context.style.base_data.display == Display::Contents && !node.unboxes() {
      context.style_mut().base_data_mut().display = Display::None;
    }

    let container_context = walk
      .containers
      .and_then(|containers| containers.get(&source_order))
      .map(|container| {
        let mut container_context = context.clone();

        container_context
          .set_container_size(container.size_within(context.cascade_sizing().container_size));
        container_context
      });
    let display = context.style.base_data.display;
    let marker_ordinal =
      (display == Display::ListItem).then(|| enclosing_ordinals.next_value(&node, &context.style));
    // Items count within their enclosing list owner, or within their parent when no list owner
    // encloses them.
    let owns_list_ordinals = !inside_list || is_list_owner(&node, &context.style);
    let list_ordinals = if owns_list_ordinals {
      ListItemOrdinals::new(&node, source_order, walk.list_item_counts)
    } else {
      *enclosing_ordinals
    };
    // Blink's `Element::LayoutObjectIsNeeded`: a `display: none` element gets no box, so neither
    // it nor a pseudo-element of it is counted.
    let entered_counters = (display != Display::None)
      .then(|| ListItemCounter::of(&node, display, &list_ordinals, enclosing_ordinals));

    if let Some(list_item) = entered_counters {
      walk.counters.enter_object(&context.style, list_item);
      if !builder.targets.0.is_empty()
        && let Some(id) = node.id()
        && let Some(target) = builder.targets.0.get_mut(id)
      {
        for (name, values) in target {
          if values.is_empty() {
            *values = walk.counters.get_counter_values(name, false);
          }
        }
      }
    }

    let element_matched = entered_counters
      .is_some()
      .then(|| walk.matched_declarations.get(source_order))
      .flatten();
    let pseudo_parent = container_context.as_ref().unwrap_or(&context);
    let pseudo_before = element_matched
      .and_then(|m| m.before())
      .and_then(|m| PendingPseudo::resolve(pseudo_parent, m))
      .map(|pseudo| builder.push_pseudo(pseudo, &node, &mut walk.counters));
    let pseudo_after = element_matched
      .and_then(|m| m.after())
      .and_then(|m| PendingPseudo::resolve(pseudo_parent, m));
    let pseudo_before_present = pseudo_before.is_some();

    let has_generated_children =
      marker_ordinal.is_some() || pseudo_before.is_some() || pseudo_after.is_some();
    let mut rendered_children = pseudo_before.unwrap_or_default();

    rendered_children.reserve_exact(children.len() + usize::from(pseudo_after.is_some()));

    // As Blink's `CanHaveWhitespaceChildren` does, a flex or grid container drops white-space-only
    // text that no text precedes, whatever its `white-space`. The element's own text comes first.
    let drops_own_text =
      context.style.base_data.display.should_blockify_children() && node.is_whitespace_only_text();

    // Folded text returns as a child beside generated content, so `::before` comes first.
    if (pseudo_before_present || pseudo_after.is_some())
      && !drops_own_text
      && TextControl::of(&node).is_none()
      && let Some(text) = node.take_text()
    {
      rendered_children.push(builder.generated_sibling_text(&context, text));
    }

    Self {
      source_order,
      children_is_some: children_is_some || has_generated_children,
      list_ordinals,
      inside_list: inside_list || is_list_owner(&node, &context.style),
      owns_list_ordinals,
      blockifies,
      is_text_run,
      context,
      container_context,
      node,
      rendered_children,
      pending_children: children.into_iter(),
      next_child: 0,
      shown_child,

      pseudo_after,
      entered_counters,
      marker_ordinal,
    }
  }

  /// Appends this box to its parent, or its children for `display: contents`.
  fn finish(
    mut self,
    builder: &mut BoxBuilder,
    counters: &mut CountersAttachmentContext,
    boxes: &mut Vec<DraftId>,
  ) {
    let control = TextControl::of(&self.node);

    if control.is_none()
      && let Some(after) = self.pseudo_after.take()
    {
      self
        .rendered_children
        .extend(builder.push_pseudo(after, &self.node, counters));
    }

    if let Some(list_item) = self.entered_counters {
      counters.leave_object(&self.context.style, list_item);
    }

    if self.context.style.base_data.display == Display::Contents {
      boxes.extend(self.finish_contents(builder));
      return;
    }

    if let Some(control) = control {
      boxes.push(self.finish_text_control(builder, control));
      return;
    }

    // Text a table part holds itself goes into an anonymous child, as a run of text would. White
    // space alone stays, for a flex or grid parent to drop.
    if LayoutBox::holds_table_parts(&self.context)
      && !self.node.is_whitespace_only_text()
      && let Some(text) = self.node.take_text()
    {
      self
        .rendered_children
        .insert(0, builder.generated_sibling_text(&self.context, text));
      self.children_is_some = true;
    }

    let mut context = self.context;
    let children = if self.children_is_some {
      builder.normalize_children(&mut context, self.rendered_children, self.blockifies)
    } else {
      Self::anonymous_text_child(builder, &context, &self.node)
        .into_iter()
        .collect()
    };
    let marker_context = self
      .marker_ordinal
      .map(|_| self.container_context.unwrap_or_else(|| context.clone()));
    let mut layout_box = LayoutBox::new(
      context,
      NodeOrigin::Authored {
        source_order: self.source_order,
      },
      Some(self.node),
    );

    if self.is_text_run {
      layout_box.flags |= BoxFlags::TEXT_RUN;
    }

    let id = builder.push(layout_box, children);

    if let Some((ordinal, context)) = self.marker_ordinal.zip(marker_context)
      && let Some(marker) = list_marker(builder, &context, ordinal)
    {
      builder.attach_marker(id, marker);
    }

    boxes.push(id);
  }

  /// Closes a `display: contents` element, whose own text becomes an anonymous inline of its
  /// parent. Generated content took that text already.
  fn finish_contents(mut self, builder: &mut BoxBuilder) -> Vec<DraftId> {
    if let Some(text) = self.node.take_text() {
      self
        .rendered_children
        .insert(0, builder.generated_sibling_text(&self.context, text));
    }

    for &child in &self.rendered_children {
      if builder[child].flags.contains(BoxFlags::TEXT_RUN) {
        builder[child].flags |= BoxFlags::OPENS_INLINE;
      }
    }

    self.rendered_children
  }

  /// Closes a text control, which Blink lays out as a block container whatever its `display`, and
  /// whose inner editor stands in for its generated content.
  fn finish_text_control(mut self, builder: &mut BoxBuilder, mut control: TextControl) -> DraftId {
    control.adjust_host_style(self.context.style_mut());

    let display = self.context.style.base_data.display;

    if display != Display::None {
      self.context.style_mut().base_data_mut().display = if display.is_inline_level() {
        Display::InlineBlock
      } else {
        Display::Block
      };
    }

    let editor = builder.push(control.inner_editor(&self.context, &self.node), Vec::new());
    let mut host = LayoutBox::new(
      self.context,
      NodeOrigin::Authored {
        source_order: self.source_order,
      },
      Some(self.node),
    );

    host.text_control = Some(TextControlBox::Host(control));
    builder.push(host, vec![editor])
  }

  /// The text a childless flex or grid item carries, wrapped as its own child.
  fn anonymous_text_child(
    builder: &mut BoxBuilder,
    context: &BoxStyle,
    node: &Node,
  ) -> Option<DraftId> {
    if !context.style.base_data.display.should_blockify_children() {
      return None;
    }

    let text = node.inline_content().and_then(|content| match content {
      InlineContentKind::Text(text) => Some(text.into_owned()),
      InlineContentKind::Box => None,
    })?;

    Some(builder.anonymous_text_item(context, text))
  }
}

thread_local! {
  /// The layout an anonymous block box takes in place of a computed style, shared by all of them
  /// in each direction.
  static BLOCK_STYLES: [Rc<LayoutStyle>; 2] = [Direction::Ltr, Direction::Rtl]
    .map(|direction| Rc::new(LayoutStyle { direction, ..LayoutStyle::default() }));
}
