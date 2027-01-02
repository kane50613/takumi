use std::{
  f32::consts::TAU,
  fs::{create_dir_all, write},
  sync::Arc,
};

use takumi::prelude::*;
use takumi_core::paint_tree::{
  DrawPart, Drawable, NodeKind, Paint, PaintDocument, PaintFilter, PaintNode, PaintStep, PaintTree,
  Role, Shape, Spread, TextRun, paint_tree,
};

use crate::test_utils::{CONTEXT, TEST_IMAGES, format_generated, render_node};

const CSS: &str = r#"
  .card {
    display: flex;
    flex-direction: column;
    width: 400px;
    padding: 20px;
    background: #F7F3EC linear-gradient(to right, red, blue);
    border: 4px solid #B3261E;
    border-radius: 12px;
    box-shadow: 0 4px 8px rgba(0, 0, 0, 0.25), inset 0 1px 0 white;
    outline: 2px dashed green;
    outline-offset: 3px;
    overflow: hidden;
    color: #14110F;
    font-family: Geist;
    font-size: 26px;
  }
  .big { font-size: 40px; font-weight: 700; color: rgb(179, 38, 30); text-decoration: underline; }
  .mark { display: inline; background-color: yellow; opacity: 0.5; }
  b { display: inline; font-weight: 700; color: rgb(0, 0, 255); }
  .pic { width: 120px; height: 80px; object-fit: cover; border-radius: 8px; }
  .glass { filter: blur(2px); clip-path: circle(40%); mix-blend-mode: multiply; }
  .collapsed { font-size: 0; }
  .sized { display: inline; font-size: 18px; }
  .fade { opacity: 0.5; }
  .padded-pic { width: 120px; height: 80px; padding: 10px; border: 2px solid black; }
  .stroked { -webkit-text-stroke: 2px red; }
  .stroke-first { paint-order: stroke; }
"#;

fn card() -> Node {
  Node::container([
    Node::text("4,2 %").with_class_name("big"),
    Node::container([
      Node::text("hello "),
      Node::container([Node::text("world")]).with_tag_name("b"),
      Node::text(" and "),
      Node::container([Node::text("marked")]).with_class_name("mark"),
    ])
    .with_class_name("p")
    .with_id("paragraph"),
    Node::image("assets/images/yeecord.png").with_class_name("pic"),
    Node::container([]).with_class_name("glass"),
  ])
  .with_class_name("card")
  .with_id("card")
}

fn paint(node: Node) -> PaintTree {
  paint_with(node, CSS)
}

fn build_with(node: Node, css: &str) -> PaintDocument {
  paint_with(node, css).document
}

fn paint_with(node: Node, css: &str) -> PaintTree {
  paint_tree(
    RenderOptions::builder()
      .viewport(Viewport::new((600, 400)))
      .node(node)
      .fonts(&CONTEXT)
      .images(TEST_IMAGES.clone())
      .stylesheet(StyleSheet::parse_loosy(css).into())
      .build(),
  )
  .unwrap()
}

fn build(node: Node) -> PaintDocument {
  paint(node).document
}

fn find<'d>(document: &'d PaintDocument, id: &str) -> &'d PaintNode {
  document
    .nodes
    .iter()
    .find(|node| {
      matches!(node.kind, NodeKind::Box { .. })
        && node
          .element
          .as_ref()
          .and_then(|element| element.id.as_deref())
          == Some(id)
    })
    .unwrap_or_else(|| panic!("no box with id {id}"))
}

/// The runs under `node`, in document order.
fn runs<'d>(document: &'d PaintDocument, node: &'d PaintNode) -> Vec<&'d TextRun> {
  let own = match &node.kind {
    NodeKind::Text { runs, .. } => runs.iter().collect(),
    _ => Vec::new(),
  };

  own
    .into_iter()
    .chain(
      node
        .children
        .iter()
        .flat_map(|&child| runs(document, &document.nodes[child])),
    )
    .collect()
}

fn has_class(node: &PaintNode, class: &str) -> bool {
  node.element.as_ref().is_some_and(|element| {
    element
      .class_name
      .as_deref()
      .is_some_and(|names| names.split_whitespace().any(|name| name == class))
  })
}

fn roles(node: &PaintNode) -> Vec<Role> {
  fn roles_of(drawables: &[Drawable]) -> Vec<Role> {
    drawables
      .iter()
      .flat_map(|drawable| match drawable {
        Drawable::Fill { role, .. }
        | Drawable::Stroke { role, .. }
        | Drawable::Shadow { role, .. }
        | Drawable::Glyphs { role, .. }
        | Drawable::Image { role, .. }
        | Drawable::Masked { role, .. } => vec![*role],
        Drawable::Group { drawables, .. } => roles_of(drawables),
      })
      .collect()
  }

  roles_of(&node.drawables)
}

