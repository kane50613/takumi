//! Builds the box tree from the element tree, as Blink's
//! [`LayoutTreeBuilder`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/dom/layout_tree_builder.h)
//! does.

use std::{mem::take, rc::Rc, vec::IntoIter};

#[cfg(feature = "fragmentation")]
use crate::layout::counters::PageObject;
use crate::layout::widget::{adjust_control, adjust_menu_list_inner, render_widgets, shown_child};
use crate::{
  context::{BoxStyle, ResolvedStyle},
  form_control::{ControlPart, is_drop_down_select, text_content},
  geometry::{NodeId, Size},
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
    MatchRoot, MatchedDeclarationsView, NodeMatchedDeclarations, QueryContainer, QueryContainers,
    QueryFont, match_stylesheets_in_containers,
  },
  style::{
    BackgroundClip, BackgroundImage, BackgroundImages, ComputedStyle, ContainerName, ContainerType,
    ContentItem, ContentValue, Direction, Display, Float, MatchedStyleCache, TextAlign,
  },
};

use super::render_node::{NodeOrigin, RenderNode};
use super::{LayoutTree, RecentStyles};
use crate::{geometry::Rect, layout::table::TableStructure, layout_unit::BoxStrut};

impl RenderNode {
  /// An anonymous box laid out with `layout_style` instead of its computed style.
  fn anonymous(
    context: BoxStyle,
    node: Option<Node>,
    children: Option<Box<[RenderNode]>>,
    layout_style: Rc<LayoutStyle>,
  ) -> Self {
    let mut anonymous = Self::new(context, NodeOrigin::Anonymous, node, children);

    anonymous.layout_style_override = Some(layout_style);
    anonymous
  }

  pub(in crate::layout) fn anonymous_text_item(parent_context: &BoxStyle, text: String) -> Self {
    Self::text_item(BoxStyle::for_anonymous(parent_context), text)
  }

  fn text_item(context: BoxStyle, text: String) -> Self {
    let layout_style = block_style(&context);
    let mut item = Self::anonymous(context, None, None, layout_style);

    item.anonymous_text_content = Some(text);
    item.force_inline_layout = true;
    item.is_text_run = true;
    item
  }

  fn anonymous_block_container(parent_context: &BoxStyle, children: Vec<RenderNode>) -> Self {
    let context = BoxStyle::for_anonymous(parent_context);
    let layout_style = block_style(&context);

    Self::anonymous(
      context,
      None,
      Some(children.into_boxed_slice()),
      layout_style,
    )
  }

  /// Blink's `LayoutInline::CreateAnonymousContainerForBlockChildren`, which takes the inline box's
  /// direction for the blocks it holds.
  fn block_in_inline(parent_context: &BoxStyle, children: Vec<RenderNode>) -> Self {
    let context = BoxStyle::for_anonymous(parent_context);
    let layout_style = block_style(&context);
    let mut block = Self::anonymous(
      context,
      None,
      Some(children.into_boxed_slice()),
      layout_style,
    );

    block.is_block_in_inline = true;
    block
  }

  pub(in crate::layout) fn anonymous_image_item(
    parent_context: &BoxStyle,
    image: BackgroundImage,
  ) -> Self {
    // Cap image content to the parent pseudo's box so explicit `width` / `height`
    // on the pseudo wins over intrinsic / default sizing.
    let max_size = Size::all(LayoutLength::Percent(1.0));

    match image {
      BackgroundImage::Url(url) => Self::anonymous(
        BoxStyle::for_anonymous(parent_context),
        Some(Node::image(url)),
        None,
        Rc::new(LayoutStyle {
          max_size,
          ..LayoutStyle::default()
        }),
      ),
      gradient => {
        let mut context = BoxStyle::for_anonymous(parent_context);

        context.style_mut().background_data_mut().background_image =
          Some(BackgroundImages::from([gradient]));
        Self::anonymous(
          context,
          Some(Node::container([])),
          None,
          // css-images-3 §5.1 default object size when the parent is auto.
          Rc::new(LayoutStyle {
            size: Size {
              width: LayoutLength::Fixed(300.0),
              height: LayoutLength::Fixed(150.0),
            },
            max_size,
            ..LayoutStyle::default()
          }),
        )
      }
    }
  }

