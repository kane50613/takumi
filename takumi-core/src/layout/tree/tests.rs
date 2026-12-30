use std::{rc::Rc, str::FromStr, sync::Arc};

use super::{
  LayoutTree, NodeOrigin, RecentStyles, RenderNode,
  style_resolver::registered_custom_property_parent_style,
};
#[cfg(feature = "fragmentation")]
use crate::style::{
  Direction, PageName,
  rules::page_rule::{PageContext, PageKind},
};
use crate::{
  context::{BoxStyle, RenderResources},
  layout::{floats_utils::Float as LayoutFloat, node::Node},
  resources::font::Fonts,
  style::{
    ComputedStyle, Display, Float, Length, LineHeight, PropertyRule, PropertySyntax, SizingContext,
    Style, StyleDeclaration, StyleDeclarationBlock, StyleSheet,
  },
  viewport::Viewport,
};

fn parse_stylesheet(css: &str) -> StyleSheet {
  let result = StyleSheet::parse(css);
  assert!(result.is_ok(), "expected stylesheet to parse: {result:?}");
  result.unwrap_or_default()
}

/// A style every row repeats stays shared while the rows' other styles come and go.
#[test]
fn a_style_repeated_among_many_others_stays_shared() {
  let mut styles = RecentStyles::default();
  let first = styles.share(0);

  for row in 1..=40 {
    for other in 0..12 {
      styles.share(row * 100 + other);
    }

    assert!(Rc::ptr_eq(&first, &styles.share(0)), "row {row}");
  }
}

#[cfg(feature = "fragmentation")]
#[test]
fn a_page_context_inherits_the_first_root_element() {
  let page = |css: &str| {
    let stylesheet = Arc::new(parse_stylesheet(css));
    let context = BoxStyle::root(
      RenderResources::builder()
        .fonts(Fonts::default().snapshot())
        .stylesheet(Arc::clone(&stylesheet))
        .build(),
      SizingContext::builder()
        .viewport(Viewport::default())
        .build(),
    );
    let roots = Node::container([
      Node::text(" "),
      Node::container([Node::container([])]).with_class_name("root"),
      Node::container([]).with_class_name("later"),
    ]);
    let page = PageContext::from_initial_containing_block(&context, &roots);
    let margin = stylesheet
      .page_descriptors(
        Viewport::default(),
        PageKind::First,
        &PageName::default(),
        &page,
      )
      .margin
      .top;

    (
      page.direction(),
      page.sizing(Viewport::default()).font_size,
      margin,
    )
  };
  let rules = "@page { margin: var(--m, 1px) } .later { direction: rtl; --m: 9px }";

  assert_eq!(
    page(&format!(
      "{rules} .root {{ direction: rtl; font-size: 20px; --m: 3px }}"
    )),
    (Direction::Rtl, 20.0, Some(Length::Px(3.0)))
  );
  assert_eq!(
    page(&format!(
      "{rules} .root {{ display: none; direction: rtl; font-size: 20px }}"
    )),
    (Direction::Ltr, 16.0, Some(Length::Px(1.0)))
  );
  assert_eq!(
    page(".root { direction: rtl }").0,
    Direction::Ltr,
    "without an @page rule the root is not styled"
  );
}

/// Only a container unit reads a query container, so a tree whose lengths have none builds once.
#[test]
fn only_container_units_read_a_query_container() {
  let reads = |css: &str| {
    let context = BoxStyle::root(
      RenderResources::builder()
        .fonts(Fonts::default().snapshot())
        .stylesheet(Arc::new(parse_stylesheet(css)))
        .build(),
      SizingContext::builder()
        .viewport(Viewport::new((Some(800), Some(600))))
        .build(),
    );
    let root =
      Node::container([Node::container([]).with_class_name("box")]).with_class_name("container");

    RenderNode::from_node(&context, root).reads_query_container()
  };
  let container = ".container { container-type: inline-size; width: 400px }";

  assert!(!reads(&format!(
    "{container} .box {{ width: calc(100% - 10px) }}"
  )));
  assert!(reads(&format!(
    "{container} .box {{ width: calc(100% - 10cqw) }}"
  )));
  assert!(reads(&format!("{container} .box {{ width: 10cqw }}")));
  assert!(reads(&format!(
    "{container} .box {{ background-image: radial-gradient(10cqw 5cqw, red, blue) }}"
  )));
}