#[test]
fn paint_order_stroke_records_the_text_stroke_before_the_fill() {
  let text_roles = |class_name: &str| -> Vec<Role> {
    let document = build(Node::container([Node::text("Ab")]).with_class_name(class_name));

    document
      .nodes
      .iter()
      .flat_map(roles)
      .filter(|role| matches!(role, Role::Text | Role::TextStroke))
      .collect()
  };

  assert_eq!(text_roles("stroked"), [Role::Text, Role::TextStroke]);
  assert_eq!(
    text_roles("stroked stroke-first"),
    [Role::TextStroke, Role::Text]
  );
}

#[test]
fn paint_tree_records_used_values() {
  let document = build(card());
  let json = serde_json::to_string_pretty(&document).unwrap();
  create_dir_all("tests/fixtures-generated").ok();
  let path = "tests/fixtures-generated/paint_tree_card.json";
  write(path, json).unwrap();
  format_generated(path);

  assert_eq!((document.width, document.height), (600.0, 400.0));

  let card = find(&document, "card");
  assert_eq!(card.width, 400.0);
  assert_eq!(
    roles(card),
    [
      Role::BoxShadow,
      Role::Background,
      Role::Background,
      Role::BoxShadow,
      Role::Border
    ]
  );
  assert!(matches!(
    &card.drawables[0],
    Drawable::Shadow { blur, offset, .. } if *blur == 4.0 && offset.y == 4.0
  ));
  assert!(matches!(
    &card.drawables[1],
    Drawable::Fill {
      paint: Paint::Color {
        color: [247, 243, 236, 255]
      },
      shape: Shape::RoundedRect { .. },
      ..
    }
  ));
  assert!(matches!(
    &card.drawables[2],
    Drawable::Fill { paint: Paint::Pattern { tile, .. }, .. }
      if matches!(tile.as_ref(), Paint::LinearGradient { stops, .. } if stops[0].color == [255, 0, 0, 255])
  ));

  let NodeKind::Box {
    outline,
    overflow_clip,
    ..
  } = &card.kind
  else {
    unreachable!()
  };
  assert!(outline.iter().all(|drawable| matches!(
    drawable,
    Drawable::Stroke { role: Role::Outline, stroke, .. } if stroke.dash.is_some()
  )));
  assert!(!outline.is_empty());
  assert!(matches!(
    overflow_clip,
    Some(Shape::RoundedRect { rect, .. }) if (rect.x, rect.y) == (4.0, 4.0)
  ));

  let runs = runs(&document, &document.nodes[0]);
  let texts: Vec<&str> = runs.iter().map(|run| run.text.as_str()).collect();
  assert_eq!(texts, ["4,2 %", "hello ", "world", " and ", "marked"]);
  assert_eq!(runs[0].font_size, 40.0);
  let world = runs[2];
  assert_eq!(document.fonts[world.font].weight, 700.0);
  assert_eq!(document.fonts[world.font].family.as_deref(), Some("Geist"));
  assert_eq!(
    world
      .element
      .as_ref()
      .and_then(|element| element.tag_name.as_deref()),
    Some("b")
  );
  assert_eq!(document.fonts[runs[1].font].weight, 400.0);

  let paragraph = find(&document, "paragraph");
  let text = paragraph
    .children
    .iter()
    .map(|&child| &document.nodes[child])
    .find(|node| matches!(node.kind, NodeKind::Text { .. }))
    .expect("paragraph text");
  let group = document
    .nodes
    .iter()
    .find(|node| has_class(node, "mark"))
    .expect("the span's group");
  assert_eq!(group.parent, Some(paragraph.id));
  assert!(matches!(
    &group.kind,
    NodeKind::Box { effects: Some(effects), .. } if effects.opacity == 0.5
  ));
  let [fragment, marked] = group.children[..] else {
    panic!("the group holds the span's fragment and its text");
  };
  let (fragment, marked) = (&document.nodes[fragment], &document.nodes[marked]);
  assert!(matches!(
    fragment.drawables.as_slice(),
    [Drawable::Fill {
      role: Role::InlineBackground,
      paint: Paint::Color {
        color: [255, 255, 0, 255]
      },
      ..
    }]
  ));
  assert!(
    matches!(&marked.kind, NodeKind::Text { runs, .. } if runs.len() == 1 && runs[0].text == "marked")
  );
  let steps = |node: usize| {
    document
      .steps
      .iter()
      .position(|step| match step {
        PaintStep::Draw { node: drawn, .. } => *drawn == node,
        _ => false,
      })
      .expect("a draw step")
  };
  let begin = document
    .steps
    .iter()
    .position(|step| *step == PaintStep::BeginGroup { node: group.id })
    .expect("the group begins");
  let end = document
    .steps
    .iter()
    .position(|step| *step == PaintStep::EndGroup { node: group.id })
    .expect("the group ends");
  assert!(steps(text.id) < begin);
  assert!((begin..end).contains(&steps(fragment.id)) && (begin..end).contains(&steps(marked.id)));
  assert!(!roles(text).contains(&Role::InlineBackground));
  assert!(text.drawables.iter().any(|drawable| matches!(
    drawable,
    Drawable::Glyphs {
      role: Role::Text,
      paint: Paint::Color {
        color: [0, 0, 255, 255]
      },
      ..
    }
  )));

  let image = document
    .nodes
    .iter()
    .find_map(|node| match &node.kind {
      NodeKind::Image { image } => Some((node, image)),
      _ => None,
    })
    .expect("image node");
  assert_eq!((image.0.width, image.0.height), (120.0, 80.0));
  assert_eq!(image.1.src, "assets/images/yeecord.png");
  assert!(matches!(
    &image.0.drawables[0],
    Drawable::Image { rect, .. } if rect.width >= 120.0 && rect.height >= 80.0
  ));

  let glass = document
    .nodes
    .iter()
    .filter(|node| has_class(node, "glass"))
    .find_map(|node| match &node.kind {
      NodeKind::Box {
        effects: Some(effects),
        ..
      } => Some(effects),
      _ => None,
    })
    .expect("glass effects");
  assert_eq!(glass.filters, [PaintFilter::Blur { radius: 2.0 }]);
  assert!(matches!(glass.clip, Some(Shape::Path { .. })));
  assert_eq!(glass.blend_mode, "multiply");

  let depth = document.steps.iter().try_fold(0_i32, |depth, step| {
    let depth = match step {
      PaintStep::BeginGroup { .. } | PaintStep::BeginClip { .. } => depth + 1,
      PaintStep::EndGroup { .. } | PaintStep::EndClip { .. } => depth - 1,
      PaintStep::Draw { .. } => depth,
    };
    (depth >= 0).then_some(depth)
  });
  assert_eq!(depth, Some(0));
}