  /// An element's own text, moved into a child so generated content can precede it or its
  /// content can align.
  fn generated_sibling_text(parent_context: &BoxStyle, text: String) -> Self {
    let (style, sizing, current_color) =
      parent_context.resolve_pseudo_style(&MatchedDeclarationsView::default());
    let context = BoxStyle::from_parent(parent_context, style, sizing, current_color);

    Self::text_item(context, text)
  }

  /// Blink's `CreateAnonymousPageLayoutObject`: an anonymous block of the page context, styled as
  /// `context` and laid out as `layout_style`, holding `children`.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn page_box(
    context: BoxStyle,
    children: Box<[Self]>,
    layout_style: LayoutStyle,
  ) -> Self {
    let mut page = Self::anonymous(
      context,
      Some(Node::container([])),
      Some(children),
      Rc::new(layout_style),
    );
    page.number_boxes();
    page
  }

  /// Blink's `CreateBlockNodeIfNeeded`: the children the `content` of a page-margin box styled
  /// as `context` generates, `None` when it is `normal` or `none`.
  #[cfg(feature = "fragmentation")]
  pub(in crate::layout) fn page_margin_content(
    context: &BoxStyle,
    counters: &mut CountersAttachmentContext,
  ) -> Option<Box<[Self]>> {
    let ContentValue::Items(items) = &context.style.misc1_data.content else {
      return None;
    };

    counters.enter_page_object(&context.style, PageObject::MarginBox);

    let mut children =
      Self::pseudo_content_children(&Node::container([]), context, items.clone(), counters);

    counters.leave_page_object(&context.style, PageObject::MarginBox);

    // The box is a block container, where generated images sit in the text's lines.
    for child in &mut children {
      if child.anonymous_text_content.is_none() {
        child.context.style_mut().base_data_mut().display = Display::Inline;

        if let Some(style) = &mut child.layout_style_override {
          Rc::make_mut(style).display = Display::Inline;
        }
      }
    }

    Some(children)
  }

  /// The children `items` generate: an image each, and the text between them as one anonymous
  /// text item, as Blink wraps adjacent generated text in one anonymous flex or grid item.
  fn pseudo_content_children(
    originating_node: &Node,
    pseudo_context: &BoxStyle,
    items: Box<[ContentItem]>,
    counters: &mut CountersAttachmentContext,
  ) -> Box<[Self]> {
    let mut children = Vec::with_capacity(items.len());
    let mut text = String::new();
    let mut alternative = None;
    let direction = pseudo_context.style.inherited_data.direction;
    let flush = |text: &mut String, children: &mut Vec<Self>| {
      if !text.is_empty() {
        children.push(Self::anonymous_text_item(pseudo_context, take(text)));
      }
    };

    for item in items {
      match item {
        ContentItem::Image(image) => {
          flush(&mut text, &mut children);
          children.push(Self::anonymous_image_item(pseudo_context, *image));
        }
        ContentItem::Alternative(items) => {
          let mut resolved = String::new();

          for item in &items {
            Self::push_content_text(&mut resolved, item, originating_node, direction, counters);
          }

          alternative = Some(Rc::<str>::from(resolved));
        }
        item => {
          Self::push_content_text(&mut text, &item, originating_node, direction, counters);
        }
      }
    }

    flush(&mut text, &mut children);

    // The boxes share one string, which is read once for all of them.
    if let Some(alternative) = alternative {
      for child in &mut children {
        child.alternative_text = Some(Rc::clone(&alternative));
      }
    }

    children.into_boxed_slice()
  }

  /// Appends the text `item` generates, nothing for one that is not text.
  fn push_content_text(
    text: &mut String,
    item: &ContentItem,
    originating_node: &Node,
    direction: Direction,
    counters: &mut CountersAttachmentContext,
  ) {
    match item {
      ContentItem::Text(content) => text.push_str(content),
      ContentItem::Attr(attr) => text.push_str(
        originating_node
          .attribute(&attr.name)
          .unwrap_or(&attr.fallback),
      ),
      ContentItem::Counter(counter) => {
        let values = counters.get_counter_values(&counter.name, counter.separator.is_none());

        text.push_str(&counter.text(&values, direction));
      }
      ContentItem::Image(_) | ContentItem::Alternative(_) => {}
    }
  }

  /// The box of `pseudo`, entering and leaving it in `counters` around its content.
  fn from_pseudo(
    pseudo: PendingPseudo,
    originating_node: &Node,
    counters: &mut CountersAttachmentContext,
  ) -> Box<[Self]> {
    let PendingPseudo {
      context: mut pseudo_context,
      items,
    } = pseudo;

    counters.enter_object(&pseudo_context.style, ListItemCounter::None);

    let mut children =
      Self::pseudo_content_children(originating_node, &pseudo_context, items, counters);

    counters.leave_object(&pseudo_context.style, ListItemCounter::None);

    if pseudo_context.style.base_data.display == Display::Contents {
      return children;
    }

    // A flex or grid pseudo-element lays its content out as items, as a table one fixes up its
    // parts.
    if Self::holds_table_parts(&pseudo_context)
      || pseudo_context
        .style
        .base_data
        .display
        .should_blockify_children()
    {
      children = Self::normalize_children(&mut pseudo_context, children, false);
    }

    Box::from([Self::new(
      pseudo_context,
      NodeOrigin::Pseudo,
      Some(Node::container([])),
      Some(children),
    )])
  }

  /// The marker as the item's first child, as Blink's `::marker` is.
  fn attach_marker(&mut self, marker: RenderNode) {
    if self.should_create_inline_layout() {
      self.insert_first_child(marker);
      return;
    }

    let has_block_content = self.children.as_deref().is_some_and(|children| {
      children
        .iter()
        .any(|child| !child.participates_in_inline_formatting_context())
    });

    if !has_block_content {
      // Text of its own, or nothing at all: the marker shares that line.
      self.force_inline_layout = true;
      self.insert_first_child(marker);
      return;
    }

    if marker.is_outside_list_marker() {
      self.insert_first_child(marker);
      return;
    }

    // Block-level content an inside marker may not join, so it gets a line of its own.
    let mut line = RenderNode::anonymous_block_container(&self.context, vec![marker]);
    line.force_inline_layout = true;

    self.insert_first_child(line);
  }

  fn insert_first_child(&mut self, child: RenderNode) {
    let mut children = Vec::from(self.children.take().unwrap_or_default());

    children.insert(0, child);
    self.children = Some(children.into_boxed_slice());
  }

  /// Attaches already styled children to a new root and numbers the resulting tree together.
  pub fn with_children(mut self, children: Box<[Self]>) -> Self {
    self.children = Some(children);
    self.number_boxes();
    self
  }

  fn number_boxes(&mut self) {
    enum Visit<'a> {
      Enter(&'a mut RenderNode),
      Leave(&'a mut usize),
    }

    let mut stack = vec![Visit::Enter(&mut *self)];
    let mut order = 0;
    while let Some(visit) = stack.pop() {
      match visit {
        Visit::Enter(node) => {
          node.order = order;
          node.layout_style = None;
          node.table = None;
          order += 1;
          stack.push(Visit::Leave(&mut node.subtree_end));
          stack.extend(node.children.iter_mut().flatten().rev().map(Visit::Enter));
        }
        Visit::Leave(end) => *end = order,
      }
    }
    let mut styles = RecentStyles::default();
    let mut pending = vec![self];
    while let Some(node) = pending.pop() {
      let display = node.context.style.base_data.display;
      if display.is_table() {
        let table = TableStructure::of(node, 0);
        node.resolve_table_styles(&mut styles, &table);
        node.table = Some(Rc::new(table));
      } else if node.layout_style.is_none() {
        node.resolve_layout_style(&mut styles, |_| {});
      }
      pending.extend(node.children.iter_mut().flatten().rev());
    }
  }

  fn resolve_layout_style(
    &mut self,
    styles: &mut RecentStyles<LayoutStyle>,
    adjust: impl FnOnce(&mut LayoutStyle),
  ) {
    let mut style = self.layout_box_style(&self.context.sizing);
    adjust(&mut style);
    self.layout_style = Some(styles.share(style));
  }

  fn resolve_table_styles(
    &mut self,
    styles: &mut RecentStyles<LayoutStyle>,
    table: &TableStructure,
  ) {
    let border = |b: BoxStrut| Rect {
      left: b.left.to_float(),
      right: b.right.to_float(),
      top: b.top.to_float(),
      bottom: b.bottom.to_float(),
    };
    self.resolve_layout_style(styles, |style| {
      if table.borders.is_collapsed {
        style.border = border(table.borders.table_border());
        style.padding = Rect::all(LayoutLength::Fixed(0.0));
      }
    });
    let children = self.children.as_deref_mut().unwrap_or_default();
    let part = |style: &mut LayoutStyle| {
      style.border = border(BoxStrut::ZERO);
      style.padding = Rect::all(LayoutLength::Fixed(0.0));
    };
    for ((index, _), section) in table.grouped.sections().zip(&table.sections) {
      let group = &mut children[index];
      group.resolve_layout_style(styles, part);
      for (row, row_part) in group.children.iter_mut().flatten().zip(&section.rows) {
        row.resolve_layout_style(styles, part);
        for (cell, cell_part) in row.children.iter_mut().flatten().zip(&row_part.cells) {
          cell.resolve_layout_style(styles, |style| {
            style.border = border(cell_part.borders);
            style.size = Size::all(LayoutLength::Auto);
            style.min_size = Size::all(LayoutLength::Auto);
            style.max_size = Size::all(LayoutLength::Auto);
            style.margin = Rect::all(LayoutLength::Fixed(0.0));
          });
        }
      }
    }
    for &index in &table.grouped.columns {
      let column = &mut children[index];
      let hide = |style: &mut LayoutStyle| style.display = Display::None;
      column.resolve_layout_style(styles, hide);
      for child in column.children.iter_mut().flatten() {
        child.resolve_layout_style(styles, hide);
      }
    }
  }

  /// Builds a render tree from a node under the given parent context.
  pub fn from_node(parent_context: &BoxStyle, node: Node) -> Self {
    Self::build(parent_context, node, MatchRoot::Element)
  }

  /// Builds a render tree from `initial_containing_block`, a box that stands in for the initial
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
    select_image_sources(&mut node, parent_context.sizing.viewport);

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
      let sizes = tree.query_containers();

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
      parent_context.sizing.viewport,
      parent_context.resources.cache().tailwind(),
      containers,
      parent_context.style.inherited_language(),
      parent_context.resources.warnings(),
    );
    let mut list_item_counts = ListItemCounts::default();

    // An `ol` with `reversed` and no `start` numbers its items down from their count, which a first
    // build finds before the second numbers them.
    if counts_list_items(&node) {
      Self::from_node_iterative(
        parent_context,
        node.clone(),
        &matched_styles,
        containers,
        blockifies_children,
        &mut list_item_counts,
      );
    }

    let mut tree = Self::from_node_iterative(
      parent_context,
      node,
      &matched_styles,
      containers,
      blockifies_children,
      &mut list_item_counts,
    );

    tree.make_root_element();
    if blockifies_children {
      for child in tree.children.iter_mut().flatten() {
        child.make_root_element();
      }
      if let Some(root) = tree.children.iter_mut().flatten().next() {
        root.propagate_background_to_canvas();
      }
    } else {
      tree.propagate_background_to_canvas();
    }
    tree.number_boxes();
    tree
  }

  /// Moves the background of an `<html>` root element, or of its first `<body>` when it has none, to
  /// the canvas, as Blink's `StyleResolver::PropagateStyleToViewport` does. A tree rooted in a
  /// `<body>` moves that one's, and any other tree has no canvas background.
  /// <https://drafts.csswg.org/css-backgrounds/#special-backgrounds>
  fn propagate_background_to_canvas(&mut self) {
    let source = if self.is_element(HtmlTag::Body)
      || (self.is_element(HtmlTag::Html) && self.context.has_background())
    {
      self.take_background()
    } else if self.is_element(HtmlTag::Html) && !self.context.style.has_containment() {
      self
        .first_body()
        .filter(|body| !body.context.style.has_containment())
        .and_then(Self::take_background)
    } else {
      None
    };

    self.canvas_background = source.map(Box::new);
  }

  pub(super) fn is_element(&self, tag: HtmlTag) -> bool {
    self.node.as_ref().is_some_and(|node| node.is_element(tag))
  }

  /// The first `<body>` among its children, looking through the anonymous boxes around them.
  fn first_body(&mut self) -> Option<&mut RenderNode> {
    self.children.iter_mut().flatten().find_map(|child| {
      if child.is_element(HtmlTag::Body) {
        Some(child)
      } else if child.origin == NodeOrigin::Anonymous {
        child.first_body()
      } else {
        None
      }
    })
  }

  /// Leaves the box without a background and returns a box that has it, clipped to its border box
  /// whatever its `background-clip`.
  fn take_background(&mut self) -> Option<RenderNode> {
    if !self.context.has_background() {
      return None;
    }

    let mut context = self.context.clone();

    context.style_mut().background_data_mut().background_clip = BackgroundClip::BorderBox;
    self.context.style_mut().background_data = ComputedStyle::default().background_data;
    Some(Self::new(
      context,
      NodeOrigin::Anonymous,
      self.node.clone(),
      None,
    ))
  }

  /// Whether a box in it is a query container.
  fn holds_query_container(&self) -> bool {
    self.context.style.misc_data.container_type != ContainerType::Normal
      || self
        .children
        .iter()
        .flatten()
        .any(RenderNode::holds_query_container)
  }

  /// Whether a length of a box in it resolved against a query container while the tree built.
  /// Approximate: a `list-style-image` gradient resolves its container units only when painted, so
  /// a tree that reads a container there alone builds once, and the gradient reads the viewport.
  pub(super) fn reads_query_container(&self) -> bool {
    self.context.sizing.container_read.get()
      || self
        .children
        .iter()
        .flatten()
        .any(RenderNode::reads_query_container)
  }

  /// The query containers among its boxes, sized by laying it out in its viewport, which a renderer
  /// lays the tree out in too. Approximate: a PDF finds them in its first page area, so a later
  /// page kind of another content width reads the first one's container sizes, where Blink sizes
  /// each fragment's containers in its own page.
  fn query_containers(&self) -> QueryContainers {
    let mut tree = LayoutTree::from_render_node(self);
    let available_space = tree.initial_containing_block(self.context.sizing.viewport.into());

    tree.compute_layout(available_space);

    let found: Vec<(NodeId, usize, ContainerType, ContainerName, QueryFont)> = tree
      .render_nodes
      .iter()
      .enumerate()
      .filter_map(|(index, render_node)| {
        let NodeOrigin::Authored { source_order } = render_node.origin else {
          return None;
        };
        let style = &render_node.context.style.misc_data;
        let node = tree.node_at_slot(index);

        // Blink's `ContainerQueryEvaluator::UpdateContainerSize` keeps the axes it contains.
        (style.container_type != ContainerType::Normal || !style.container_name.0.is_empty()).then(
          || {
            (
              node,
              source_order,
              tree.layout_style(node).contained_container_type(),
              style.container_name.clone(),
              QueryFont::of(&render_node.context.sizing),
            )
          },
        )
      })
      .collect();
    let results = tree.into_results();

    found
      .into_iter()
      .filter_map(|(node, source_order, container_type, name, font)| {
        let size = results.layout(node).ok()?.content_box_size();

        Some((
          source_order,
          QueryContainer {
            container_type,
            name,
            size,
            font,
          },
        ))
      })
      .collect()
  }

  /// The root blockified and establishing a formatting context, per
  /// [CSS Display §2.7](https://drafts.csswg.org/css-display/#transformations).
  fn make_root_element(&mut self) {
    if self.is_inline_level() {
      self.context.blockify();
    }
    self.is_root_element = true;
  }

  fn from_node_iterative(
    parent_context: &BoxStyle,
    root: Node,
    matched_declarations: &[NodeMatchedDeclarations<'_>],
    containers: Option<&QueryContainers>,
    root_blockifies_children: bool,
    list_item_counts: &mut ListItemCounts,
  ) -> Self {
    let mut walk = TreeWalk {
      styles: MatchedStyleCache::default(),
      matched_declarations,
      containers,
      source_cursor: 0,
      counters: CountersAttachmentContext::default(),
      list_item_counts,
    };
    let mut stack = vec![PendingRenderNode::build(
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
        return RenderNode::empty(parent_context);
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
        let mut child_pending = PendingRenderNode::build(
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
        return RenderNode::empty(parent_context);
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

      finished.finish(&mut walk.counters, boxes);
      if stack.is_empty() {
        return roots
          .into_iter()
          .next()
          .unwrap_or_else(|| RenderNode::empty(parent_context));
      }
    }
  }

  fn empty(parent_context: &BoxStyle) -> Self {
    Self::new(
      parent_context.clone(),
      NodeOrigin::Anonymous,
      Some(Node::container([])),
      None,
    )
  }

  /// Blockifies, trims, and wraps `children` as their parent's display requires.
  pub(in crate::layout) fn normalize_children(
    context: &mut BoxStyle,
    mut children: Box<[RenderNode]>,
    blockifies: bool,
  ) -> Box<[RenderNode]> {
    let makes_items = context.style.base_data.display.should_blockify_children();

    // CSS Flexbox L1 §4 and Grid L1 §6: each contiguous sequence of child text runs is one
    // anonymous item. Only `display: contents` leaves runs beside each other.
    if makes_items {
      children = wrap_runs(
        children,
        |child| child.is_text_run || child.is_br(),
        |run| {
          if matches!(&run[..], [text] if !text.is_br()) {
            run
          } else if run
            .iter()
            .all(RenderNode::is_collapsible_whitespace_only_text_node)
          {
            Vec::new()
          } else {
            vec![RenderNode::anonymous_block_container(context, run)]
          }
        },
      );
    }

    for child in &mut children {
      child.is_flex_or_grid_item = makes_items;
    }
    if RenderNode::holds_table_parts(context) {
      return RenderNode::fix_up_table_children(context, Vec::from(children))
        .unwrap_or_default()
        .into_boxed_slice();
    }

    if makes_items {
      // CSS Flexbox L1 §4 / Grid L1 §6: collapsible whitespace-only text
      // between items is not rendered; every remaining child blockifies.
      let mut children = Vec::from(children);
      children.retain(|child| !child.is_collapsible_whitespace_only_text_node());
      for child in &mut children {
        child.context.blockify();
      }

      return children.into_boxed_slice();
    }

    let children = RenderNode::wrap_orphan_table_parts(context, children);
    // Blink's `Text::TextLayoutObjectIsNeeded` (#711, #992).
    let children = drop_collapsible_boundary_whitespace(
      Vec::from(children),
      context.style.base_data.display.is_inline(),
    )
    .into_boxed_slice();

    // Out-of-flow boxes and floats stay out of anonymous blocks, as Blink's
    // `LayoutBlockFlow::AddChild` keeps them (#738).
    let has_inline = children
      .iter()
      .any(RenderNode::participates_in_inflow_inline_formatting_context);
    let has_block = children
      .iter()
      .any(|child| !child.participates_in_inline_formatting_context());
    let has_out_of_flow = has_inline
      && children
        .iter()
        .any(|child| child.is_out_of_flow() || child.holds_inline_out_of_flow());
    let parent_is_inline = context.style.base_data.display.is_inline();

    if parent_is_inline && has_block {
      if !blockifies {
        return wrap_runs(
          children,
          |child| !child.participates_in_inline_formatting_context(),
          |run| vec![RenderNode::block_in_inline(context, run)],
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
    wrap_runs(
      children,
      RenderNode::participates_in_inline_formatting_context,
      |run| {
        if run
          .iter()
          .any(RenderNode::participates_in_inflow_inline_formatting_context)
        {
          vec![RenderNode::anonymous_block_container(context, run)]
        } else {
          run
        }
      },
    )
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

/// `children` with each run of the ones `in_run` picks replaced by what `wrap` makes of it.
fn wrap_runs(
  children: Box<[RenderNode]>,
  in_run: impl Fn(&RenderNode) -> bool,
  wrap: impl Fn(Vec<RenderNode>) -> Vec<RenderNode>,
) -> Box<[RenderNode]> {
  let mut wrapped = Vec::new();
  let mut run = Vec::new();

  for child in children {
    if in_run(&child) {
      run.push(child);

      continue;
    }

    if !run.is_empty() {
      wrapped.extend(wrap(take(&mut run)));
    }

    wrapped.push(child);
  }

  if !run.is_empty() {
    wrapped.extend(wrap(run));
  }

  wrapped.into_boxed_slice()
}

// Mirrors Blink's Text::TextLayoutObjectIsNeeded, minus the ends-with-space
// refinement (inline collapsing already merges adjacent spaces).
fn drop_collapsible_boundary_whitespace(
  input: Vec<RenderNode>,
  parent_is_inline: bool,
) -> Vec<RenderNode> {
  let mut out = Vec::with_capacity(input.len());
  let mut after_in_flow_inline = parent_is_inline;

  for child in input {
    if child.is_collapsible_whitespace_only_text_node() && !after_in_flow_inline {
      continue;
    }

    if !child.is_out_of_flow() && child.context.style.base_data.float == Float::None {
      after_in_flow_inline = child.participates_in_inflow_inline_formatting_context();
    }

    out.push(child);
  }

  out
}

/// What building a render tree carries from node to node in document order: each node's matched
/// declarations by source order, the query containers by source order, the next source order, the
/// counters in scope, and the item count of each list that numbers its items from it.
struct TreeWalk<'a, 'm> {
  styles: MatchedStyleCache,
  matched_declarations: &'a [NodeMatchedDeclarations<'m>],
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
    pseudo_matched: &MatchedDeclarationsView<'_>,
  ) -> Option<Self> {
    let (mut style, sizing, current_color) = parent_context.resolve_pseudo_style(pseudo_matched);

    if matches!(style.base_data.display, Display::None) {
      return None;
    }

    let items = match take(&mut style.misc1_data_mut().content) {
      ContentValue::Items(items) => items,
      _ => return None,
    };

    Some(Self {
      context: BoxStyle::from_parent(parent_context, style, sizing, current_color),
      items,
    })
  }
}

/// A node whose context is resolved while its children are still being built.
struct PendingRenderNode {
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

  rendered_children: Vec<RenderNode>,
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

impl PendingRenderNode {
  /// Blink's `AdjustStyleForDisplay` for the document element, whose `display: contents` computes
  /// to `block`.
  fn make_root_element(&mut self) {
    if self.context.style.base_data.display == Display::Contents {
      self.context.blockify();
    }
  }

  pub(super) fn build(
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
          .is_some_and(|matched| matched.unchecked_radio);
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

        Rc::make_mut(&mut container_context.resolved)
          .sizing
          .container_size = container.size_within(context.sizing.container_size);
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
    }

    let element_matched = entered_counters
      .is_some()
      .then(|| walk.matched_declarations.get(source_order))
      .flatten();
    let pseudo_parent = container_context.as_ref().unwrap_or(&context);
    let pseudo_before = element_matched
      .and_then(|m| m.before())
      .and_then(|m| PendingPseudo::resolve(pseudo_parent, m))
      .map(|pseudo| RenderNode::from_pseudo(pseudo, &node, &mut walk.counters));
    let pseudo_after = element_matched
      .and_then(|m| m.after())
      .and_then(|m| PendingPseudo::resolve(pseudo_parent, m));
    let pseudo_before_present = pseudo_before.is_some();

    let has_generated_children =
      marker_ordinal.is_some() || pseudo_before.is_some() || pseudo_after.is_some();
    let mut rendered_children = pseudo_before.map_or_else(Vec::new, Vec::from);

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
      rendered_children.push(RenderNode::generated_sibling_text(&context, text));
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
  fn finish(mut self, counters: &mut CountersAttachmentContext, boxes: &mut Vec<RenderNode>) {
    let control = TextControl::of(&self.node);

    if control.is_none()
      && let Some(after) = self.pseudo_after.take()
    {
      self
        .rendered_children
        .extend(RenderNode::from_pseudo(after, &self.node, counters));
    }

    if let Some(list_item) = self.entered_counters {
      counters.leave_object(&self.context.style, list_item);
    }

    if self.context.style.base_data.display == Display::Contents {
      boxes.extend(self.finish_contents());
      return;
    }

    if let Some(control) = control {
      boxes.push(self.finish_text_control(control));
      return;
    }

    // Text a table part holds itself goes into an anonymous child, as a run of text would. White
    // space alone stays, for a flex or grid parent to drop.
    if RenderNode::holds_table_parts(&self.context)
      && !self.node.is_whitespace_only_text()
      && let Some(text) = self.node.take_text()
    {
      self
        .rendered_children
        .insert(0, RenderNode::generated_sibling_text(&self.context, text));
      self.children_is_some = true;
    }

    let mut context = self.context;
    let children = if self.children_is_some {
      Some(RenderNode::normalize_children(
        &mut context,
        self.rendered_children.into_boxed_slice(),
        self.blockifies,
      ))
    } else {
      Self::anonymous_text_child(&context, &self.node).map(|child| Box::from([child]))
    };
    let mut render_node = RenderNode::new(
      context,
      NodeOrigin::Authored {
        source_order: self.source_order,
      },
      Some(self.node),
      children,
    );

    render_node.is_text_run = self.is_text_run;

    if let Some(ordinal) = self.marker_ordinal
      && let Some(marker) = list_marker(
        self
          .container_context
          .as_ref()
          .unwrap_or(&render_node.context),
        ordinal,
      )
    {
      render_node.attach_marker(marker);
    }

    boxes.push(render_node);
  }

  /// Closes a `display: contents` element, whose own text becomes an anonymous inline of its
  /// parent. Generated content took that text already.
  fn finish_contents(mut self) -> Vec<RenderNode> {
    if let Some(text) = self.node.take_text() {
      self
        .rendered_children
        .insert(0, RenderNode::generated_sibling_text(&self.context, text));
    }

    self.rendered_children
  }

  /// Closes a text control, which Blink lays out as a block container whatever its `display`, and
  /// whose inner editor stands in for its generated content.
  fn finish_text_control(mut self, mut control: TextControl) -> RenderNode {
    control.adjust_host_style(self.context.style_mut());

    let display = self.context.style.base_data.display;

    if display != Display::None {
      self.context.style_mut().base_data_mut().display = if display.is_inline_level() {
        Display::InlineBlock
      } else {
        Display::Block
      };
    }

    let editor = control.inner_editor(&self.context, &self.node);
    let mut render_node = RenderNode::new(
      self.context,
      NodeOrigin::Authored {
        source_order: self.source_order,
      },
      Some(self.node),
      Some(Box::from([editor])),
    );

    render_node.text_control = Some(TextControlBox::Host(control));
    render_node
  }

  /// The text a childless flex or grid item carries, wrapped as its own child.
  fn anonymous_text_child(context: &BoxStyle, node: &Node) -> Option<RenderNode> {
    if !context.style.base_data.display.should_blockify_children() {
      return None;
    }

    let text = node.inline_content().and_then(|content| match content {
      InlineContentKind::Text(text) => Some(text.into_owned()),
      InlineContentKind::Box => None,
    })?;

    Some(RenderNode::anonymous_text_item(context, text))
  }
}

thread_local! {
  /// The layout an anonymous block box takes in place of a computed style, shared by all of them
  /// in each direction.
  static BLOCK_STYLES: [Rc<LayoutStyle>; 2] = [Direction::Ltr, Direction::Rtl]
    .map(|direction| Rc::new(LayoutStyle { direction, ..LayoutStyle::default() }));
}