/// A container read belongs to the box whose length read it, not to its descendants.
#[test]
fn a_container_read_stays_on_the_box_that_reads() {
  let context = BoxStyle::root(RenderResources::builder().fonts(Fonts::default().snapshot()).stylesheet(Arc::new(parse_stylesheet(
      ".container { container-type: inline-size; width: 400px } .box { width: 10cqw; font-size: 5cqw }",
    ))).build(), SizingContext::builder()
        .viewport(Viewport::new((Some(800), Some(600))))
        .build());
  let root = Node::container([Node::container([Node::container([])]).with_class_name("box")])
    .with_class_name("container");
  let tree = RenderNode::from_node(&context, root);
  let reader = &tree.children.as_deref().expect("has the box")[0];
  let inside = &reader.children.as_deref().expect("has a child")[0];

  assert!(!tree.context.sizing.container_read.get());
  assert!(reader.context.sizing.container_read.get());
  assert!(!inside.context.sizing.container_read.get());
}

#[test]
fn render_node_drop_is_iterative() {
  let context = BoxStyle::root(
    RenderResources::builder()
      .fonts(Fonts::default().snapshot())
      .build(),
    SizingContext::builder()
      .viewport(Viewport::default())
      .build(),
  );
  let leaf = |children: Option<Box<[RenderNode]>>| {
    RenderNode::new(context.clone(), NodeOrigin::Anonymous, None, children)
  };

  let mut root = leaf(None);
  for _ in 0..500_000 {
    root = leaf(Some(Box::new([root])));
  }

  drop(root);
}

#[test]
fn anonymous_box_has_no_used_border_width() {
  let sizing = SizingContext::builder()
    .viewport(Viewport::default())
    .build();
  let parent = BoxStyle::root(
    RenderResources::builder()
      .fonts(Fonts::default().snapshot())
      .build(),
    sizing,
  );

  let anonymous = BoxStyle::for_anonymous(&parent);
  let style = &anonymous.style;
  let sizing = &anonymous.sizing;

  // `border-style` is `none`, so the initial `medium` width has a used value
  // of zero: an anonymous box reports no border it cannot render.
  assert_eq!(style.box_data.border_top_width.to_used_px(sizing), 0.0);
  assert_eq!(style.box_data.border_right_width.to_used_px(sizing), 0.0);
  assert_eq!(style.box_data.border_bottom_width.to_used_px(sizing), 0.0);
  assert_eq!(style.box_data.border_left_width.to_used_px(sizing), 0.0);
}

#[test]
fn a_flex_or_grid_item_keeps_its_computed_float_and_lays_out_without_it() {
  let stylesheet =
    parse_stylesheet(".flex { display: flex } .grid { display: grid } .float { float: left }");
  let context = BoxStyle::root(
    RenderResources::builder()
      .fonts(Fonts::default().snapshot())
      .stylesheet(Arc::new(stylesheet))
      .build(),
    SizingContext::builder()
      .viewport(Viewport::default())
      .build(),
  );

  for (parent, item_floats) in [("flex", false), ("grid", false), ("block", true)] {
    let tree = RenderNode::from_node(
      &context,
      Node::container([Node::container([]).with_class_name("float")]).with_class_name(parent),
    );
    let child = &tree.children.as_deref().expect("children")[0];
    let layout_float = child.layout_style.as_ref().expect("resolved item").float;

    assert_eq!(child.context.style.base_data.float, Float::Left, "{parent}");
    assert_eq!(layout_float != LayoutFloat::None, item_floats, "{parent}");
  }
}