#[test]
fn reordered_flex_items_link_in_document_order() {
  let document = build_with(
    Node::container([
      Node::container([Node::container([]).with_id("grandchild")]).with_id("first"),
      Node::container([]).with_id("second"),
    ])
    .with_id("row"),
    "#row {display:flex} #second {order:-1} #first, #second, #grandchild {display:block;width:20px;height:20px;background:blue}",
  );
  let row = find(&document, "row");
  let first = find(&document, "first");
  let second = find(&document, "second");
  let grandchild = find(&document, "grandchild");
  assert_eq!(row.children, [first.id, second.id]);
  assert_eq!(grandchild.parent, Some(first.id));
  assert_eq!(grandchild.element.as_ref().unwrap().path, [0, 0]);
  assert_eq!(second.element.as_ref().unwrap().path, [1]);
}

/// An image inside a line records its own element, not the box whose inline content holds it.
#[test]
fn an_inline_image_records_its_own_element() {
  let document = build(Node::container([
    Node::text("before "),
    Node::image("assets/images/yeecord.png")
      .with_id("pic")
      .with_class_name("pic"),
  ]));
  let image = find(&document, "pic");

  assert_eq!(
    image
      .element
      .as_ref()
      .map(|element| element.path.as_slice()),
    Some([1].as_slice())
  );
}

#[test]
fn padded_image_clips_to_its_whole_content_box() {
  let document = build(Node::container([
    Node::image("assets/images/yeecord.png").with_class_name("padded-pic")
  ]));
  let image = document
    .nodes
    .iter()
    .find(|node| matches!(node.kind, NodeKind::Image { .. }))
    .expect("image node");
  let Some(Drawable::Image {
    clip: Shape::Rect { rect },
    ..
  }) = image.drawables.first()
  else {
    panic!("the image clips to a rect: {:?}", image.drawables.first());
  };

  assert_eq!(
    (rect.x, rect.y, rect.width, rect.height),
    (0.0, 0.0, image.width, image.height)
  );
}

#[test]
fn stacking_context_root_keeps_inline_content() {
  let document = build(
    Node::container([Node::container([
      Node::text("hello "),
      Node::image("assets/images/yeecord.png").with_class_name("pic"),
    ])
    .with_class_name("p fade")
    .with_id("paragraph")])
    .with_class_name("card")
    .with_id("card"),
  );

  let paragraph = find(&document, "paragraph");
  assert!(matches!(
    &paragraph.kind,
    NodeKind::Box { effects: Some(effects), .. } if effects.opacity == 0.5
  ));
  let texts: Vec<&str> = runs(&document, paragraph)
    .iter()
    .map(|run| run.text.as_str())
    .collect();
  assert_eq!(texts, ["hello "]);
  assert!(
    document
      .nodes
      .iter()
      .any(|node| matches!(node.kind, NodeKind::Image { .. })),
    "inline image lost from the stacking-context root"
  );
}