#[test]
fn a_registered_length_inherits_as_the_px_its_parent_computes() {
  let stylesheet = parse_stylesheet(
    "@property --g { syntax: ' <length> '; inherits: true; initial-value: 0px }
     @property --h { syntax: '<length>'; inherits: true; initial-value: 3px }
     @property --w { syntax: '*'; inherits: true }
     .p { font-size: 20px; --g: .5em; --w: .5em }
     .c { font-size: 2em; margin-top: var(--g); margin-bottom: var(--h); margin-left: var(--w) }",
  );
  let context = BoxStyle::root(
    RenderResources::builder()
      .fonts(Fonts::default().snapshot())
      .stylesheet(Arc::new(stylesheet))
      .build(),
    SizingContext::builder()
      .viewport(Viewport::default())
      .build(),
  );
  let tree = RenderNode::from_node(
    &context,
    Node::container([Node::container([]).with_class_name("c")]).with_class_name("p"),
  );
  let child = &tree.children.as_deref().expect("children")[0];
  let margin = |length: Length| length.to_px(&child.context.sizing, 0.0);

  assert_eq!(
    child.context.style.custom_properties.get("--g"),
    Some("10px")
  );
  assert_eq!(
    margin(child.context.style.box_data.margin_top.clone()),
    10.0
  );
  assert_eq!(
    margin(child.context.style.box_data.margin_bottom.clone()),
    3.0
  );
  assert_eq!(
    margin(child.context.style.box_data.margin_left.clone()),
    20.0
  );
}

#[test]
fn lh_reads_the_elements_own_font_size_and_line_height() {
  let stylesheet = parse_stylesheet(
    ".p { font-size: 16px; line-height: 2 }
     .c { font-size: 20px; margin-top: 1lh }
     .u { line-height: 1.5 }
     .e { line-height: 150% }",
  );
  let context = BoxStyle::root(
    RenderResources::builder()
      .fonts(Fonts::default().snapshot())
      .stylesheet(Arc::new(stylesheet))
      .build(),
    SizingContext::builder()
      .viewport(Viewport::default())
      .build(),
  );
  let tree = RenderNode::from_node(
    &context,
    Node::container([
      Node::container([]).with_class_name("c u"),
      Node::container([]).with_class_name("c e"),
      Node::container([]).with_class_name("c"),
    ])
    .with_class_name("p"),
  );
  let margins = tree
    .children
    .as_deref()
    .expect("children")
    .iter()
    .map(|child| {
      child
        .context
        .style
        .box_data
        .margin_top
        .to_px(&child.context.sizing, 0.0)
    })
    .collect::<Vec<_>>();

  assert_eq!(margins, [30.0, 30.0, 40.0]);
}

#[test]
fn a_line_height_reads_lh_from_its_parent_once() {
  let stylesheet = parse_stylesheet(
    ".p { font-size: 16px; line-height: 2 }
     .c { font-size: 20px; line-height: calc(2lh - 2em) }",
  );
  let context = BoxStyle::root(
    RenderResources::builder()
      .fonts(Fonts::default().snapshot())
      .stylesheet(Arc::new(stylesheet))
      .build(),
    SizingContext::builder()
      .viewport(Viewport::default())
      .build(),
  );
  let tree = RenderNode::from_node(
    &context,
    Node::container([Node::container([]).with_class_name("c")]).with_class_name("p"),
  );
  let child = &tree.children.as_deref().expect("children")[0];

  assert_eq!(
    child.context.style.inherited_data.line_height,
    LineHeight::Length(Length::Px(24.0))
  );
  assert_eq!(child.context.sizing.line_height, 24.0);
}

#[test]
fn a_display_contents_element_gives_its_children_to_its_parent() {
  let stylesheet = parse_stylesheet(
    ".flex { display: flex } .contents { display: contents; color: red; float: left } \
     .abs { position: absolute }",
  );
  let context = BoxStyle::root(
    RenderResources::builder()
      .fonts(Fonts::default().snapshot())
      .stylesheet(Arc::new(stylesheet))
      .build(),
    SizingContext::builder()
      .viewport(Viewport::default())
      .build(),
  );
  let ids = |node: &RenderNode| -> Vec<String> {
    node
      .children
      .iter()
      .flatten()
      .filter_map(|child| child.node.as_ref()?.id().map(str::to_owned))
      .collect()
  };

  let nested = Node::container([Node::container([]).with_id("b")]).with_class_name("contents");
  let unboxed = Node::container([
    Node::container([]).with_id("a"),
    nested,
    Node::image("missing.png")
      .with_id("image")
      .with_class_name("contents"),
  ])
  .with_class_name("contents abs");
  let tree = RenderNode::from_node(
    &context,
    Node::container([unboxed, Node::container([]).with_id("c")]).with_class_name("flex"),
  );

  assert_eq!(ids(&tree), ["a", "b", "c"]);

  for item in tree.children.iter().flatten() {
    assert!(item.is_flex_or_grid_item);
    assert_eq!(item.context.style.base_data.display, Display::Block);
  }

  let colors: Vec<_> = tree
    .children
    .iter()
    .flatten()
    .map(|item| item.context.current_color)
    .collect();

  assert_eq!(colors[0], colors[1]);
  assert_ne!(colors[1], colors[2]);

  let root = RenderNode::from_node(
    &context,
    Node::container([Node::container([]).with_id("child")]).with_class_name("contents"),
  );

  assert_eq!(root.context.style.base_data.display, Display::Block);
  assert_eq!(ids(&root), ["child"]);

  let runs = RenderNode::from_node(
    &context,
    Node::container([
      Node::text("a"),
      Node::container([Node::text("b")]).with_class_name("contents"),
      Node::text("c").with_class_name("element"),
      Node::container([Node::text(" ")]).with_class_name("contents"),
      Node::text(" "),
    ])
    .with_class_name("flex"),
  );
  let items = runs.children.as_deref().expect("items");

  assert_eq!(items.len(), 2);
  assert_eq!(
    items[0].children.as_deref().map(<[RenderNode]>::len),
    Some(2)
  );
  assert!(matches!(items[0].origin, NodeOrigin::Anonymous));
}

#[test]
fn registered_custom_property_can_disable_inheritance() {
  let mut parent = ComputedStyle::default();
  parent
    .custom_properties
    .set("--box-size".to_owned(), "50px".to_owned());

  let stylesheet = StyleSheet::from(vec![PropertyRule {
    name: "--box-size".to_owned(),
    syntax: PropertySyntax::Universal,
    inherits: false,
    initial_value: Some("10px".to_owned()),
    media_queries: Vec::new(),
  }]);

  let adjusted_parent = registered_custom_property_parent_style(
    &parent,
    &stylesheet.active_registrations(Viewport::default()),
  );
  assert_eq!(
    adjusted_parent.custom_properties.get("--box-size"),
    Some("10px")
  );
}

/// An `@property` registration is what decides whether a name inherits, even
/// for the `--tw-*` names the utility engine also writes.
#[test]
fn a_registered_tw_property_reaches_the_child() {
  let parent = ComputedStyle::default();
  let stylesheet = StyleSheet::from(vec![PropertyRule {
    name: "--tw-gradient-from-position".to_owned(),
    syntax: "<length-percentage>".parse().unwrap(),
    inherits: false,
    initial_value: Some("0%".to_owned()),
    media_queries: Vec::new(),
  }]);

  let adjusted_parent = registered_custom_property_parent_style(
    &parent,
    &stylesheet.active_registrations(Viewport::default()),
  );
  let child = ComputedStyle::from_parent(&adjusted_parent);

  assert_eq!(
    child.custom_properties.get("--tw-gradient-from-position"),
    Some("0%")
  );
}

#[test]
fn registered_custom_property_preserves_parent_value_when_inheriting() {
  let mut parent = ComputedStyle::default();
  parent
    .custom_properties
    .set("--box-size".to_owned(), "50px".to_owned());

  let stylesheet = StyleSheet::from(vec![PropertyRule {
    name: "--box-size".to_owned(),
    syntax: PropertySyntax::Universal,
    inherits: true,
    initial_value: Some("10px".to_owned()),
    media_queries: Vec::new(),
  }]);

  let adjusted_parent = registered_custom_property_parent_style(
    &parent,
    &stylesheet.active_registrations(Viewport::default()),
  );
  assert_eq!(
    adjusted_parent.custom_properties.get("--box-size"),
    Some("50px")
  );
}

#[test]
fn registered_custom_property_uses_initial_value_when_missing_and_inheriting() {
  let parent = ComputedStyle::default();

  let stylesheet = StyleSheet::from(vec![PropertyRule {
    name: "--box-size".to_owned(),
    syntax: PropertySyntax::Universal,
    inherits: true,
    initial_value: Some("10px".to_owned()),
    media_queries: Vec::new(),
  }]);

  let adjusted_parent = registered_custom_property_parent_style(
    &parent,
    &stylesheet.active_registrations(Viewport::default()),
  );
  assert_eq!(
    adjusted_parent.custom_properties.get("--box-size"),
    Some("10px")
  );
}