#[test]
fn zero_font_size_container_keeps_sized_child_runs() {
  let document = build(
    Node::container([Node::container([
      Node::container([Node::text("visible")]).with_class_name("sized")
    ])
    .with_class_name("p collapsed")
    .with_id("paragraph")])
    .with_class_name("card")
    .with_id("card"),
  );

  let paragraph = find(&document, "paragraph");
  let runs = runs(&document, paragraph);
  assert_eq!(
    runs.iter().map(|run| run.text.as_str()).collect::<Vec<_>>(),
    ["visible"]
  );
  assert_eq!(runs[0].font_size, 18.0);
}

#[test]
fn runs_record_their_boxs_used_line_height() {
  let document = build_with(
    Node::container([
      Node::container([Node::text("number")]).with_class_name("number"),
      Node::container([Node::text("length")]).with_class_name("length"),
      Node::container([
        Node::text("outer "),
        Node::container([Node::text("inner")]).with_class_name("inner"),
      ])
      .with_class_name("number"),
    ])
    .with_id("root"),
    r#"
      #root { display: block; font-family: Geist; font-size: 64px; }
      .number, .length { display: block; }
      .number { line-height: 1.2; }
      .length { line-height: 30px; }
      .inner { display: inline; line-height: 2; }
    "#,
  );
  let path = "tests/fixtures-generated/paint_tree_line_height.json";
  write(path, serde_json::to_string_pretty(&document).unwrap()).unwrap();
  format_generated(path);

  let root = find(&document, "root");
  let line_height = |text: &str| {
    runs(&document, root)
      .into_iter()
      .find(|run| run.text == text)
      .unwrap_or_else(|| panic!("no run {text}"))
      .line_height
  };

  // 64px × 1.2, truncated to a layout unit.
  assert_eq!(line_height("number"), 76.796875);
  assert_eq!(line_height("length"), 30.0);
  assert_eq!(line_height("outer "), 76.796875);
  assert_eq!(line_height("inner"), 128.0);
}

#[test]
fn a_truncated_run_and_its_ellipsis_keep_their_boxs_used_line_height() {
  let document = build_with(
    Node::container([Node::text("a line too long to fit")]).with_id("clipped"),
    r#"
      #clipped {
        display: block;
        width: 200px;
        overflow: hidden;
        white-space: nowrap;
        text-overflow: ellipsis;
        font-family: Geist;
        font-size: 64px;
        line-height: 1.2;
      }
    "#,
  );
  let clipped = find(&document, "clipped");
  let runs = runs(&document, clipped);

  // The kept text, then the ellipsis.
  assert_eq!(
    runs.iter().map(|run| run.line_height).collect::<Vec<_>>(),
    [76.796875, 76.796875]
  );
}

/// The ellipsis is shaped with the line's style, so it takes the line box's line height, whatever it follows.
#[test]
fn an_ellipsis_takes_the_lines_line_height() {
  for content in [
    Node::container([]).with_class_name("block"),
    Node::container([Node::text("a line too long to fit")]).with_class_name("tall"),
  ] {
    let document = build_with(
      Node::container([content]).with_id("clipped"),
      r#"
        #clipped {
          display: block;
          width: 100px;
          overflow: hidden;
          white-space: nowrap;
          text-overflow: ellipsis;
          font-family: Geist;
          font-size: 64px;
          line-height: 1.2;
        }
        .block { display: inline-block; width: 150px; height: 20px; }
        .tall { display: inline; line-height: 2; }
      "#,
    );
    let clipped = find(&document, "clipped");
    let ellipsis = *runs(&document, clipped).last().expect("no ellipsis run");
    assert_eq!(ellipsis.line_height, 76.796875);
  }
}

#[test]
fn unpainted_root_still_leaves_a_root_box() {
  for class_name in ["card fade-out", "card flatten"] {
    let document = paint_tree(
      RenderOptions::builder()
        .viewport(Viewport::new((200, 100)))
        .node(Node::container([Node::text("hidden")]).with_class_name(class_name))
        .fonts(&CONTEXT)
        .stylesheet(
          StyleSheet::parse_loosy(
            ".fade-out { opacity: 0 } .flatten { transform: scale(0) } .card { width: 100px }",
          )
          .into(),
        )
        .build(),
    )
    .unwrap()
    .document;

    let root = &document.nodes[0];
    assert!(matches!(root.kind, NodeKind::Box { .. }), "{class_name}");
    assert_eq!(root.parent, None, "{class_name}");
    assert!(
      document
        .nodes
        .iter()
        .skip(1)
        .all(|node| node.parent.is_some())
    );
  }
}