#[test]
fn registered_custom_property_uses_last_inherited_initial_value_when_parent_is_missing() {
  let parent = ComputedStyle::default();

  let stylesheet = StyleSheet::from(vec![
    PropertyRule {
      name: "--box-size".to_owned(),
      syntax: PropertySyntax::Universal,
      inherits: true,
      initial_value: Some("10px".to_owned()),
      media_queries: Vec::new(),
    },
    PropertyRule {
      name: "--box-size".to_owned(),
      syntax: PropertySyntax::Universal,
      inherits: true,
      initial_value: Some("20px".to_owned()),
      media_queries: Vec::new(),
    },
  ]);

  let adjusted_parent = registered_custom_property_parent_style(
    &parent,
    &stylesheet.active_registrations(Viewport::default()),
  );
  assert_eq!(
    adjusted_parent.custom_properties.get("--box-size"),
    Some("20px")
  );
}

#[test]
fn registered_custom_property_later_inheriting_rule_restores_parent_value() {
  let mut parent = ComputedStyle::default();
  parent
    .custom_properties
    .set("--box-size".to_owned(), "50px".to_owned());

  let stylesheet = StyleSheet::from(vec![
    PropertyRule {
      name: "--box-size".to_owned(),
      syntax: PropertySyntax::Universal,
      inherits: false,
      initial_value: Some("10px".to_owned()),
      media_queries: Vec::new(),
    },
    PropertyRule {
      name: "--box-size".to_owned(),
      syntax: PropertySyntax::Universal,
      inherits: true,
      initial_value: Some("20px".to_owned()),
      media_queries: Vec::new(),
    },
  ]);

  let adjusted_parent = registered_custom_property_parent_style(
    &parent,
    &stylesheet.active_registrations(Viewport::default()),
  );
  assert_eq!(
    adjusted_parent.custom_properties.get("--box-size"),
    Some("50px")
  );
}

#[test]
fn registered_custom_property_later_inheriting_rule_clears_prior_synthesized_value_without_initial_value()
 {
  let parent = ComputedStyle::default();

  let stylesheet = StyleSheet::from(vec![
    PropertyRule {
      name: "--box-size".to_owned(),
      syntax: PropertySyntax::Universal,
      inherits: false,
      initial_value: Some("10px".to_owned()),
      media_queries: Vec::new(),
    },
    PropertyRule {
      name: "--box-size".to_owned(),
      syntax: PropertySyntax::Universal,
      inherits: true,
      initial_value: None,
      media_queries: Vec::new(),
    },
  ]);

  let adjusted_parent = registered_custom_property_parent_style(
    &parent,
    &stylesheet.active_registrations(Viewport::default()),
  );
  assert_eq!(adjusted_parent.custom_properties.get("--box-size"), None);
}

#[test]
fn a_value_its_syntax_does_not_take_is_invalid_at_computed_value_time() {
  let parent = ComputedStyle::default();
  let stylesheet = parse_stylesheet(
    r#"
      @property --box-size {
        syntax: "<length>";
        inherits: false;
        initial-value: 10px;
      }
    "#,
  );
  let adjusted_parent = registered_custom_property_parent_style(
    &parent,
    &stylesheet.active_registrations(Viewport::default()),
  );
  let style = Style::default().with(StyleDeclaration::CustomProperty(
    "--box-size".to_owned(),
    "red".to_owned(),
  ));

  let resolved = style.inherit(&adjusted_parent);

  assert_eq!(resolved.custom_properties.get("--box-size"), Some("10px"));
}

#[test]
fn registered_custom_property_still_accepts_supported_assignments() {
  let parent = ComputedStyle::default();
  let stylesheet = parse_stylesheet(
    r#"
      @property --fade-duration {
        syntax: "<time>";
        inherits: false;
        initial-value: 150ms;
      }
      @property --move {
        syntax: "<transform-function>";
        inherits: false;
        initial-value: translate(10px, 20px);
      }
      @property --bg {
        syntax: "<image>";
        inherits: false;
        initial-value: linear-gradient(red, blue);
      }
    "#,
  );
  let adjusted_parent = registered_custom_property_parent_style(
    &parent,
    &stylesheet.active_registrations(Viewport::default()),
  );
  let style = Style::default()
    .with(StyleDeclaration::CustomProperty(
      "--fade-duration".to_owned(),
      "2s".to_owned(),
    ))
    .with(StyleDeclaration::CustomProperty(
      "--move".to_owned(),
      "rotate(45deg)".to_owned(),
    ))
    .with(StyleDeclaration::CustomProperty(
      "--bg".to_owned(),
      "url(hero.png)".to_owned(),
    ));

  let resolved = style.inherit(&adjusted_parent);
  assert_eq!(
    resolved.custom_properties.get("--fade-duration"),
    Some("2s")
  );
  assert_eq!(
    resolved.custom_properties.get("--move"),
    Some("rotate(45deg)")
  );
  assert_eq!(
    resolved.custom_properties.get("--bg"),
    Some("url(\"hero.png\")")
  );
}

#[test]
fn registered_custom_property_initial_value_applies_through_var_resolution() {
  let parent = ComputedStyle::default();
  let stylesheet = parse_stylesheet(
    r#"
      @property --box-size {
        syntax: "<length>";
        inherits: false;
        initial-value: 10px;
      }
    "#,
  );
  let adjusted_parent = registered_custom_property_parent_style(
    &parent,
    &stylesheet.active_registrations(Viewport::default()),
  );
  let declarations = StyleDeclarationBlock::from_str("width: var(--box-size)");
  assert!(
    declarations.is_ok(),
    "width declaration using registered custom property should parse: {declarations:?}"
  );
  let Ok(declarations) = declarations else {
    return;
  };

  let mut style = Style::default();
  style.append_block(declarations);

  let resolved = style.inherit(&adjusted_parent);
  assert_eq!(resolved.box_data.width, Length::Px(10.0).into());
}

/// `:dir()` matches HTML's directionality: the `dir` of the nearest element that sets one, and
/// left to right where none does.
#[test]
fn dir_pseudo_class_matches_the_nearest_dir_attribute() {
  use std::sync::Arc;

  use crate::{
    context::{BoxStyle, RenderResources},
    layout::{node::Node, tree::RenderNode},
    resources::font::Fonts,
    style::{Direction, SizingContext},
  };

  let stylesheet = StyleSheet::parse(
    r#"
      :dir(ltr) { width: 10px; }
      :dir(rtl) { width: 20px; }
      :dir(sideways) { height: 5px; }
    "#,
  )
  .expect("stylesheet parses");
  let fonts = Fonts::default();
  let context = BoxStyle::root(
    RenderResources::builder()
      .fonts(fonts.snapshot())
      .stylesheet(Arc::new(stylesheet))
      .build(),
    SizingContext::builder()
      .viewport(Viewport::default())
      .build(),
  );
  let tree = RenderNode::from_node(
    &context,
    Node::container([
      Node::container([Node::text("inherits")]).with_dir(Direction::Rtl),
      Node::container([Node::container([Node::text("deeper")])]).with_dir(Direction::Rtl),
    ]),
  );
  let children = tree.children.as_deref().expect("block children");
  let grandchild = &children[1].children.as_deref().expect("block children")[0];

  assert_eq!(tree.context.style.box_data.width, Length::Px(10.0).into());
  assert_eq!(
    children[0].context.style.box_data.width,
    Length::Px(20.0).into()
  );
  assert_eq!(
    grandchild.context.style.box_data.width,
    Length::Px(20.0).into()
  );
  assert_eq!(tree.context.style.box_data.height, Length::Auto.into());
}