#[test]
fn a_hairline_repeating_gradient_keeps_one_period_repeating() {
  let document = paint_tree(
    RenderOptions::builder()
      .viewport(Viewport::new((1000, 100)))
      .node(Node::container([]).with_class_name("stripes"))
      .fonts(&CONTEXT)
      .stylesheet(
        StyleSheet::parse_loosy(
          ".stripes { width: 1000px; height: 100px; background-image: repeating-linear-gradient(90deg, rgb(255, 0, 0) 0, rgb(0, 0, 255) 0.002px) }",
        )
        .into(),
      )
      .build())
  .unwrap()
  .document;

  let (start, end, stops, spread) = document
    .nodes
    .iter()
    .flat_map(|node| &node.drawables)
    .find_map(|drawable| match drawable {
      Drawable::Fill {
        paint: Paint::Pattern { tile, .. },
        ..
      } => match tile.as_ref() {
        Paint::LinearGradient {
          start,
          end,
          stops,
          spread,
        } => Some((*start, *end, stops.clone(), *spread)),
        _ => None,
      },
      _ => None,
    })
    .expect("the gradient layer");

  assert_eq!(spread, Spread::Repeat);
  assert!(
    ((end.x - start.x) - 0.002).abs() < 1e-4,
    "{start:?} {end:?}"
  );
  assert_eq!(stops.first().map(|stop| stop.color), Some([255, 0, 0, 255]));
  assert_eq!(stops.last().map(|stop| stop.color), Some([0, 0, 255, 255]));
}

#[test]
fn glyph_clusters_index_the_runs_text_in_utf16_units() {
  let document = build(Node::container([Node::text("café ok")]).with_id("cafe"));
  let run = runs(&document, find(&document, "cafe"))[0];
  let clusters: Vec<_> = run.glyphs.iter().map(|glyph| glyph.cluster).collect();

  assert_eq!(run.text, "café ok");
  assert_eq!(
    clusters,
    [0, 1, 2, 3, 4, 5, 6].map(Some),
    "é is two bytes but one UTF-16 unit, so o and k start at 5 and 6"
  );
}

#[test]
fn run_outlines_write_each_glyph() {
  let tree = paint(card());
  let (node, run, count) = tree
    .document
    .nodes
    .iter()
    .find_map(|node| match &node.kind {
      NodeKind::Text { runs, .. } => runs
        .iter()
        .position(|run| run.text == "world")
        .map(|run| (node.id, run, runs[run].glyphs.len())),
      _ => None,
    })
    .expect("a run reading world");
  let outlines = tree.run_outlines(node, run).expect("the run's outlines");

  assert_eq!(outlines.len(), count);
  assert!(outlines.iter().all(|outline| {
    outline
      .as_deref()
      .is_some_and(|outline| outline.starts_with('M'))
  }));
  assert_eq!(tree.run_outlines(node, usize::MAX), None);
}

#[test]
fn a_negative_calc_padding_clamps_to_zero() {
  for padding in ["0px", "-4px", "calc(0px - 4px)", "calc(2px - 4px)"] {
    let css = format!(
      ".a {{ width: 200px; padding-top: {padding} }} .p {{ display: block; height: 20px }}"
    );
    let document = build_with(
      Node::container([Node::container([]).with_class_name("p")])
        .with_class_name("a")
        .with_id("a"),
      &css,
    );

    assert_eq!(find(&document, "a").height, 20.0, "padding-top: {padding}");
  }
}

#[test]
fn a_negative_calc_padding_does_not_shift_an_inline_block() {
  let document = build_with(
    Node::container([Node::container([]).with_class_name("i").with_id("i")])
      .with_class_name("a")
      .with_id("a"),
    ".a { width: 200px; padding-left: calc(10px - 20px) } \
     .i { display: inline-block; width: 20px; height: 20px }",
  );

  assert_eq!(find(&document, "i").bounds.x, find(&document, "a").bounds.x);
}