#[test]
fn lang_pseudo_class_matches_the_nearest_ancestor_or_self_lang_attribute() {
  use std::sync::Arc;

  use crate::{
    context::BoxStyle,
    layout::{node::Node, tree::RenderNode},
    resources::font::Fonts,
    style::{Lang, SizingContext},
  };

  let stylesheet = StyleSheet::parse(
    r#"
      :lang(zh-Hant) { width: 10px; }
      :lang(ja) { width: 20px; }
    "#,
  )
  .expect("stylesheet parses");

  let fonts = Fonts::default();
  let context = BoxStyle::root(
    RenderResources::builder()
      .fonts(fonts.snapshot())
      .stylesheet(Arc::new(stylesheet))
      .build(),
    SizingContext::builder()
      .viewport(Viewport::default())
      .build(),
  );

  let tree = RenderNode::from_node(
    &context,
    Node::container([
      // No `lang` of its own — `:lang(zh-Hant)` must walk up to the root to match.
      Node::container([Node::text("inherits")]),
      Node::container([Node::text("overrides")]).with_lang(Lang::parse("ja").unwrap()),
    ])
    .with_lang(Lang::parse("zh-Hant").unwrap()),
  );

  assert_eq!(tree.context.style.box_data.width, Length::Px(10.0).into());

  let children = tree.children.as_deref().expect("block children");
  assert_eq!(
    children[0].context.style.box_data.width,
    Length::Px(10.0).into()
  );
  assert_eq!(
    children[1].context.style.box_data.width,
    Length::Px(20.0).into()
  );
}

/// Blink's `Element::ComputeInheritedLanguage` reaches the document's language past the root.
#[test]
fn lang_pseudo_class_matches_the_document_language_without_a_lang_attribute() {
  use std::sync::Arc;

  use crate::{
    context::BoxStyle,
    layout::{node::Node, tree::RenderNode},
    resources::font::Fonts,
    style::{ComputedStyle, Lang, SizingContext},
  };

  let stylesheet = StyleSheet::parse(":lang(fr) { width: 10px; }").expect("stylesheet parses");
  let fonts = Fonts::default();
  let context = BoxStyle::root(
    RenderResources::builder()
      .fonts(fonts.snapshot())
      .stylesheet(Arc::new(stylesheet))
      .build(),
    SizingContext::builder()
      .viewport(Viewport::default())
      .build(),
  )
  .with_style(ComputedStyle::root(Lang::parse("fr").ok(), None));

  let tree = RenderNode::from_node(
    &context,
    Node::container([
      Node::container([Node::text("inherits")]),
      Node::container([Node::text("overrides")]).with_lang(Lang::parse("en").unwrap()),
    ]),
  );
  let children = tree.children.as_deref().expect("block children");

  assert_eq!(tree.context.style.box_data.width, Length::Px(10.0).into());
  assert_eq!(
    children[0].context.style.box_data.width,
    Length::Px(10.0).into()
  );
  assert_eq!(
    children[1].context.style.box_data.width,
    Length::Auto.into()
  );
}

#[test]
fn rem_follows_the_document_root_only_when_the_tree_is_a_document() {
  use std::sync::Arc;

  use crate::{
    context::BoxStyle,
    layout::{node::Node, tree::RenderNode},
    resources::font::Fonts,
    style::{SizingContext, StyleSheet},
    viewport::Viewport,
  };

  fn child_width(root: Node) -> f32 {
    let stylesheet = StyleSheet::parse("#root { font-size: 32px } #child { width: 1rem }")
      .expect("stylesheet parses");
    let fonts = Fonts::default();
    let context = BoxStyle::root(
      RenderResources::builder()
        .fonts(fonts.snapshot())
        .stylesheet(Arc::new(stylesheet))
        .build(),
      SizingContext::builder()
        .viewport(Viewport::default())
        .build(),
    );

    let tree = RenderNode::from_node(&context, root);
    let children = tree.children.as_deref().expect("children");

    let child = &children[0];

    child
      .context
      .style
      .box_data
      .width
      .as_length()
      .expect("length width")
      .to_px(&child.context.sizing, 0.0)
  }

  let content = Node::container([Node::container([]).with_id("child")]).with_id("root");
  assert_eq!(child_width(content), 16.0);

  let document = Node::container([Node::container([]).with_id("child")])
    .with_id("root")
    .with_tag_name("html");
  assert_eq!(child_width(document), 32.0);
}

#[test]
fn boxes_under_parents_with_equal_inherited_values_share_a_style() {
  use std::{rc::Rc, sync::Arc};

  use crate::layout::node::Node;

  let stylesheet = StyleSheet::parse(
    ".a { width: 10px } .b { width: 20px } .cell { height: 5px } .inherits { width: inherit }",
  )
  .expect("stylesheet parses");
  let context = BoxStyle::root(
    RenderResources::builder()
      .fonts(Fonts::default().snapshot())
      .stylesheet(Arc::new(stylesheet))
      .build(),
    SizingContext::builder()
      .viewport(Viewport::default())
      .build(),
  );
  let row = |class: &str| {
    Node::container([
      Node::container([]).with_class_name("cell"),
      Node::container([]).with_class_name("inherits"),
    ])
    .with_class_name(class)
  };
  let tree = RenderNode::from_node(&context, Node::container([row("a"), row("b")]));
  let rows = tree.children.as_deref().expect("rows");
  let first = rows[0].children.as_deref().expect("cells");
  let second = rows[1].children.as_deref().expect("cells");

  assert!(Rc::ptr_eq(
    &first[0].context.resolved,
    &second[0].context.resolved
  ));
  assert_eq!(
    first[1].context.style.box_data.width,
    Length::Px(10.0).into()
  );
  assert_eq!(
    second[1].context.style.box_data.width,
    Length::Px(20.0).into()
  );
}

/// The alternative text of each box of the first child's `::before`, its content `content`.
fn alternative_texts(content: &str) -> Vec<Option<Rc<str>>> {
  let stylesheet = parse_stylesheet(&format!(
    "div {{ counter-reset: n 4 }} p::before {{ counter-increment: n; content: {content} }}"
  ));
  let context = BoxStyle::root(
    RenderResources::builder()
      .fonts(Fonts::default().snapshot())
      .stylesheet(Arc::new(stylesheet))
      .build(),
    SizingContext::builder()
      .viewport(Viewport::default())
      .build(),
  );
  let paragraph = Node::container([])
    .with_tag_name("p")
    .with_attributes([("data-label".into(), "Item".into())].into());
  let tree = RenderNode::from_node(&context, Node::container([paragraph]).with_tag_name("div"));
  let paragraphs = tree.children.as_deref().expect("paragraph");
  let pseudos = paragraphs[0].children.as_deref().expect("::before");

  pseudos[0]
    .children
    .iter()
    .flatten()
    .map(|child| child.alternative_text.clone())
    .collect()
}

#[test]
fn boxes_share_one_alternative_text() {
  assert_eq!(alternative_texts(r#""x""#), [None]);
  assert_eq!(alternative_texts(r#""x" / """#), [Some("".into())]);
  assert_eq!(
    alternative_texts(r#"url(a.png) "x" / attr(data-label) " " counter(n) counters(n, ".")"#),
    [Some("Item 55".into()), Some("Item 55".into())]
  );

  let shared = alternative_texts(r#"url(a.png) "x" / "y""#);

  assert!(matches!(shared.as_slice(), [Some(a), Some(b)] if Rc::ptr_eq(a, b)));
}

#[test]
fn inline_table_styles_survive_attachment_and_subtree_layout() {
  let context = BoxStyle::root(
    RenderResources::builder()
      .fonts(Fonts::default().snapshot())
      .stylesheet(Arc::new(parse_stylesheet(
        ".t {display:inline-table; border-collapse:collapse; padding:8px}
       .c {display:table-cell; width:40px; border:4px solid}",
      )))
      .build(),
    SizingContext::builder()
      .viewport(Viewport::default())
      .build(),
  );
  let root = RenderNode::from_node(
    &context,
    Node::container([
      Node::container([Node::container([]).with_class_name("c")]).with_class_name("t")
    ]),
  );
  let table = &root.children.as_deref().expect("inline children")[0];
  let mut tree = LayoutTree::from_render_node(&root);
  let table_id = tree.atomic_inline_node(table);
  let cell = tree.table_structure(table_id).expect("table").sections[0].rows[0].cells[0].node;
  let style = tree.layout_style(cell);
  assert!(style.size.width.is_auto());
  assert_eq!(style.border.left, 2.0);
  let subtree = LayoutTree::from_render_node(table);
  let local = subtree
    .table_structure(table.id_of(table))
    .expect("table")
    .sections[0]
    .rows[0]
    .cells[0]
    .node;
  assert!(std::ptr::eq(style, subtree.layout_style(local)));
}