#[test]
fn an_inline_span_with_a_background_and_border_gets_a_box_per_line() {
  let css = "p { width: 60px; font-size: 16px; margin: 0 } \
     img { width: 8px; height: 8px } \
     .s { background: #eaf0f9; border: 1px solid #7fa6d9; padding: 0 2px }";
  let document = |lead: Node, text: &str| {
    paint_tree(
      RenderOptions::builder()
        .viewport(Viewport::new((300, 300)))
        .node(
          Node::container([
            lead,
            Node::container([Node::text(text)]).with_class_name("s"),
          ])
          .with_tag_name("p"),
        )
        .fonts(&CONTEXT)
        .images(TEST_IMAGES.clone())
        .stylesheet(StyleSheet::parse_loosy(css).into())
        .build(),
    )
    .unwrap()
    .document
  };
  let is_span =
    |node: &&PaintNode| matches!(node.kind, NodeKind::Box { .. }) && has_class(node, "s");
  let one = document(Node::text("Hello "), "tag");
  let boxes: Vec<_> = one.nodes.iter().filter(is_span).collect();

  assert_eq!(boxes.len(), 1);
  assert_eq!(roles(boxes[0]), [Role::InlineBackground, Role::Border]);
  // The content box sits inside the 1px border and 2px inline padding.
  let NodeKind::Box { content_box, .. } = &boxes[0].kind else {
    unreachable!()
  };
  assert_eq!((content_box.x, content_box.y), (3.0, 1.0));
  assert_eq!(content_box.width, boxes[0].width - 6.0);
  assert!(content_box.width > 0.0 && content_box.height > 0.0);

  // A span that wraps has a box on each line it sits on.
  let wrapped = document(Node::text("Hello "), "tag tag tag tag");
  assert!(wrapped.nodes.iter().filter(is_span).count() > 1);

  // The span's box follows an inline image before it among the paragraph's children.
  let after_image = document(
    Node::image("assets/images/yeecord.png").with_class_name("pic"),
    "tag",
  );
  let paragraph = after_image
    .nodes
    .iter()
    .find(|node| {
      node
        .children
        .iter()
        .any(|&child| is_span(&&after_image.nodes[child]))
    })
    .expect("the span's parent");
  let position = |class: &str| {
    paragraph
      .children
      .iter()
      .position(|&child| has_class(&after_image.nodes[child], class))
      .expect(class)
  };
  assert!(position("pic") < position("s"));
}

#[test]
fn a_span_inside_another_records_its_fragment_and_group_inside_the_outer_ones() {
  let css = "p { font-size: 16px; margin: 0 } \
     .outer { background: #eaf0f9 } \
     .inner { background: #7fa6d9 } \
     .fade { opacity: 0.5 }";
  let document = |outer: &str, inner: &str| {
    build_with(
      Node::container([Node::container([
        Node::text("a "),
        Node::container([Node::text("b")]).with_class_name(inner),
      ])
      .with_class_name(outer)])
      .with_tag_name("p"),
      css,
    )
  };
  let node = |document: &'_ PaintDocument, class: &str, kind: fn(&NodeKind) -> bool| {
    document
      .nodes
      .iter()
      .find(|node| has_class(node, class) && kind(&node.kind))
      .map(|node| node.id)
      .expect(class)
  };
  let fragment = |kind: &NodeKind| matches!(kind, NodeKind::Box { effects: None, .. });
  let group = |kind: &NodeKind| {
    matches!(
      kind,
      NodeKind::Box {
        effects: Some(_),
        ..
      }
    )
  };

  let opaque = document("outer", "inner");
  let outer = node(&opaque, "outer", fragment);
  let inner = node(&opaque, "inner", fragment);
  assert_eq!(opaque.nodes[inner].parent, Some(outer));

  let faded = document("outer fade", "inner fade");
  let outer = node(&faded, "outer", group);
  let inner = node(&faded, "inner", group);
  assert_eq!(faded.nodes[inner].parent, Some(outer));
  assert_eq!(
    faded.nodes[node(&faded, "inner", fragment)].parent,
    Some(inner)
  );
}

#[test]
fn a_translucent_spans_outline_paints_inside_its_group() {
  let document = build_with(
    Node::container([
      Node::text("a "),
      Node::container([Node::text("b")]).with_class_name("fade"),
    ])
    .with_tag_name("p"),
    "p { font-size: 16px; margin: 0 } \
     .fade { opacity: 0.5; outline: 2px solid red }",
  );
  let group = document
    .nodes
    .iter()
    .find(|node| has_class(node, "fade"))
    .expect("the translucent span's group");
  let outlined = group
    .children
    .iter()
    .map(|&child| &document.nodes[child])
    .find(|node| matches!(&node.kind, NodeKind::Box { outline, .. } if !outline.is_empty()))
    .expect("the group's inline outlines");
  let position = |wanted: &PaintStep| {
    document
      .steps
      .iter()
      .position(|step| step == wanted)
      .expect("a step")
  };
  let drawn = position(&PaintStep::Draw {
    node: outlined.id,
    part: DrawPart::Outline,
  });

  assert!(position(&PaintStep::BeginGroup { node: group.id }) < drawn);
  assert!(drawn < position(&PaintStep::EndGroup { node: group.id }));
}

#[test]
fn an_inline_block_inside_a_translucent_span_paints_in_its_group() {
  let document = build_with(
    Node::container([
      Node::text("a "),
      Node::container([
        Node::text("b "),
        Node::container([]).with_class_name("chip"),
      ])
      .with_class_name("fade"),
    ])
    .with_tag_name("p"),
    "p { font-size: 16px; margin: 0 } \
     .fade { opacity: 0.5 } \
     .chip { display: inline-block; width: 20px; height: 10px; background: green }",
  );
  let group = document
    .nodes
    .iter()
    .find(|node| has_class(node, "fade"))
    .expect("the translucent span's group");
  let chip = document
    .nodes
    .iter()
    .find(|node| has_class(node, "chip"))
    .expect("the inline-block's box");
  let position = |wanted: &PaintStep| {
    document
      .steps
      .iter()
      .position(|step| step == wanted)
      .expect("a step")
  };
  let drawn = position(&PaintStep::Draw {
    node: chip.id,
    part: DrawPart::Drawables,
  });

  assert!(position(&PaintStep::BeginGroup { node: group.id }) < drawn);
  assert!(drawn < position(&PaintStep::EndGroup { node: group.id }));
}

#[test]
fn a_positioned_span_clips_none_of_its_overflow() {
  let document = build_with(
    Node::container([
      Node::text("a "),
      Node::container([Node::text("b")]).with_class_name("moved"),
    ])
    .with_tag_name("p"),
    "p { font-size: 16px; margin: 0 } \
     .moved { position: relative; top: 4px; overflow: hidden }",
  );
  let layer = document
    .nodes
    .iter()
    .find(|node| has_class(node, "moved"))
    .expect("the positioned span's layer");

  assert!(matches!(
    layer.kind,
    NodeKind::Box {
      overflow_clip: None,
      ..
    }
  ));
  assert!(!document.steps.iter().any(|step| matches!(
    step,
    PaintStep::BeginClip { node } if *node == layer.id
  )));
}

/// A table that collapses its borders paints none of its own, so its rounded background fills its
/// whole border box, as Blink's `BoxDecorationData` skips the bleed inset of a fragment that
/// `HasCollapsedBorders`.
#[test]
fn a_collapsed_table_background_fills_its_rounded_border_box() {
  let node = Node::from_html(
    r#"<table style="border-collapse:collapse;border:6px solid #000;border-radius:30px;background:#f00"><tr><td style="width:80px;height:60px;padding:0"></td></tr></table>"#,
    FromHtmlOptions::default(),
  )
  .expect("parse");
  let image = render_node(node, Viewport::new((120, 100)));
  let offset = (6 * image.width() as usize + 12) * 4;

  assert_eq!(image.as_raw()[offset..offset + 4], [255, 0, 0, 255]);
}

/// A shadow with no offset, blur, or spread hides entirely under its box, so it paints nothing, as
/// Blink's `ResolveShadowColor` skips one `ShadowIsFullyObscured`.
#[test]
fn a_fully_obscured_shadow_paints_nothing() {
  let document = build_with(
    Node::container([]).with_id("box"),
    "#box { width: 40px; height: 40px; border-radius: 8px; box-shadow: 0 0 red, inset 0 0 0 blue }",
  );

  assert!(!roles(find(&document, "box")).contains(&Role::BoxShadow));
}

#[test]
fn a_conic_gradient_from_a_huge_angle_spans_a_full_turn() {
  let node = Node::container([]).with_id("conic");
  let document = build_with(
    node,
    "#conic { width: 40px; height: 40px; background: conic-gradient(from 1e12deg, red, blue) }",
  );
  let conic = find(&document, "conic");
  let spans: Vec<f32> = conic
    .drawables
    .iter()
    .filter_map(|drawable| match drawable {
      Drawable::Fill { paint, .. } => Some(paint),
      _ => None,
    })
    .map(|paint| match paint {
      Paint::Pattern { tile, .. } => tile.as_ref(),
      paint => paint,
    })
    .filter_map(|paint| match paint {
      Paint::ConicGradient {
        start_angle,
        end_angle,
        ..
      } => Some(end_angle - start_angle),
      _ => None,
    })
    .collect();

  assert_eq!(spans.len(), 1);
  assert!((spans[0] - TAU).abs() < 1e-4, "{spans:?}");
}

/// An image glyph records as the image drawable an `<img>` with its `src` records, sized one em
/// tall at the text's font size.
#[test]
fn image_glyph_records_its_src_as_an_image() {
  let document = paint_tree(
    RenderOptions::builder()
      .viewport(Viewport::new((600, 400)))
      .node(Node::container([Node::text("a😀b")]).with_class_name("card"))
      .fonts(&CONTEXT)
      .images(TEST_IMAGES.clone())
      .grapheme_images(
        [(Arc::from("😀"), Arc::from("assets/images/yeecord.png"))]
          .into_iter()
          .collect(),
      )
      .stylesheet(StyleSheet::parse_loosy(CSS).into())
      .build(),
  )
  .unwrap()
  .document;
  let images: Vec<_> = document
    .nodes
    .iter()
    .flat_map(|node| &node.drawables)
    .filter_map(|drawable| match drawable {
      Drawable::Image {
        image, rect, role, ..
      } => Some((image.src.as_str(), rect.height, *role)),
      _ => None,
    })
    .collect();

  assert_eq!(images, [("assets/images/yeecord.png", 26.0, Role::Text)]);
}

#[test]
fn a_moved_span_keeps_its_dither_on_the_pixel_grid() {
  let draw = |angle: &str, (left, top): (u32, u32), (x, y): (u32, u32)| {
    let html = format!(
      r#"<div style="transform: translate({x}px, {y}px)"><div style="padding: {top}px 0 0 {left}px; font-size: 32px"><span style="background: linear-gradient({angle}, #101010, #131313); color: transparent">Dither</span></div></div>"#
    );
    let image = takumi::render(
      RenderOptions::builder()
        .viewport(Viewport::new((160, 60)))
        .node(Node::from_html(&html, FromHtmlOptions::default()).unwrap())
        .fonts(&CONTEXT)
        .dithering(DitheringAlgorithm::OrderedBayer)
        .build(),
    )
    .unwrap();

    image.as_raw().to_vec()
  };
  let shared = |image: &[u8]| {
    (12..32)
      .map(|y| image[(y * 160 + 10) * 4..(y * 160 + 70) * 4].to_vec())
      .collect::<Vec<_>>()
  };

  // A step along a gradient's lines of one colour leaves every shared pixel as it was.
  for (angle, step) in [("180deg", (3, 0)), ("90deg", (0, 3))] {
    let still = draw(angle, (0, 0), (0, 0));

    for moved in [draw(angle, step, (0, 0)), draw(angle, (0, 0), step)] {
      assert_ne!(still, moved, "{angle} moves");
      assert_eq!(shared(&still), shared(&moved), "{angle}");
    }
    assert!(
      shared(&still).iter().any(|row| row[..4] != row[4..8]),
      "{angle}"
    );
  }
}

#[test]
fn css_clip_rect_exports_in_paint_tree_and_clips_fixed_descendants() {
  let active_clips_for = |document: &PaintDocument, target_id: usize| -> Vec<usize> {
    let mut stack = Vec::new();
    for step in &document.steps {
      match step {
        PaintStep::BeginClip { node } => stack.push(*node),
        PaintStep::EndClip { node } => {
          let popped = stack.pop();
          assert_eq!(popped, Some(*node));
        }
        PaintStep::Draw { node, .. } if *node == target_id => return stack,
        _ => {}
      }
    }
    panic!("no draw step for node {target_id}");
  };

  // Zero-sized rect(0, 0, 0, 0) clips the box's own drawables to an empty rectangle.
  let document = build_with(
    Node::container([Node::container([]).with_id("hidden")]),
    "#hidden { position: absolute; width: 40px; height: 40px; background: red; clip: rect(0, 0, 0, 0); }",
  );
  let hidden = find(&document, "hidden");
  let clips = active_clips_for(&document, hidden.id);
  assert!(
    clips.iter().any(|&clip_id| {
      matches!(
        &document.nodes[clip_id].kind,
        NodeKind::Box {
          overflow_clip: Some(Shape::Rect { rect }),
          ..
        } if rect.x == 0.0 && rect.y == 0.0 && rect.width == 0.0 && rect.height == 0.0
      )
    }),
    "expected empty rect clip wrapping #hidden drawables, got clips={clips:?}"
  );

  // A position: fixed descendant escapes overflow: hidden but stays inside the CSS clip rect.
  let document = build_with(
    Node::container([Node::container([Node::container([]).with_id("fixed")]).with_id("parent")]),
    "
      #parent {
        position: absolute;
        left: 10px;
        top: 20px;
        width: 100px;
        height: 80px;
        overflow: hidden;
        clip: rect(4px, 60px, 50px, 2px);
      }
      #fixed {
        position: fixed;
        left: 0;
        top: 0;
        width: 100px;
        height: 100px;
        background: blue;
      }
    ",
  );
  let parent = find(&document, "parent");
  let fixed = find(&document, "fixed");
  let fixed_clips = active_clips_for(&document, fixed.id);
  assert!(
    !fixed_clips.contains(&parent.id),
    "fixed child should escape parent overflow clip"
  );
  assert!(
    fixed_clips.iter().any(|&clip_id| {
      let node = &document.nodes[clip_id];
      node.transform == [1.0, 0.0, 0.0, 1.0, 12.0, 24.0]
        && matches!(
          &node.kind,
          NodeKind::Box {
            overflow_clip: Some(Shape::Rect { rect }),
            ..
          } if rect.x == 0.0 && rect.y == 0.0 && rect.width == 58.0 && rect.height == 46.0
        )
    }),
    "fixed child should inherit translated 58x46 CSS clip rect, got {fixed_clips:?}"
  );
}
