use std::str::FromStr;

use takumi::{prelude::*, unstable::base::style::ComputedStyle};

use crate::test_utils::{
  block, create_test_viewport, measure_with_css, measure_with_stylesheets, render_node,
};

/// A block carrying the `style` object a JS caller would send, so the value
/// takes the deserializing path rather than the typed builder.
fn styled_block(class: &str, style: serde_json::Value) -> Node {
  Node::container([])
    .with_class_name(class)
    .with_style(serde_json::from_value(style).expect("style should deserialize"))
}

#[test]
fn important_wins_over_higher_specificity_normal() {
  let root = Node::container([block("box")]);
  let result = measure_with_css(
    root,
    r#"
      .box { width: 100px !important; }
      div.box { width: 200px; }
    "#,
  );
  assert_eq!(result.children[0].width, 100.0);
}

#[test]
fn important_shorthand_wins_over_higher_specificity_normal() {
  let root = Node::container([block("box")]);
  let result = measure_with_css(
    root,
    r#"
      .box { box-sizing: content-box; width: 100px; border: 10px solid red !important; }
      div.box { border: none; }
    "#,
  );
  assert_eq!(result.children[0].width, 120.0);
}

#[test]
fn empty_rule_blocks_do_not_disturb_the_cascade() {
  let root = Node::container([block("box")]);
  let result = measure_with_css(
    root,
    r#"
      .box {}
      .box { width: 120px; }
      div.box {}
    "#,
  );
  assert_eq!(result.children[0].width, 120.0);
}

#[test]
fn descendant_selector_matches_after_sibling_subtrees() {
  let plain = block_of([block("probe")]);
  let outer = block_of([block("probe")]).with_class_name("outer");
  let trailing = block_of([block("probe")]);
  let root = Node::container([plain, outer, trailing]);
  let result = measure_with_css(root, r#".outer .probe { width: 150px; }"#);

  let default_width = result.children[0].children[0].width;
  assert_ne!(default_width, 150.0);
  assert_eq!(result.children[1].children[0].width, 150.0);
  assert_eq!(result.children[2].children[0].width, default_width);
}

/// A `display: none` subtree is skipped without styling, and rules still reach the nodes after it.
#[test]
fn rules_match_the_nodes_after_a_hidden_subtree() {
  let hidden = Node::container([block("probe"), block_of([block("probe"), Node::text("x")])])
    .with_style(Style::default().with(StyleDeclaration::display(Display::None)));
  let root = Node::container([hidden, block("after")]);
  let result = measure_with_css(root, ".probe { width: 10px } .after { width: 150px }");

  assert_eq!(result.children.len(), 1);
  assert_eq!(result.children[0].width, 150.0);
}

/// A block container of `children`.
fn block_of(children: impl Into<Vec<Node>>) -> Node {
  Node::container(children)
    .with_style(Style::default().with(StyleDeclaration::display(Display::Block)))
}

fn tw_block(class: &str, values: &str) -> Node {
  Node::container([])
    .with_class_name(class)
    .with_tw(tw(values))
}

fn tw(values: &str) -> TailwindValues {
  TailwindValues::from_str(values).expect("tailwind values should parse")
}

#[test]
fn tw_sits_below_author_rules() {
  let root = Node::container([tw_block("box", "block w-64")]);
  let result = measure_with_css(root, r#".box { width: 100px; }"#);

  assert_eq!(result.children[0].width, 100.0);
}

#[test]
fn revert_rule_keeps_the_first_utility_distinct_from_the_first_sheet_rule() {
  let root = Node::container([tw_block("box", "w-10")]);
  let result = measure_with_css(
    root,
    ".box { display: block; width: 80px; width: revert-rule !important }",
  );

  assert_eq!(result.children[0].width, 40.0);
}

/// Unlayered important rules sort below every layer in the reversed important
/// order, so `tw` beats them.
#[test]
fn important_tw_beats_unlayered_author_rules() {
  let root = Node::container([
    tw_block("box", "block w-64!"),
    tw_block("shout", "block w-64!"),
  ]);
  let result = measure_with_css(
    root,
    r#"
      .box { width: 100px; }
      .shout { width: 100px !important; }
    "#,
  );

  assert_eq!(result.children[0].width, 256.0);
  assert_eq!(result.children[1].width, 256.0);
}

#[test]
fn tw_reads_theme_tokens_from_the_stylesheet() {
  let root = Node::container([
    tw_block("box", "block w-gutter"),
    tw_block("box", "block w-64"),
  ]);
  let result = measure_with_css(
    root,
    r#":root { --spacing-gutter: 10rem; --spacing: 0.5rem; }"#,
  );

  assert_eq!(result.children[0].width, 160.0);
  assert_eq!(result.children[1].width, 512.0);
}

/// `tw` is the last declared layer, so preflight wrapped in `@layer base`
/// resets defaults without beating utilities.
#[test]
fn tw_beats_named_layer_rules() {
  let root = Node::container([tw_block("box", "block w-64")]);
  let result = measure_with_css(
    root,
    r#"@layer base { *, ::after, ::before { box-sizing: border-box; margin: 0; padding: 0; border: 0 solid; } * { width: 50px; } }"#,
  );

  assert_eq!(result.children[0].width, 256.0);
}

/// A named layer's important half also outranks `tw`, which is declared last.
#[test]
fn important_layered_rules_beat_important_tw() {
  let result = measure_with_css(
    Node::container([tw_block("box", "block w-64!")]),
    "@layer base { .box { width: 120px !important; } }",
  );

  assert_eq!(result.children[0].width, 120.0);
}

fn tagged(tag: &str, preset: Style) -> Node {
  Node::container([block("probe")])
    .with_tag_name(tag)
    .with_preset(preset.with(StyleDeclaration::display(Display::Block)))
}

#[test]
fn preflight_clears_preset_padding() {
  let preset = Style::default().with(StyleDeclaration::padding_top(Length::Px(30.0)));

  let without = measure_with_css(Node::container([tagged("h1", preset.clone())]), "");
  assert_eq!(without.children[0].height, 30.0);

  let with_preflight = measure_with_css(
    Node::container([tagged("h1", preset)]),
    r#"@import "tailwindcss";"#,
  );
  assert_eq!(with_preflight.children[0].height, 0.0);
}

/// Preflight resets `font-size` on headings only, so a preset that sizes any
/// other element still reaches the cascade.
#[test]
fn preflight_keeps_preset_font_size_outside_headings() {
  let preset = Style::default().with(StyleDeclaration::font_size(FontSize::Length(Length::Px(
    8.0,
  ))));
  let css = r#"@import "tailwindcss"; .probe { width: 2em; }"#;

  let paragraph = measure_with_css(Node::container([tagged("p", preset.clone())]), css);
  assert_eq!(paragraph.children[0].children[0].width, 16.0);

  let heading = measure_with_css(Node::container([tagged("h1", preset)]), css);
  assert_eq!(heading.children[0].children[0].width, 32.0);
}

/// Preflight resets heading fonts to `inherit`, not to the initial size.
#[test]
fn preflight_inherits_the_parent_font_size_on_headings() {
  let preset = Style::default().with(StyleDeclaration::font_size(FontSize::Length(Length::Px(
    8.0,
  ))));
  let heading = measure_with_css(
    Node::container([tagged("h1", preset)]),
    r#"@import "tailwindcss"; :root { font-size: 20px; } .probe { width: 2em; }"#,
  );

  assert_eq!(heading.children[0].children[0].width, 40.0);
}

/// css-cascade-5 sorts element-attached styles before cascade layers, so an
/// important inline declaration outranks an important rule in any layer.
#[test]
fn important_inline_wins_over_important_rules() {
  let style = serde_json::json!({ "display": "block", "width": "55px !important" });
  let unlayered = measure_with_css(
    Node::container([styled_block("box", style.clone())]),
    ".box { width: 100px !important; }",
  );
  let layered = measure_with_css(
    Node::container([styled_block("box", style)]),
    "@layer a { .box { width: 100px !important; } }",
  );

  assert_eq!(unlayered.children[0].width, 55.0);
  assert_eq!(layered.children[0].width, 55.0);
}

#[test]
fn default_is_a_named_cascade_layer() {
  let measured = measure_with_css(
    Node::container([block("box"), block("nested")]),
    r#"
      @layer reset, default;
      @layer default { .box { width: 40px; } }
      @layer reset { .box { width: 20px; } }
      @layer theme.default { .nested { width: 30px; } }
    "#,
  );

  assert_eq!(measured.children[0].width, 40.0);
  assert_eq!(measured.children[1].width, 30.0);
}

/// An HTML `style` attribute reaches the cascade through `parse_loosy`, and a
/// `var()` value defers rather than parsing, so the marker has to survive the
/// scan that spots the function.
#[test]
fn important_wins_from_a_deferred_inline_value() {
  let styled = Node::container([])
    .with_class_name("box")
    .with_style(Style::from(StyleDeclarationBlock::parse_loosy(
      "display: block; width: var(--w) !important",
    )));
  let result = measure_with_css(
    Node::container([styled]),
    ":root { --w: 55px; } .box { width: 100px !important; }",
  );

  assert_eq!(result.children[0].width, 55.0);
}

/// Important author declarations outrank animations, which outrank normal ones.
#[test]
fn important_inline_wins_over_an_animation() {
  let css = r#"
    @keyframes grow { from { width: 300px; } to { width: 300px; } }
    .box { animation: grow 10s; }
  "#;
  let normal = measure_with_css(
    Node::container([styled_block(
      "box",
      serde_json::json!({ "display": "block", "width": "55px" }),
    )]),
    css,
  );
  let important = measure_with_css(
    Node::container([styled_block(
      "box",
      serde_json::json!({ "display": "block", "width": "55px !important" }),
    )]),
    css,
  );

  assert_eq!(normal.children[0].width, 300.0);
  assert_eq!(important.children[0].width, 55.0);
}

/// Preflight's `[hidden]` rule is important, so it survives a `tw` utility
/// that is important too.
#[test]
fn preflight_hides_the_hidden_attribute() {
  let hidden = Node::container([])
    .with_attributes([("hidden".into(), "".into())].into_iter().collect())
    .with_tw(tw("block w-64!"));
  let result = measure_with_css(Node::container([hidden]), r#"@import "tailwindcss";"#);

  assert!(result.children.is_empty());
}

/// `until-found` is the one `hidden` value Preflight leaves visible.
#[test]
fn preflight_keeps_hidden_until_found_visible() {
  let node = Node::container([])
    .with_attributes(
      [("hidden".into(), "until-found".into())]
        .into_iter()
        .collect(),
    )
    .with_tw(tw("block w-64!"));
  let result = measure_with_css(Node::container([node]), r#"@import "tailwindcss";"#);

  assert_eq!(result.children[0].width, 256.0);
}

/// `!important` on a custom property marks the declaration rather than ending
/// up inside the value, so `var()` substitutes a usable one.
#[test]
fn important_custom_property_keeps_its_value() {
  let result = measure_with_css(
    Node::container([block("box")]),
    ".box { --w: 50px !important; width: var(--w); }",
  );
  assert_eq!(result.children[0].width, 50.0);
}

/// An important custom property outranks a normal one of higher specificity,
/// and loses to an important one of higher specificity.
#[test]
fn important_custom_property_takes_part_in_the_cascade() {
  let beats_specificity = measure_with_css(
    Node::container([block("box extra")]),
    r#"
      .box { --w: 50px !important; }
      .box.extra { --w: 100px; }
      .box { width: var(--w); }
    "#,
  );
  assert_eq!(beats_specificity.children[0].width, 50.0);

  let loses_to_specificity = measure_with_css(
    Node::container([block("box extra")]),
    r#"
      .box { --w: 150px !important; }
      .box.extra { --w: 75px !important; }
      .box { width: var(--w); }
    "#,
  );
  assert_eq!(loses_to_specificity.children[0].width, 75.0);
}

/// Important declarations reverse layer order, so a layered one outranks an
/// unlayered one and an earlier layer outranks a later one.
#[test]
fn important_custom_property_reverses_layer_order() {
  let result = measure_with_css(
    Node::container([block("box")]),
    r#"
      @layer base { .box { --w: 70px !important; } }
      .box { --w: 140px !important; }
      .box { width: var(--w); }
    "#,
  );
  assert_eq!(result.children[0].width, 70.0);
}

/// A custom property keeps its value verbatim, so a `!` that does not start a
/// trailing `!important` stays in the value and the declaration survives.
#[test]
fn a_bang_inside_a_custom_value_is_not_an_importance_marker() {
  for css in [
    ".box { --w: 50px !x; width: var(--w, 90px); }",
    ".box { --w: 50px ! 60px; width: var(--w, 90px); }",
  ] {
    let result = measure_with_css(Node::container([block("box")]), css);

    // The name is defined, so the fallback never applies and the substituted
    // value is not a width.
    assert_ne!(result.children[0].width, 90.0, "case: {css}");
  }
}

/// #1645: a `--tw-*` name an `@property` rule registers keeps the rule's
/// initial value, instead of being dropped as unregistered utility state.
#[test]
fn a_registered_tw_property_keeps_its_initial_value() {
  let root = Node::container([block("box")]);
  let result = measure_with_css(
    root,
    r#"
      @property --tw-box-width {
        syntax: "<length>";
        inherits: false;
        initial-value: 120px;
      }
      .box { width: var(--tw-box-width); }
    "#,
  );
  assert_eq!(result.children[0].width, 120.0);
}

/// The same registration read by the element the stylesheet declares it for,
/// rather than by a descendant.
#[test]
fn a_registered_property_reaches_the_root_element() {
  let result = measure_with_css(
    block("box"),
    r#"
      @property --box-width {
        syntax: "<length>";
        inherits: false;
        initial-value: 140px;
      }
      .box { width: var(--box-width); }
    "#,
  );
  assert_eq!(result.width, 140.0);
}

/// A `--tw-*` name the utility engine never wrote is the author's own variable,
/// so it inherits like any unregistered custom property.
#[test]
fn an_author_tw_named_variable_still_inherits() {
  let root = Node::container([block("box")]);
  let result = measure_with_css(
    root,
    r#"
      :root { --tw-box-width: 160px; }
      .box { width: var(--tw-box-width); }
    "#,
  );
  assert_eq!(result.children[0].width, 160.0);
}

/// `@apply` writes the same utility state through a stylesheet rule, so it has
/// to stop at its element the way the `tw` attribute's does. An inherited stop
/// list is not a length, so the width declaration would fall over.
#[test]
fn applied_gradient_state_stops_at_its_element() {
  let root = Node::container([block("child")]).with_class_name("hero");
  let result = measure_with_css(
    root,
    r#"
      .hero { @apply bg-linear-to-r from-red-500 to-blue-500; }
      .child { width: var(--tw-gradient-stops, 90px); }
    "#,
  );
  assert_eq!(result.children[0].width, 90.0);
}

/// Element state belongs to the element that set it, not to its subtree, so a
/// descendant's own variable of the same name inherits normally.
#[test]
fn element_state_does_not_claim_the_whole_subtree() {
  let inner = Node::container([block("leaf")])
    .with_class_name("mid")
    .with_style(Style::default().with(StyleDeclaration::display(Display::Block)));
  let root = Node::container([inner])
    .with_class_name("hero")
    .with_tw(tw("translate-x-4"));
  let result = measure_with_css(
    root,
    r#"
      .mid { --tw-translate-x: 70px; }
      .leaf { width: var(--tw-translate-x, 10px); }
    "#,
  );
  assert_eq!(result.children[0].children[0].width, 70.0);
}

/// An important utility takes the block through the importance split, which the
/// element state has to survive.
#[test]
fn important_utility_state_stops_at_its_element() {
  let root = Node::container([block("leaf")])
    .with_class_name("hero")
    .with_tw(tw("!translate-x-4"));
  let result = measure_with_css(root, ".leaf { width: var(--tw-translate-x, 80px); }");

  assert_eq!(result.children[0].width, 80.0);
}

/// The same importance split on the `@apply` path.
#[test]
fn important_applied_state_stops_at_its_element() {
  let root = Node::container([block("leaf")]).with_class_name("hero");
  let result = measure_with_css(
    root,
    r#"
      .hero { @apply !translate-x-4; }
      .leaf { width: var(--tw-translate-x, 80px); }
    "#,
  );
  assert_eq!(result.children[0].width, 80.0);
}

/// A registration is keyed by name, so an author value that outranks the
/// utility on the same element stops there too, as it would in a browser
/// holding Tailwind's own `@property` rule.
#[test]
fn an_author_value_over_utility_state_stops_at_its_element() {
  let root = Node::container([block("leaf")])
    .with_class_name("hero")
    .with_tw(tw("translate-x-4"));
  let result = measure_with_css(
    root,
    r#"
      .hero { --tw-translate-x: 55px; }
      .leaf { width: var(--tw-translate-x, 80px); }
    "#,
  );
  assert_eq!(result.children[0].width, 80.0);
}

/// An inline `--tw-` name is the author's, so it inherits.
#[test]
fn an_inline_tw_named_variable_still_inherits() {
  let hero = Node::container([block("leaf")]).with_style(
    serde_json::from_value(serde_json::json!({
      "display": "block",
      "--tw-translate-x": "65px"
    }))
    .expect("style should deserialize"),
  );
  let result = measure_with_css(hero, ".leaf { width: var(--tw-translate-x, 80px); }");

  assert_eq!(result.children[0].width, 65.0);
}

/// The plainest shape: state a `tw` attribute writes stops at its element.
#[test]
fn utility_state_stops_at_its_element() {
  let root = Node::container([block("leaf")])
    .with_class_name("hero")
    .with_tw(tw("translate-x-4"));
  let result = measure_with_css(root, ".leaf { width: var(--tw-translate-x, 80px); }");

  assert_eq!(result.children[0].width, 80.0);
}

#[test]
fn structural_pseudo_classes_skip_text_nodes() {
  let root = Node::container([
    Node::text(" "),
    block("probe"),
    Node::text(" "),
    block("probe"),
    Node::text(" "),
  ]);
  let result = measure_with_css(
    root,
    r#"
      .probe:first-child { width: 100px; }
      .probe:last-child { width: 200px; }
    "#,
  );
  let widths: Vec<f32> = result.children.iter().map(|child| child.width).collect();

  assert!(widths.contains(&100.0), "{widths:?}");
  assert!(widths.contains(&200.0), "{widths:?}");
}

#[test]
fn all_resets_what_earlier_rules_set() {
  let root = Node::container([block("box reset")]);
  let result = measure_with_css(
    root,
    r#"
      .box { width: 100px; }
      .reset { all: initial; }
    "#,
  );

  assert_eq!(result.children[0].width, result.width);
}

#[test]
fn all_unset_in_a_where_rule_yields_to_every_other_rule() {
  let root = Node::container([block("box")]);
  let result = measure_with_css(
    root,
    r#"
      .box { width: 100px; }
      :where(*) { all: unset; }
    "#,
  );

  assert_eq!(result.children[0].width, 100.0);
}

#[test]
fn a_var_that_substitutes_to_nothing_drops_the_earlier_value() {
  let root = Node::container([block("box")]);
  let result = measure_with_css(
    root,
    r#"
      .box { width: 100px; width: var(--missing); }
    "#,
  );

  assert_eq!(result.children[0].width, result.width);
}

/// Boxes that match the same rules share a resolved style only when their `tw` classes and the
/// variants their place admits agree.
#[test]
fn tw_boxes_share_styles_only_when_their_classes_agree() {
  let root = block_of([
    tw_block("row", "block w-[10px] last:w-[40px]"),
    tw_block("row", "block w-[20px]"),
    tw_block("row", "block w-[10px] last:w-[40px]"),
    tw_block("row", "block w-[10px] last:w-[40px]"),
  ]);
  let widths: Vec<f32> = measure_with_css(root, "")
    .children
    .iter()
    .map(|child| child.width)
    .collect();

  assert_eq!(widths, [10.0, 20.0, 10.0, 40.0]);
}

/// A registered value computes once, so an `<integer>` a math function computes to `3e+06`, which
/// the syntax would not parse again, keeps its value beside a `var()` reference.
#[test]
fn a_computed_integer_survives_a_var_reference_beside_it() {
  let result = measure_with_css(
    block("box"),
    r#"
      @property --a { syntax: "<integer>"; inherits: false; initial-value: 7; }
      .box { --a: calc(3000000); --c: var(--a); width: calc(var(--a) * 1px / 100000); }
    "#,
  );

  assert_eq!(result.width, 30.0);
}

/// A CSS-wide keyword on a custom property resolves in the cascade instead of becoming its value:
/// `inherit` takes the parent's, `initial` the registered initial value or none, and `unset`
/// either one as the property inherits.
#[test]
fn css_wide_keywords_resolve_on_custom_properties() {
  let registered = "@property --w { syntax: '<length>'; inherits: false; initial-value: 10px; }";

  for (css, width) in [
    (".box { --w: inherit; width: var(--w); }".to_owned(), 50.0),
    (
      ".box { --w: initial; width: var(--w, 70px); }".to_owned(),
      70.0,
    ),
    (".box { --w: unset; width: var(--w); }".to_owned(), 50.0),
    (
      format!("{registered} .box {{ --w: inherit; width: var(--w); }}"),
      50.0,
    ),
    (
      format!("{registered} .box {{ --w: unset; width: var(--w); }}"),
      10.0,
    ),
  ] {
    let root = Node::container([block("box")]).with_class_name("outer");
    let result = measure_with_css(root, &format!(".outer {{ --w: 50px; }} {css}"));

    assert_eq!(result.children[0].width, width, "{css}");
  }
}

/// A `filter: url(#id)` names an element of the same document, which HTML has none of, so it
/// paints as no filter does.
#[test]
fn a_filter_url_to_a_fragment_leaves_an_html_element_unfiltered() {
  use crate::test_utils::render_node;

  let page = |filter: &str| {
    Node::from_html(
      &format!(
        r#"<div style="width:40px;height:40px;background-color:rgb(10,120,200);{filter}"></div>"#
      ),
      FromHtmlOptions::default(),
    )
    .expect("parses")
  };
  let viewport = Viewport::new((60, 60));
  let plain = render_node(page(""), viewport);
  let filtered = render_node(page("filter:url(#missing)"), viewport);

  assert_eq!(plain.as_raw(), filtered.as_raw());
}

/// A registered custom property animates as its syntax types it, and `var()` reads the animated
/// value; an unregistered one switches half way, as Chromium animates them.
#[test]
fn an_animated_custom_property_interpolates_when_registered() {
  let width_at = |registered: bool, delay_ms: u32, from: &str, to: &str| {
    let registration = if registered {
      "@property --w { syntax: '<length>'; inherits: false; initial-value: 0px }
       @property --n { syntax: '<number>'; inherits: false; initial-value: 0 }"
    } else {
      ""
    };
    let css = format!(
      "{registration}
       @keyframes grow {{ from {{ --w: {from}; --n: {from} }} to {{ --w: {to}; --n: {to} }} }}
       .box {{ font-size: 10px; animation: grow 1000ms linear -{delay_ms}ms; width: var(--w); height: calc(var(--n) * 1px) }}"
    );
    let measured = measure_with_css(
      Node::container([styled_block(
        "box",
        serde_json::json!({ "display": "block" }),
      )]),
      &css,
    );

    (measured.children[0].width, measured.children[0].height)
  };

  assert_eq!(width_at(true, 250, "100px", "300px").0, 150.0);
  assert_eq!(width_at(true, 750, "100px", "300px").0, 250.0);
  assert_eq!(width_at(true, 500, "1em", "3em").0, 20.0);
  assert_eq!(width_at(true, 250, "100", "300").1, 150.0);
  assert_eq!(width_at(false, 250, "100px", "300px").0, 100.0);
  assert_eq!(width_at(false, 750, "100px", "300px").0, 300.0);
}

/// What a registered custom property gives `width`, set in the stylesheet `css` on `.box`.
fn registered_width(css: &str) -> f32 {
  measure_with_css(
    Node::container([styled_block(
      "box",
      serde_json::json!({ "display": "block" }),
    )]),
    css,
  )
  .children[0]
    .width
}

/// The cascade around a registered custom property, as Chromium cascades it.
#[test]
fn a_registered_custom_property_cascades_as_chromium_does() {
  let size = "@property --size { syntax: '<length>'; inherits: false; initial-value: 10px }";
  let count = "@property --n { syntax: '<integer>'; inherits: false; initial-value: 0 }";

  // A reference reads the value the syntax leaves.
  assert_eq!(
    registered_width(&format!(
      "{size} .box {{ --size: red; --alias: var(--size); width: var(--alias) }}"
    )),
    10.0
  );
  // The element itself reads the computed integer.
  assert_eq!(
    registered_width(&format!(
      "{count} .box {{ --n: calc(2.6); width: calc(var(--n) * 1px) }}"
    )),
    3.0
  );
  // An important declaration outranks an animation.
  assert_eq!(
    registered_width(&format!(
      "{size} @keyframes grow {{ to {{ --size: 300px }} }}
       .box {{ --size: 40px !important; width: var(--size); animation: grow 1000ms linear -500ms }}"
    )),
    40.0
  );
  // A keyframe's `var()` resolves before it interpolates.
  assert_eq!(
    registered_width(&format!(
      "{size} @keyframes grow {{ from {{ --size: var(--start) }} to {{ --size: var(--end) }} }}
       .box {{ --start: 100px; --end: 300px; width: var(--size); animation: grow 1000ms linear -250ms }}"
    )),
    150.0
  );
  // A keyframe that leaves the property out does not split its interpolation.
  assert_eq!(
    registered_width(&format!(
      "{size} @keyframes grow {{ from {{ --size: 0px }} 50% {{ opacity: 0.5 }} to {{ --size: 100px }} }}
       .box {{ width: var(--size); animation: grow 1000ms linear -250ms }}"
    )),
    25.0
  );
  // An unregistered property with no value before switches to the keyframe's half way.
  assert_eq!(
    registered_width(
      "@keyframes grow { to { --w: 100px } }
       .box { width: var(--w, 5px); animation: grow 1000ms linear -750ms }"
    ),
    100.0
  );
}

/// An animation property that reads an animated custom property keeps its value from before the
/// animation, as Chromium keeps it: `g` runs over the declared 1s, not the 2s `a` animates `--d` to.
#[test]
fn an_animated_custom_property_leaves_the_animation_properties_alone() {
  let measured = measure_with_css(
    Node::container([styled_block(
      "box",
      serde_json::json!({ "display": "block", "height": "1px" }),
    )]),
    "@keyframes g { from { width: 0px } to { width: 400px } }
     @keyframes a { from { --d: 2s } to { --d: 2s } }
     .box { --d: 1s; animation-name: g, a; animation-duration: var(--d), 1s;
       animation-timing-function: linear; animation-delay: -500ms }",
  );

  assert_eq!(measured.children[0].width, 200.0);

  // The taint reaches an alias of the animated property, and survives an important replay.
  for duration in [
    "--duration: var(--d); animation-duration: var(--duration), 1s",
    "animation-duration: var(--d), 1s !important",
  ] {
    let measured = measure_with_css(
      Node::container([styled_block(
        "box",
        serde_json::json!({ "display": "block", "height": "1px" }),
      )]),
      &format!(
        "@keyframes g {{ from {{ width: 0px }} to {{ width: 400px }} }}
         @keyframes a {{ from {{ --d: 2s }} to {{ --d: 2s }} }}
         .box {{ --d: 1s; animation-name: g, a; {duration};
           animation-timing-function: linear; animation-delay: -500ms }}"
      ),
    );

    assert_eq!(measured.children[0].width, 200.0, "{duration}");
  }
}

/// On the document root, `rem` reads the root's own font size, so a registered `rem` length that
/// `font-size` reads makes a cycle, as Chromium breaks it.
#[test]
fn the_root_font_size_breaks_a_cycle_with_a_registered_rem_length() {
  let root = |declarations: &str| {
    let html = Node::from_html("<html></html>", FromHtmlOptions::default()).expect("parses");
    let measured = measure_with_css(
      html,
      &format!(
        "@property --x {{ syntax: '<length>'; inherits: false; initial-value: 0px }}
         html {{ display: block; height: 1em; {declarations} }}"
      ),
    );

    (measured.width, measured.height)
  };

  assert_eq!(
    root("--x: 2rem; font-size: var(--x); width: var(--x)"),
    (0.0, 16.0)
  );
  assert_eq!(
    root("--x: 2rem; font-size: 20px; width: var(--x)"),
    (40.0, 20.0)
  );
}

/// A registered length in a font-relative unit that `font-size` reads makes a cycle, which leaves
/// the property at its initial value and `font-size` inherited, as Chromium breaks it.
#[test]
fn font_size_breaks_a_cycle_with_a_font_relative_registered_length() {
  let size = |declarations: &str| {
    let css = format!(
      "@property --x {{ syntax: '<length>'; inherits: false; initial-value: 0px }}
       .p {{ font-size: 10px }}
       .box {{ --x: 2em; width: var(--x); height: 1em; {declarations} }}"
    );
    let measured = measure_with_css(
      Node::container([styled_block(
        "box",
        serde_json::json!({ "display": "block" }),
      )])
      .with_class_name("p"),
      &css,
    );

    (measured.children[0].width, measured.children[0].height)
  };

  assert_eq!(size("font-size: var(--x)"), (0.0, 10.0));
  assert_eq!(size("font-size: calc(var(--x) + 1px)"), (0.0, 10.0));
  assert_eq!(size("font-size: 30px"), (60.0, 30.0));
  assert_eq!(size("font-size: var(--x) !important"), (0.0, 10.0));
  assert_eq!(size("font-size: var(--x); font-size: 30px"), (60.0, 30.0));
  assert_eq!(size("font-size: 30px; font-size: var(--x)"), (0.0, 10.0));
  assert_eq!(
    size("--alias: var(--x); font-size: var(--alias)"),
    (0.0, 10.0)
  );
  assert_eq!(
    size("--alias: var(--x); font-size: var(--x); width: var(--alias)"),
    (0.0, 10.0)
  );
  assert_eq!(size("font-size: var(--prefix--x, 25px)"), (50.0, 25.0));
}

/// A font-relative unit inside a math function makes the same cycle as a bare one.
#[test]
fn font_size_breaks_a_cycle_with_a_font_relative_unit_inside_calc() {
  let measured = measure_with_css(
    Node::container([styled_block(
      "box",
      serde_json::json!({ "display": "block" }),
    )])
    .with_class_name("p"),
    "@property --x { syntax: '<length>'; inherits: false; initial-value: 0px }
     .p { font-size: 10px }
     .box { --x: calc(2em + 1px); font-size: var(--x); width: var(--x); height: 1em }",
  );

  assert_eq!(
    (measured.children[0].width, measured.children[0].height),
    (0.0, 10.0)
  );
}

/// `light-dark()` follows the used color scheme, which the viewport's preference picks among the
/// schemes `color-scheme` lists.
#[test]
fn light_dark_follows_the_preferred_scheme_color_scheme_lists() {
  use crate::test_utils::render_node;

  let first_pixel = |color_scheme: &str, preferred: ColorScheme| {
    let page = Node::from_html(
      &format!(
        r#"<div style="width:4px;height:4px;color-scheme:{color_scheme};background-color:light-dark(rgb(255,0,0),rgb(0,0,255))"></div>"#
      ),
      FromHtmlOptions::default(),
    )
    .expect("parses");
    let image = render_node(page, Viewport::new((4, 4)).with_color_scheme(preferred));

    image.as_raw()[..4].to_vec()
  };
  let (red, blue) = (vec![255, 0, 0, 255], vec![0, 0, 255, 255]);

  for (color_scheme, preferred, expected) in [
    ("light dark", ColorScheme::Dark, &blue),
    ("light dark", ColorScheme::Light, &red),
    ("dark", ColorScheme::Light, &blue),
    ("light", ColorScheme::Dark, &red),
    ("normal", ColorScheme::Dark, &red),
  ] {
    assert_eq!(
      &first_pixel(color_scheme, preferred),
      expected,
      "color-scheme: {color_scheme} preferring {preferred:?}"
    );
  }
}

/// A `color-mix()` of `currentColor` in `color` mixes the parent's colour once, and descendants
/// inherit the mixed colour, as Blink's `Color::ApplyValue` resolves it.
#[test]
fn color_mix_of_current_color_in_color_mixes_the_parent_colour() {
  use crate::test_utils::render_node;

  let page = Node::from_html(
    r#"<div style="color:rgb(0,0,255)"><div style="color:color-mix(in srgb,currentColor,rgb(255,0,0))"><div style="width:4px;height:4px;background-color:currentColor"></div></div></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let image = render_node(page, Viewport::new((4, 4)));

  assert_eq!(image.as_raw()[..4], [128, 0, 128, 255]);
}

/// The first pixel of a 4px block with `class` under `css`, rendered at time 0.
fn first_pixel_with_css(class: &str, css: &str) -> Vec<u8> {
  let image = takumi::render(
    RenderOptions::builder()
      .viewport(Viewport::new((4, 4)))
      .node(styled_block(
        class,
        serde_json::json!({ "width": "4px", "height": "4px" }),
      ))
      .stylesheet(StyleSheet::parse_loosy(css).into())
      .fonts(&crate::test_utils::CONTEXT)
      .build(),
  )
  .unwrap();

  image.as_raw()[..4].to_vec()
}

/// `color-scheme` cascades its declarations, its animation, and its `!important` declarations
/// before the colours that read it, as Blink's `ApplyHighPriority` applies it, so every
/// `light-dark()` resolves in the scheme that wins.
#[test]
fn light_dark_resolves_in_the_color_scheme_that_wins_the_cascade() {
  const KEYFRAMES: &str = "
    @keyframes to-dark { from, to { color-scheme: dark } }
    @keyframes to-light { from, to { color-scheme: light } }
    @keyframes fill { from, to { background-color: light-dark(rgb(255,0,0), rgb(0,0,255)) } }
    .static { background-color: light-dark(rgb(255,0,0), rgb(0,0,255)) }";
  let (red, blue) = (vec![255, 0, 0, 255], vec![0, 0, 255, 255]);

  for (rule, expected) in [
    (".a { animation: to-dark 1s paused }", &blue),
    (".a { animation: fill 1s paused, to-dark 1s paused }", &blue),
    (".a { animation: to-dark 1s paused, fill 1s paused }", &blue),
    (
      ".a { color-scheme: light !important; animation: to-dark 1s paused }",
      &red,
    ),
    (
      ".a { color-scheme: light !important; animation: to-dark 1s paused, fill 1s paused }",
      &red,
    ),
    (
      ".a { color-scheme: dark; animation: to-light 1s paused, fill 1s paused }",
      &red,
    ),
    (
      ".a { color-scheme: light; animation: fill 1s paused, to-dark 1s paused }",
      &blue,
    ),
  ] {
    let class = if rule.contains("fill 1s") {
      "a"
    } else {
      "a static"
    };

    assert_eq!(
      &first_pixel_with_css(class, &format!("{KEYFRAMES} {rule}")),
      expected,
      "{rule}"
    );
  }
}

/// A keyframed custom property resolves its `light-dark()` in the scheme an animation of
/// `color-scheme` gives.
#[test]
fn animated_custom_property_resolves_light_dark_in_the_animated_color_scheme() {
  let css = "
    @property --ink { syntax: '<color>'; inherits: false; initial-value: black }
    @keyframes ink { from, to { color-scheme: dark; --ink: light-dark(rgb(255,0,0), rgb(0,0,255)) } }
    .a { background-color: var(--ink); animation: ink 1s paused }
    .b { color-scheme: light !important; background-color: var(--ink); animation: ink 1s paused }
    @keyframes theme { from, to { --scheme: dark; --ink: light-dark(rgb(255,0,0), rgb(0,0,255)) } }
    @keyframes scheme { from, to { color-scheme: var(--scheme) } }
    .c { --scheme: light; color-scheme: light; background-color: var(--ink); animation: theme 1s paused, scheme 1s paused }";

  assert_eq!(first_pixel_with_css("a", css), [0, 0, 255, 255]);
  assert_eq!(first_pixel_with_css("b", css), [255, 0, 0, 255]);
  // The scheme a keyframe reads through another animated property decides `--ink` too.
  assert_eq!(first_pixel_with_css("c", css), [0, 0, 255, 255]);
}

/// A keyframed registered `em` reads the font size the cascade ends with, after a `font-size` reads
/// another keyframed custom property through `var()`.
#[test]
fn animated_registered_em_reads_the_cascaded_font_size() {
  assert_eq!(
    box_size(
      "@property --w { syntax: '<length>'; inherits: false; initial-value: 0px }
       @keyframes k { from, to { --size: 20px; --w: 5em } }
       .box { font-size: var(--size, 16px); width: var(--w); animation: k 1s paused }"
    )
    .0,
    100.0
  );
}

/// The width and height `.box` measures to under `css`.
fn box_size(css: &str) -> (f32, f32) {
  let measured = measure_with_css(Node::container([block("box")]), css);

  (measured.children[0].width, measured.children[0].height)
}

/// `color` and the font longhands are high priority, so they apply before the other longhands and
/// against the parent, as Blink's `ApplyHighPriority` applies them, animated or not.
#[test]
fn animations_read_the_font_and_colour_the_high_priority_longhands_give() {
  // An animated element's `em` font size reads its parent's font size.
  assert_eq!(
    box_size(
      "@keyframes fade { from { opacity: 0 } to { opacity: 1 } }
       .box { font-size: 2em; height: 1em; animation: fade 1s }"
    )
    .1,
    32.0
  );
  // An animated font size interpolates an `em` against the parent's font size.
  assert_eq!(
    box_size(
      "@keyframes f { from { font-size: 1em } to { font-size: 40px } }
       .box { font-size: 30px; height: 1em; animation: f 1000ms linear -500ms }"
    )
    .1,
    28.0
  );
  // Another animation reads the animated font size.
  assert_eq!(
    box_size(
      "@keyframes f { from, to { font-size: 20px } }
       @keyframes w { from { width: 10em } to { width: 100px } }
       .box { animation: w 1000ms linear -500ms, f 1s }"
    )
    .0,
    150.0
  );
  // Another animation reads the animated colour as `currentColor`.
  assert_eq!(
    first_pixel_with_css(
      "a",
      "@keyframes c { from, to { color: rgb(0,0,255) } }
       @keyframes b { from { background-color: currentColor } to { background-color: rgb(0,255,0) } }
       .a { color: rgb(255,0,0); animation: b 1s paused, c 1s paused }"
    ),
    [0, 0, 255, 255]
  );
}

/// Where `.box`, a 10px block under `css`, starts from its parent's left edge.
fn box_left(css: &str) -> f32 {
  measure_with_css(
    Node::container([block("box")]),
    &format!(".box {{ width: 10px; height: 10px }} {css}"),
  )
  .children[0]
    .transform[4]
}

/// Each longhand takes its last declaration in cascade order, as Blink's `StyleCascade` picks it.
/// A logical property counts as the physical one it sets in the element's own `direction`, decided
/// first wherever it is declared, and a shorthand with `var()` as each longhand it sets.
#[test]
fn each_longhand_takes_its_last_declaration() {
  assert_eq!(
    box_left(".box { margin-left: 10px; margin-inline-start: 20px }"),
    20.0
  );
  assert_eq!(
    box_left(".box { margin-inline-start: 20px; margin-left: 10px }"),
    10.0
  );
  assert_eq!(
    box_left(".box { margin-left: 7px; margin-inline-end: 20px; direction: rtl }"),
    20.0
  );
  assert_eq!(
    box_left(".box { margin-inline-end: 20px; margin-left: 7px; direction: rtl }"),
    7.0
  );

  let font = |declarations: &str| {
    box_size(&format!(
      ".box {{ --f: 10px serif; height: 1em; {declarations} }}"
    ))
    .1
  };

  assert_eq!(font("font: var(--f); font-size: 30px"), 30.0);
  assert_eq!(font("font-size: 30px; font: var(--f)"), 10.0);
}

/// A registered custom property in a cycle with `font-size` takes its `unset` value, as Blink's
/// `ApplyUnset` gives it: the parent's when it inherits, not its initial value.
#[test]
fn a_registered_property_in_a_font_size_cycle_is_unset() {
  let measured = measure_with_css(
    Node::container([Node::container([block("box")]).with_class_name("parent")]),
    "@property --x { syntax: '<length>'; inherits: true; initial-value: 5px }
     .parent { --x: 7px }
     .box { --x: 2em; font-size: var(--x); width: var(--x) }",
  );

  assert_eq!(measured.children[0].children[0].width, 7.0);
}

/// The width and top margin of `.box`, a parsed `<p>`, under `css`.
fn paragraph(css: &str) -> (f32, f32) {
  let node =
    Node::from_html(r#"<p class="box">x</p>"#, FromHtmlOptions::default()).expect("parses");
  let measured = measure_with_css(Node::container([node]), css);

  (
    measured.children[0].width,
    measured.children[0].transform[5],
  )
}

/// A layer's own rules outrank its sublayers, as Blink's `ComputeLayerOrder` numbers a layer after
/// them, so `revert-layer` outside every layer reaches the layer's own rules.
#[test]
fn a_layer_outranks_its_sublayers() {
  assert_eq!(
    paragraph("@layer a { .box { width: 10px } } @layer a.b { .box { width: 20px } }").0,
    10.0
  );
  assert_eq!(
    paragraph(
      "@layer a { .box { width: 10px } } @layer a.b { .box { width: 20px } } p.box { width: revert-layer }"
    )
    .0,
    10.0
  );
  assert_eq!(
    paragraph("@layer a { .box { width: revert-layer } } @layer a.b { .box { width: 20px } }").0,
    20.0
  );
}

/// `revert`, `revert-layer`, and `revert-rule` roll a property back to a weaker declaration, as
/// Blink's `StyleCascade` resolves them, or to `unset` without one.
#[test]
fn revert_keywords_roll_back_to_a_weaker_declaration() {
  // `revert` reaches the user agent's `margin-top: 1em`, past every author rule.
  assert_eq!(
    paragraph(
      "@layer a { .box { margin-top: 3px } } .box { margin-top: 5px } p.box { margin-top: revert }"
    )
    .1,
    16.0
  );
  // `revert-layer` reaches the layer below, whatever the importance: an important one skips the
  // normal declarations of its own layer, as Blink's `ForLayerComparison` drops importance.
  assert_eq!(
    paragraph("@layer a { .box { width: 30px } } .box { width: 50px; width: revert-layer }").0,
    30.0
  );
  assert_eq!(
    paragraph(".box { width: 30px } p.box { width: revert-layer !important }").0,
    1200.0
  );
  assert_eq!(
    paragraph(
      "@layer a { .box { width: 30px } } .box { width: 50px } p.box { width: revert-layer !important }"
    )
    .0,
    30.0
  );
  // `revert-rule` reaches another rule, past its own earlier declarations of either importance.
  assert_eq!(
    paragraph(".box { width: 30px } p.box { width: 70px; width: revert-rule }").0,
    30.0
  );
  assert_eq!(
    paragraph(".box { width: 30px } p.box { width: 70px; width: revert-rule !important }").0,
    30.0
  );
  // Leaving its own rule, an important `revert-rule` lets an animation of the property win.
  assert_eq!(
    paragraph(
      "@keyframes w { from, to { width: 100px } }
       .box { width: 30px } p.box { width: revert-rule !important; animation: w 1s }"
    )
    .0,
    100.0
  );
  assert_eq!(
    paragraph(
      "@keyframes w { from, to { width: 100px } }
       .box { width: 30px } p.box { width: 40px !important; animation: w 1s }"
    )
    .0,
    40.0
  );
  // Rolling back to another important declaration, it hides the animation as that one does.
  assert_eq!(
    paragraph(
      "@keyframes w { from, to { width: 100px } }
       .box { width: 50px !important } p.box { width: revert-rule !important; animation: w 1s }"
    )
    .0,
    50.0
  );
  // Without a weaker declaration, a revert keyword is `unset`.
  assert_eq!(paragraph(".box { width: revert-layer }").0, 1200.0);
  // A custom property rolls back too.
  assert_eq!(
    paragraph(
      "@layer a { .box { --w: 40px } } .box { --w: 90px; --w: revert-layer; width: var(--w) }"
    )
    .0,
    40.0
  );
  // So does one whose `var()` substitutes the keyword.
  assert_eq!(
    paragraph(
      "@layer a { .box { --w: 40px } } .box { --w: var(--missing, revert-layer); width: var(--w) }"
    )
    .0,
    40.0
  );
  // A registered one keeps the keyword past its syntax until it rolls back.
  assert_eq!(
    paragraph(
      "@property --w { syntax: '<length>'; inherits: false; initial-value: 0px }
       @layer a { .box { --w: 40px } } .box { --w: var(--missing, revert-layer); width: var(--w) }"
    )
    .0,
    40.0
  );
}

/// The widths of `.card`, its `.a` paragraph, and the `.b` paragraph in its `.content` box, in
/// `<section class="outer"><div class="card">…</div></section>` under `css`.
fn card_widths(css: &str) -> [f32; 3] {
  let node = Node::from_html(
    r#"<section class="outer"><div class="card"><p class="a">x</p><div class="content"><p class="b">y</p></div></div></section>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measured = measure_with_css(Node::container([node]), css);
  let card = &measured.children[0].children[0];

  [
    card.width,
    card.children[0].width,
    card.children[1].children[0].width,
  ]
}

/// `@scope` limits its rules to the elements under a root and above a limit, and a rule from a
/// closer root wins after specificity, as Blink's `ElementRuleCollector` sorts them.
#[test]
fn scope_rules_apply_between_their_root_and_limit() {
  assert_eq!(
    card_widths("@scope (.card) { p { width: 30px } }"),
    [1200.0, 30.0, 30.0]
  );
  assert_eq!(
    card_widths("@scope (.card) to (.content) { p { width: 30px } }"),
    [1200.0, 30.0, 1200.0]
  );
  // `:scope` is the root, which a selector without it never matches.
  assert_eq!(
    card_widths("@scope (.card) { :scope { width: 100px } .card { width: 50px } }")[0],
    100.0
  );
  // A closer root wins over a later rule, and any root over an unscoped rule.
  assert_eq!(
    card_widths("@scope (.card) { p { width: 20px } } @scope (.outer) { p { width: 10px } }")[1],
    20.0
  );
  assert_eq!(
    card_widths("@scope (.card) { p { width: 20px } } p { width: 50px }")[1],
    20.0
  );
  // Specificity still comes first.
  assert_eq!(
    card_widths("@scope (.card) { p { width: 20px } } p.a { width: 50px }")[1],
    50.0
  );
}

/// The size of `.box`, a parsed `<div>` holding text, under `css`.
fn text_box_size(css: &str) -> (f32, f32) {
  let node = Node::from_html(
    r#"<div class="box">hello world</div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measured = measure_with_css(Node::container([node]), css);

  (measured.children[0].width, measured.children[0].height)
}

/// `container-type` contains a box's size, as Blink's `ShouldApplyInlineSizeContainment` and
/// `ShouldApplyBlockSizeContainment` have it, so the content gives it none.
#[test]
fn container_type_contains_the_size_its_content_would_give() {
  let (width, height) = text_box_size(".box { display: inline-block }");

  assert!(width > 0.0 && height > 0.0);
  assert_eq!(
    text_box_size(".box { display: inline-block; container-type: inline-size; padding: 2px }").0,
    4.0
  );
  assert_eq!(text_box_size(".box { container-type: size }").1, 0.0);
  assert_eq!(
    text_box_size(".box { container-type: inline-size }").1,
    height
  );
}

/// The width of `.target` in a `.card` container under `css`.
fn target_in_card(css: &str) -> f32 {
  let node = Node::from_html(
    r#"<div class="card"><p class="target">x</p></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measured = measure_with_css(Node::container([node]), css);

  measured.children[0].children[0].width
}

/// `@container` rules read the size of the nearest container that `container-type` lets answer
/// them and that has the name they ask for, as Blink evaluates container queries.
#[test]
fn container_queries_read_the_nearest_matching_container() {
  let rule = "@container (min-width: 200px) { .target { width: 50px } }";

  assert_eq!(
    target_in_card(&format!(
      ".card {{ container-type: inline-size; width: 300px }} {rule}"
    )),
    50.0
  );
  assert_eq!(
    target_in_card(&format!(
      ".card {{ container-type: inline-size; width: 100px }} {rule}"
    )),
    100.0
  );
  // Without a container, the query does not hold.
  assert_eq!(
    target_in_card(&format!(".card {{ width: 300px }} {rule}")),
    300.0
  );
  // A name picks the container.
  assert_eq!(
    target_in_card(
      ".card { container: card / inline-size; width: 300px }
       @container card (min-width: 200px) { .target { width: 50px } }"
    ),
    50.0
  );
  assert_eq!(
    target_in_card(
      ".card { container: card / inline-size; width: 300px }
       @container other (min-width: 200px) { .target { width: 50px } }"
    ),
    300.0
  );
  // The block axis needs `container-type: size`.
  assert_eq!(
    target_in_card(
      ".card { container-type: inline-size; width: 300px; height: 300px }
       @container (min-height: 10px) { .target { width: 50px } }"
    ),
    300.0
  );
  assert_eq!(
    target_in_card(
      ".card { container-type: size; width: 300px; height: 300px }
       @container (min-height: 10px) and (inline-size > 200px) { .target { width: 50px } }"
    ),
    50.0
  );
  // A media query cannot read `inline-size`.
  assert_eq!(
    target_in_card(
      ".card { width: 300px } @media (min-inline-size: 1px) { .target { width: 50px } }"
    ),
    300.0
  );
}

/// A container whose size an outer container's query sets answers the queries inside it at that
/// size, as Blink sizes it before styling what is inside.
#[test]
fn a_container_answers_at_the_size_an_outer_query_gives_it() {
  let node = Node::from_html(
    r#"<div class="outer"><div class="inner"><p class="target">x</p></div></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measured = measure_with_css(
    Node::container([node]),
    ".outer { container-type: inline-size; width: 400px }
     .inner { container-type: inline-size; width: 100px }
     @container (min-width: 300px) { .inner { width: 250px } }
     @container (min-width: 200px) { .target { width: 50px } }",
  );
  let inner = &measured.children[0].children[0];

  assert_eq!(inner.width, 250.0);
  assert_eq!(inner.children[0].width, 50.0);
}

/// A relative length in a query reads the container's own font, as Blink evaluates it against the
/// container's computed values.
#[test]
fn a_container_query_reads_the_container_font() {
  assert_eq!(
    target_in_card(
      ".card { container-type: inline-size; width: 280px; font-size: 20px }
       @container (min-width: 15em) { .target { width: 50px } }"
    ),
    280.0
  );
  assert_eq!(
    target_in_card(
      ".card { container-type: inline-size; width: 310px; font-size: 20px }
       @container (min-width: 15em) { .target { width: 50px } }"
    ),
    50.0
  );
}

/// Containers nested deep, each widened by the query of the one around it, settle all the way in.
#[test]
fn nested_containers_settle_at_any_depth() {
  let html = (0..6).fold(r#"<p class="target">x</p>"#.to_owned(), |inner, _| {
    format!(r#"<div class="c">{inner}</div>"#)
  });
  let node = Node::from_html(&html, FromHtmlOptions::default()).expect("parses");
  let measured = measure_with_css(
    Node::container([node]),
    ".c { container-type: inline-size; width: 100px }
     body > .c, .c:only-child:not(.c .c) { width: 300px }
     @container (min-width: 200px) { .c { width: 250px } .target { width: 50px } }",
  );
  let mut node = &measured.children[0];

  while let Some(child) = node.children.first() {
    node = child;
  }
  assert_eq!(node.width, 50.0);
}

/// `@container` and `@scope` nest in a style rule: the first gates the rule's declarations, and
/// the second roots at the elements its start picks with `&`, or without a start at the tree's root
/// for a sheet no element holds.
#[test]
fn container_and_scope_rules_nest_in_style_rules() {
  assert_eq!(
    target_in_card(
      ".card { container-type: inline-size; width: 300px }
       .target { @container (min-width: 200px) { width: 50px } }"
    ),
    50.0
  );
  assert_eq!(
    card_widths(".card { @scope { p { width: 30px } } }"),
    [1200.0, 30.0, 30.0]
  );
  assert_eq!(
    card_widths(".card { @scope to (.content) { p { width: 30px } } }"),
    [1200.0, 30.0, 1200.0]
  );
  assert_eq!(
    card_widths(".outer { @scope (& > .card) { p { width: 30px } } }"),
    [1200.0, 30.0, 30.0]
  );
}

/// A nested `@scope` start is relative to the rule around it, as Blink's `StyleScope::Consume`
/// parses it with the rule's nesting type.
#[test]
fn a_nested_scope_start_is_relative_to_its_rule() {
  let parsed = takumi::parse_html(
    r#"<section class="outer"><div class="card"><p>a</p></div></section><div class="card"><p>b</p></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measure = |css: &str| {
    let measured = measure_with_css(parsed.node.clone(), css);

    [
      measured.children[0].children[0].children[0].width,
      measured.children[1].children[0].width,
    ]
  };

  assert_eq!(
    measure(".outer { @scope (.card) { p { width: 30px } } }"),
    [30.0, 1200.0]
  );
  assert_eq!(
    measure(".outer { @scope (& > .card) { p { width: 30px } } }"),
    [30.0, 1200.0]
  );
}

/// A style rule directly in a nested `@scope` is relative to the scope's root, as Blink parses
/// the body of every `@scope` with the scope nesting type.
#[test]
fn a_nested_scope_body_is_relative_to_its_root() {
  assert_eq!(
    card_widths(".card { @scope (&) { :scope { width: 100px } } }")[0],
    100.0
  );
  assert_eq!(
    card_widths(".card { @scope (&) { > p { width: 30px } } }"),
    [1200.0, 30.0, 1200.0]
  );
}

/// A conditional group rule in a nested `@scope`'s body takes rules only, as in Blink, where only a
/// group rule nested in a style rule reads declarations.
#[test]
fn a_group_rule_in_a_nested_scope_body_takes_rules_only() {
  for group in [
    "@media (width > 0px)",
    "@supports (display: block)",
    "@container (width > 0px)",
    "@layer a",
  ] {
    assert_eq!(
      card_widths(&format!(
        ".outer {{ container-type: inline-size }} .card {{ @scope (&) {{ {group} {{ width: 10px }} }} }}"
      ))[0],
      1200.0,
      "{group}"
    );
    assert_eq!(
      card_widths(&format!(
        ".outer {{ container-type: inline-size }} .card {{ @scope (&) {{ {group} {{ > p {{ width: 30px }} }} }} }}"
      )),
      [1200.0, 30.0, 1200.0],
      "{group}"
    );
  }
}

/// A nested `@scope` without a start roots at the parent of its `<style>` element, not at the rule
/// around it, as Blink's `ConsumeScopeRule` makes an implicit scope whatever its nesting.
#[test]
fn a_nested_scope_without_a_start_roots_at_its_style_element_parent() {
  let parsed = takumi::parse_html(
    r#"<div class="wrap"><style>.card { @scope { > p { width: 30px } } }</style><p>a</p><div class="card"><p>b</p></div></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measured = measure_with_css(parsed.node, &parsed.css.concat());

  assert_eq!(measured.children[0].width, 30.0);
  assert_ne!(measured.children[1].children[0].width, 30.0);
}

/// An `@scope` without a start inside another `@scope` still roots at its `<style>` element's
/// parent, as Blink's `ForEachImplicitScopeTrigger` triggers nested implicit scopes too.
#[test]
fn an_implicit_scope_inside_another_scope_roots_at_its_style_element_parent() {
  let parsed = takumi::parse_html(
    r#"<div class="x"><div class="wrap"><style>@scope (.x) { @scope { p { width: 30px } } }</style><p>a</p></div><p>b</p></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measured = measure_with_css(parsed.node, &parsed.css.concat());

  assert_eq!(measured.children[0].children[0].width, 30.0);
  assert_ne!(measured.children[1].width, 30.0);
}

/// A `<style>` element's owner ends with its CSS, so an `@scope` without a start in a sheet after it
/// roots at the tree's root.
#[test]
fn a_style_element_owner_ends_with_its_css() {
  let parsed = takumi::parse_html(
    r#"<div class="card"><style>@scope { .none { width: 1px } }</style><p>a</p></div><p>b</p>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let css = format!(
    "{}@scope {{ :scope > p {{ width: 20px }} }}",
    parsed.css.concat()
  );
  let measured = measure_with_css(parsed.node, &css);

  assert_ne!(measured.children[0].children[0].width, 20.0);
  assert_eq!(measured.children[1].width, 20.0);
}

/// An unclosed comment or block ends with its `<style>` element, as Blink parses each sheet on its
/// own, so it neither swallows nor gates the next sheet, nor roots that sheet's implicit `@scope`.
#[test]
fn each_style_element_parses_on_its_own() {
  let parsed = takumi::parse_html(
    r#"<div><style>/* x</style><style>p { width: 5px }</style><p>a</p></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measured = measure_with_stylesheets(parsed.node, parsed.css);

  assert_eq!(measured.children[0].width, 5.0);

  let parsed = takumi::parse_html(
    r#"<div class="card"><style>@media (width > 1px) { @scope {</style><p>a</p></div><style>@scope { :scope > p { width: 20px } }</style><p>b</p>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measured = measure_with_stylesheets(parsed.node, parsed.css);

  assert_ne!(measured.children[0].children[0].width, 20.0);
  assert_eq!(measured.children[1].width, 20.0);
}

/// An `@scope` written with an escape in its name still roots at its `<style>` element's parent.
#[test]
fn an_escaped_scope_rule_roots_at_its_style_element_parent() {
  let parsed = takumi::parse_html(
    r#"<div class="card"><style>@\73 cope { p { width: 30px } }</style><p>a</p></div><p>b</p>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measured = measure_with_css(parsed.node, &parsed.css.concat());

  assert_eq!(measured.children[0].children[0].width, 30.0);
  assert_ne!(measured.children[1].width, 30.0);
}

/// `inherit` on a registered property that does not inherit takes the parent's computed value, as
/// Blink's `ApplyInherit` copies it.
#[test]
fn inherit_takes_a_registered_property_computed() {
  let measured = measure_with_css(
    Node::container([Node::container([block("box")]).with_class_name("parent")]),
    "@property --size { syntax: '<length>'; inherits: false; initial-value: 0px }
     .parent { font-size: 10px; --size: 2em }
     .box { font-size: 20px; --size: inherit; width: var(--size) }",
  );

  assert_eq!(measured.children[0].children[0].width, 20.0);
}

/// A pseudo-element asks from its originating element up, a query list holds when one of its
/// conditions does, and a feature other than a size one, or a percentage, holds of no container.
#[test]
fn container_queries_ask_as_blink_evaluates_them() {
  let before = |css: &str| {
    let node =
      Node::from_html(r#"<div class="card"></div>"#, FromHtmlOptions::default()).expect("parses");

    measure_with_css(Node::container([node]), css).children[0].height
  };

  assert_eq!(
    before(
      ".card { container-type: inline-size; width: 300px }
       @container (min-width: 200px) { .card::before { content: ''; display: block; height: 7px } }"
    ),
    7.0
  );

  let card = ".card { container-type: inline-size; width: 300px }";

  assert_eq!(
    target_in_card(&format!(
      "{card} @container (min-width: 900px), (max-width: 400px) {{ .target {{ width: 50px }} }}"
    )),
    50.0
  );
  assert_eq!(
    target_in_card(&format!(
      "{card} @container (resolution: 1dppx) {{ .target {{ width: 50px }} }}"
    )),
    300.0
  );
  assert_eq!(
    target_in_card(&format!(
      "{card} @container (inline-size > 50%) {{ .target {{ width: 50px }} }}"
    )),
    300.0
  );
}

/// A nested `@scope` stops at the limit of the scope around it, a rule takes its highest
/// specificity under any root, and pseudo-elements make a scope's selectors invalid.
#[test]
fn scopes_follow_their_enclosing_limits_and_specificity() {
  let node = Node::from_html(
    r#"<div class="outer"><div class="inner"><div class="stop"><p class="target">x</p></div></div></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measure = |css: &str| {
    let measured = measure_with_css(Node::container([node.clone()]), css);

    measured.children[0].children[0].children[0].children[0].width
  };

  assert_eq!(
    measure("@scope (.outer) to (.stop) { @scope (.inner) { p { width: 30px } } }"),
    1200.0
  );
  assert_eq!(
    measure("@scope (.outer) { @scope (.inner) { p { width: 30px } } }"),
    30.0
  );
  // One rule matches `p` under the closer root and `.outer:scope p` under the farther one, and
  // takes the higher specificity, which outranks `.target`.
  assert_eq!(
    measure(
      "@scope (.outer, .inner) { .outer:scope p, p { width: 40px } } .target { width: 20px }"
    ),
    40.0
  );
  assert_eq!(
    measure("@scope (.outer) to (.stop::before) { p { width: 30px } }"),
    1200.0
  );
}

/// A container unit in a query reads the queried container's own query container, as Blink's
/// `CSSContainerValues` starts from the container's parent.
#[test]
fn a_container_unit_in_a_query_reads_the_outer_container() {
  let node = Node::from_html(
    r#"<div class="outer"><div class="inner"><p class="target">x</p></div></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measured = measure_with_css(
    Node::container([node]),
    ".outer { container-type: inline-size; width: 400px }
     .inner { container: inner / inline-size; width: 300px }
     @container inner (width > 50cqw) { .target { width: 50px } }",
  );

  assert_eq!(measured.children[0].children[0].children[0].width, 50.0);
}

/// A container unit in a query reads each axis from the nearest container around the queried one
/// that contains it, as Blink's `FindSizeForContainerAxis` looks for each axis on its own.
#[test]
fn a_container_unit_in_a_query_reads_each_axis_on_its_own() {
  let node = Node::from_html(
    r#"<div class="outer"><div class="middle"><div class="inner"><p class="target">x</p></div></div></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measured = measure_with_css(
    Node::container([node]),
    ".outer { container-type: size; width: 400px; height: 400px }
     .middle { container-type: inline-size }
     .inner { container: inner / inline-size; width: 300px }
     @container inner (width > 50cqh) { .target { width: 50px } }",
  );

  assert_eq!(
    measured.children[0].children[0].children[0].children[0].width,
    50.0
  );
}

/// Containers settle within as many builds as the most containers any build found, as one build
/// can find fewer containers than an earlier one while the sizes still settle.
#[test]
fn containers_settle_after_earlier_containers_vanish() {
  let node = Node::from_html(
    r#"<div class="outer"><div class="m1"><div class="m2"><div class="inner"><p class="target">x</p></div></div></div></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measured = measure_with_css(
    Node::container([node]),
    ".outer { container-type: inline-size; width: 400px }
     .m1 { container-type: inline-size; width: 100px }
     @container (width > 300px) { .m1 { container-type: normal } }
     .m2 { container-type: inline-size }
     @container (width > 350px) { .m2 { container-type: normal } }
     @container (width > 350px) { .inner { container: inner / inline-size; width: 250px } }
     @container inner (width > 200px) { .target { width: 20px } }",
  );
  let inner = &measured.children[0].children[0].children[0].children[0];

  assert_eq!(inner.width, 250.0);
  assert_eq!(inner.children[0].width, 20.0);
}

/// A size-contained grid keeps its explicit tracks, sized without its items, as Blink's
/// `BuildGridSizingTreeIgnoringChildren` sizes them.
#[test]
fn a_contained_grid_keeps_its_explicit_tracks() {
  assert_eq!(
    text_box_size(
      ".box { display: inline-grid; container-type: inline-size; grid-template-columns: 120px }"
    )
    .0,
    120.0
  );
  assert_eq!(
    text_box_size(".box { display: grid; container-type: size; grid-template-rows: 100px }").1,
    100.0
  );
  assert_eq!(
    text_box_size(".box { display: grid; container-type: size }").1,
    0.0
  );
}

/// A size-contained subgrid takes its block size without its items, as Blink's
/// `ComputeGridGeometry` reads the contained size in a subgrid too.
#[test]
fn a_contained_subgrid_sizes_its_block_without_its_items() {
  let node = Node::from_html(
    r#"<div class="grid"><div class="sub"><div class="child"></div></div></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measured = measure_with_css(
    Node::container([node]),
    ".grid { display: grid; grid-template-columns: 200px; align-items: start }
     .sub { container-type: size; display: grid; grid-template-columns: subgrid; padding: 5px; border: 2px solid }
     .child { height: 80px }",
  );

  assert_eq!(measured.children[0].children[0].height, 14.0);
}

/// An `@scope` rule without a start roots at the parent of the `<style>` element holding it.
/// <https://drafts.csswg.org/css-cascade-6/#scope-limits>
#[test]
fn a_scope_without_a_start_roots_at_its_style_element_parent() {
  let parsed = takumi::parse_html(
    "<div class=\"card\"><style>@scope { p { width: 30px } :scope { width: 200px } }</style><p>a</p></div><p>b</p>",
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measured = measure_with_css(parsed.node, &parsed.css.concat());

  assert_eq!(measured.children[0].width, 200.0);
  assert_eq!(measured.children[0].children[0].width, 30.0);
  assert_ne!(measured.children[1].width, 30.0);
}

/// A size query container establishes an independent formatting context, so a child's margin does
/// not collapse through it. <https://drafts.csswg.org/css-contain-3/#container-type>
#[test]
fn a_query_container_keeps_its_children_margins() {
  let measured = measure_with_css(
    Node::container([Node::container([block("child")]).with_class_name("outer")]),
    ".outer { display: block; container-type: inline-size } .child { height: 20px; margin-bottom: 4px }",
  );

  assert_eq!(measured.children[0].height, 24.0);
}

/// The attributes a node holds in its own fields match attribute selectors as the rest do.
#[test]
fn attributes_held_in_fields_match_attribute_selectors() {
  let width = |html: &str, css: &str| {
    let node = Node::from_html(html, FromHtmlOptions::default()).expect("parses");

    measure_with_css(Node::container([node]), css).children[0].width
  };

  assert_eq!(
    width(
      r#"<img src="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='10' height='10'/%3E">"#,
      r#"img[src^="data:image/svg"] { width: 30px }"#,
    ),
    30.0
  );
  for (attribute, selector) in [
    (r#"dir="rtl""#, r#"[dir="rtl"]"#),
    (r#"dir="auto""#, r#"[dir="auto"]"#),
    (r#"lang="en-US""#, r#"[lang|="en"]"#),
    (r#"class="a b""#, "[class~=b]"),
    (r#"id="x""#, "[id]"),
  ] {
    assert_eq!(
      width(
        &format!("<div {attribute}></div>"),
        &format!("div{selector} {{ width: 30px }}"),
      ),
      30.0,
      "{selector}"
    );
  }
}

/// A `lang` keeps the text it is written with, which `[lang]` reads, whether or not it is a
/// language tag takumi reads.
#[test]
fn lang_keeps_its_text_for_attribute_selectors() {
  for lang in ["EN_us", "", "x-foo"] {
    let node = Node::from_html(
      &format!(r#"<div lang="{lang}"></div>"#),
      FromHtmlOptions::default(),
    )
    .expect("parses");
    let css = format!(r#"div[lang="{lang}"] {{ width: 30px }}"#);

    assert_eq!(
      measure_with_css(Node::container([node]), &css).children[0].width,
      30.0,
      "{lang:?}"
    );
  }
}

#[test]
fn generated_content_reads_attributes_held_in_fields() {
  for attribute in ["dir", "lang"] {
    let html = format!(
      r#"<div {attribute}="{}"></div>"#,
      if attribute == "dir" { "rtl" } else { "en" }
    );
    let node = Node::from_html(&html, FromHtmlOptions::default()).expect("parses");
    let css =
      format!("div {{ display: inline-block }} div::before {{ content: attr({attribute}) }}");

    assert!(
      measure_with_css(Node::container([node]), &css).children[0].width > 0.0,
      "attr({attribute})"
    );
  }
}

/// `dir` maps to `direction` as a presentational hint, from the attribute or, under `auto`, the
/// first strong character of the text, as Blink's `HTMLElement` does.
#[test]
fn dir_sets_direction_from_the_attribute_or_the_text() {
  let first_child_x = |html: &str, css: &str| {
    let node = Node::from_html(html, FromHtmlOptions::default()).expect("parses");

    measure_with_css(Node::container([node]), css).children[0].children[0].transform[4]
  };
  let flex = "div { display: flex; width: 100px } i { width: 10px; height: 10px }";

  assert_eq!(first_child_x(r#"<div dir="rtl"><i></i></div>"#, flex), 90.0);
  assert_eq!(
    first_child_x(
      r#"<div dir="auto"><i></i><span dir="ltr">abc</span>مرحبا</div>"#,
      flex
    ),
    90.0
  );
  assert_eq!(
    first_child_x(r#"<div dir="auto"><i></i>abc</div>"#, flex),
    0.0
  );
  assert_eq!(first_child_x(r#"<div dir="AUTO"><i></i></div>"#, flex), 0.0);
  // A presentational hint is an author declaration, so `revert` rolls it back too.
  assert_eq!(
    first_child_x(
      r#"<div dir="rtl"><i></i></div>"#,
      &format!("{flex} div {{ direction: revert }}")
    ),
    0.0
  );
}

#[test]
fn dir_pseudo_class_reads_auto_directionality() {
  let measure = |html: &str, css: &str| {
    let node = Node::from_html(html, FromHtmlOptions::default()).expect("parses");

    measure_with_css(Node::container([node]), css)
  };

  assert_eq!(
    measure(
      r#"<div dir="auto">مرحبا</div>"#,
      "div:dir(rtl) { width: 30px }"
    )
    .children[0]
      .width,
    30.0
  );
  assert_eq!(
    measure(
      r#"<p dir="rtl"><bdi>abc</bdi></p>"#,
      "bdi:dir(ltr) { display: inline-block; width: 30px }"
    )
    .children[0]
      .children[0]
      .width,
    30.0
  );
}

/// A tel input keeps `ltr` directionality under an `rtl` parent, as Blink's
/// `ElementInheritsDirectionality` has it, and `attr(dir)` reads `dir`'s text as written.
#[test]
fn a_tel_input_is_ltr_and_dir_keeps_its_text() {
  let measure = |html: &str, css: &str| {
    let node = Node::from_html(html, FromHtmlOptions::default()).expect("parses");

    measure_with_css(Node::container([node]), css)
  };

  assert_eq!(
    measure(
      r#"<div dir="rtl"><input type="tel"></div>"#,
      "input { padding: 0; border: 0 } input:dir(ltr) { width: 30px }"
    )
    .children[0]
      .children[0]
      .width,
    30.0
  );

  let width = |value: &str| {
    measure(
      &format!(r#"<div dir="{value}"></div>"#),
      "div { display: inline-block } div::before { content: attr(dir) }",
    )
    .children[0]
      .width
  };

  assert!(width("RTL") > width("rtl"));
}

/// Tailwind's `@` variants ask the nearest inline-size container, or the one a `/name` modifier
/// names, as the `@container` rules Tailwind compiles them to do.
#[test]
fn tailwind_container_variants_ask_their_container() {
  let child = |html: &str| {
    let node = Node::from_html(html, FromHtmlOptions::default()).expect("parses");
    let measured = measure_with_css(Node::container([node]), "");
    let child = &measured.children[0].children[0];

    (child.width, child.height)
  };
  let item = r#"<p tw="w-10 h-4 @sm:w-20 @max-md:h-5">x</p>"#;

  assert_eq!(
    child(&format!(r#"<div tw="@container w-[300px]">{item}</div>"#)),
    (40.0, 20.0)
  );
  assert_eq!(
    child(&format!(r#"<div tw="@container w-[500px]">{item}</div>"#)),
    (80.0, 16.0)
  );
  // Without a container, a container variant does not apply.
  assert_eq!(
    child(&format!(r#"<div tw="w-[500px]">{item}</div>"#)),
    (40.0, 16.0)
  );

  let nested = |variant: &str| {
    let node = Node::from_html(
      &format!(
        r#"<div tw="@container/side w-[500px]"><div tw="@container w-[200px]"><p tw="w-10 {variant}:w-20">x</p></div></div>"#
      ),
      FromHtmlOptions::default(),
    )
    .expect("parses");

    measure_with_css(Node::container([node]), "").children[0].children[0].children[0].width
  };

  assert_eq!(nested("@sm/side"), 80.0);
  assert_eq!(nested("@sm"), 40.0);

  // Container variants compound into a range, and a `/` inside brackets is part of the width.
  for (width, expected) in [(400, 80.0), (500, 40.0)] {
    assert_eq!(
      child(&format!(
        r#"<div tw="@container w-[{width}px]"><p tw="w-10 @sm:@max-md:w-20">x</p></div>"#
      ))
      .0,
      expected,
      "{width}"
    );
  }
  assert_eq!(
    child(r#"<div tw="@container w-[400px]"><p tw="w-10 @[calc(600px/2)]:w-20">x</p></div>"#).0,
    80.0
  );
}

/// An arbitrary variant nests its selector around the utility's class, as Tailwind compiles
/// `[&_p]:w-20` to `.class p` and `[.wide_&]:w-20` to `.wide .class`, so it styles the elements
/// the selector reaches, at that selector's specificity.
#[test]
fn tailwind_arbitrary_variants_reach_past_the_element() {
  let widths = |html: &str| {
    let node = Node::from_html(html, FromHtmlOptions::default()).expect("parses");
    let root = measure_with_css(Node::container([node]), "");

    root.children[0]
      .children
      .iter()
      .map(|child| child.width)
      .collect::<Vec<_>>()
  };

  assert_eq!(
    widths(r#"<div tw="w-60 [&_p]:w-20"><p>x</p><span tw="block w-10">y</span></div>"#),
    [80.0, 40.0]
  );
  assert_eq!(
    widths(r#"<div tw="w-60 [&>*]:w-20"><p>x</p><p tw="w-10">y</p></div>"#),
    [80.0, 80.0]
  );
  assert_eq!(
    widths(r#"<div tw="w-60 [&_p]:first:w-20 hover:[&_p]:w-30"><p>x</p><p>y</p></div>"#),
    [80.0, 240.0]
  );
  // `.class p.x` outweighs `.class.x`, which Tailwind sorts after it.
  assert_eq!(
    widths(r#"<div tw="[&_p.x]:w-20"><p class="x" tw="[&.x]:w-10">x</p></div>"#),
    [80.0]
  );
  assert_eq!(
    widths(
      r#"<div class="wide"><p tw="w-10 [.wide_&]:w-20">x</p><p tw="w-10 [.narrow_&]:w-20">y</p></div>"#
    ),
    [80.0, 40.0]
  );
  assert_eq!(
    widths(r#"<div><p tw="w-10 [p]:w-20">x</p><span tw="block w-10 [p]:w-20">y</span></div>"#),
    [80.0, 40.0]
  );
}

/// A reaching variant's `*` selects elements only, as in Chromium, so `[&>*]:hidden` leaves the
/// element's own text.
#[test]
fn tailwind_reaching_variants_skip_text_nodes() {
  let node = Node::from_html(
    r#"<div tw="[&>*]:hidden">keep<b>hide</b></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let root = measure_with_css(Node::container([node]), "");
  let text: String = root.children[0]
    .runs
    .iter()
    .map(|run| run.text.as_str())
    .collect();

  assert_eq!(text.trim(), "keep");
}

/// Tailwind's `rtl:` and `ltr:` compile to `:where(:dir(rtl), [dir="rtl"], [dir="rtl"] *)`, which
/// also matches under an `rtl` ancestor through a `dir="ltr"` one.
#[test]
fn tailwind_direction_variants_read_dir() {
  let width = |html: &str| {
    let node = Node::from_html(html, FromHtmlOptions::default()).expect("parses");

    measure_with_css(Node::container([node]), "").children[0].children[0].width
  };

  assert_eq!(
    width(r#"<div dir="rtl"><p tw="w-10 rtl:w-20">x</p></div>"#),
    80.0
  );
  assert_eq!(
    width(r#"<div><p tw="w-10 rtl:w-20 ltr:w-30">x</p></div>"#),
    120.0
  );
  assert_eq!(
    width(r#"<div dir="rtl"><p dir="ltr" tw="w-10 rtl:w-20">x</p></div>"#),
    80.0
  );
  // `:dir()` reads the directionality `dir="auto"` takes from the text.
  let node = Node::from_html(
    r#"<div dir="auto">مرحبا<p tw="w-10 rtl:w-20">x</p></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");

  assert_eq!(
    measure_with_css(Node::container([node]), "").children[0].children[1].width,
    80.0
  );
}

/// A container unit reads the nearest query container, not the box's parent, and the viewport
/// without one, as Blink's `CSSToLengthConversionData::ContainerSizes` finds it.
#[test]
fn container_units_read_the_nearest_query_container() {
  let node = Node::from_html(
    r#"<div class="container"><div class="padded"><p class="target">x</p></div></div><div class="loose"><p class="free">x</p></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measured = measure_with_css(
    Node::container([node]),
    ".container { container-type: inline-size; width: 400px }
     .padded { padding: 0 100px }
     .target { width: 50cqw; margin: 0 }
     .loose { padding: 50px }
     .free { width: 10cqw; margin: 0 }",
  );
  let viewport_width = create_test_viewport().size.width.expect("has a width") as f32;

  assert_eq!(
    measured.children[0].children[0].children[0].children[0].width,
    200.0
  );
  assert_eq!(
    measured.children[0].children[1].children[0].width,
    viewport_width / 10.0
  );
}

/// A container unit in an inherited property resolves on the element that declares it, against
/// its own container, and its descendants inherit the pixels, as Blink computes the value once.
#[test]
fn an_inherited_container_unit_resolves_where_it_is_declared() {
  let node = Node::from_html(
    r#"<div class="container"><p class="line">x</p><p class="indent"><span class="mark"></span></p></div><p class="reference"><span class="mark"></span></p>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measured = measure_with_css(
    Node::container([node]),
    ".container { container-type: inline-size; width: 400px; line-height: 10cqw; text-indent: 5cqw }
     p { margin: 0 }
     .reference { text-indent: 5vw; line-height: 0 }
     .mark { display: inline-block; width: 1px; height: 1px }",
  );
  let viewport_width = create_test_viewport().size.width.expect("has a width") as f32;
  let container = &measured.children[0].children[0];

  assert_eq!(container.children[0].height, viewport_width / 10.0);
  assert_eq!(
    container.children[1].children[0].transform[4],
    measured.children[0].children[1].children[0].transform[4]
  );
}

/// A registered property of universal syntax left without a value is guaranteed-invalid, so
/// neither its parent's nor its initial value shows, as Blink's `CustomProperty::ApplyValue` stores
/// none for it.
#[test]
fn a_universal_registered_property_without_a_value_is_guaranteed_invalid() {
  let width = |css: &str| {
    let node = Node::from_html(
      r#"<div class="p"><div class="c"><div class="d"></div></div></div>"#,
      FromHtmlOptions::default(),
    )
    .expect("parses");
    let measured = measure_with_css(
      Node::container([node]),
      &format!(".c, .d {{ width: var(--x, 30px); height: 1px }} {css}"),
    );
    let c = &measured.children[0].children[0];

    (c.width, c.children[0].width)
  };

  assert_eq!(
    width("@property --x { syntax: '*'; inherits: true } .p { --x: 10px } .c { --x: initial }"),
    (30.0, 30.0)
  );
  assert_eq!(
    width(
      "@property --x { syntax: '*'; inherits: true; initial-value: 10px } .c { --x: var(--missing) }"
    ),
    (30.0, 30.0)
  );
  assert_eq!(
    width(
      "@property --x { syntax: '*'; inherits: true; initial-value: 10px } .c { --x: var(--y); --y: var(--x) }"
    ),
    (30.0, 30.0)
  );
}

/// A keyframe that mixes a container unit with another unit reads the container, so the tree
/// builds again against it, as Blink interpolates the two computed lengths.
#[test]
fn an_animated_container_unit_reads_its_container() {
  let node = Node::from_html(
    r#"<div class="container"><div class="grow"></div></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measured = measure_with_css(
    Node::container([node]),
    "@keyframes grow { from { width: 10px } to { width: 50cqw } }
     .container { container-type: inline-size; width: 200px }
     .grow { height: 1px; animation: grow 2s linear -1s }",
  );

  assert_eq!(measured.children[0].children[0].width, 55.0);
}

/// A `container-type` on a box size containment does not apply to, a non-atomic inline or a table,
/// makes no size container, as Blink's `ContainerQueryEvaluator` keeps only the contained axes.
#[test]
fn a_box_without_size_containment_is_no_size_container() {
  let node = Node::from_html(
    r#"<div class="outer"><span class="inline"><b class="unit"></b></span><div class="table"><div class="cell"><i class="unit"></i><i class="queried"></i></div></div></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let measured = measure_with_css(
    Node::container([node]),
    ".outer { container-type: inline-size; width: 400px }
     .inline, .table { container-type: inline-size }
     .table { display: table; width: 100px }
     .cell { display: table-cell }
     .unit { display: inline-block; width: 10cqw; height: 1px }
     .queried { display: block; width: 1px }
     @container (width < 200px) { .queried { width: 50px } }",
  );
  let outer = &measured.children[0];
  let cell = &outer.children[1].children[0].children[0].children[0];

  assert_eq!(outer.children[0].children[0].width, 40.0);
  assert_eq!(cell.children[0].children[0].width, 40.0);
  assert_eq!(cell.children[1].width, 1.0);
}

/// An unknown condition holds of no container but leaves the other conditions of its list, as
/// Blink's `ConsumeGeneralEnclosed` parses it and `SelectsAnyContainer` rejects only its query.
#[test]
fn an_unknown_container_condition_leaves_the_rest_of_its_list() {
  let card = ".card { container-type: inline-size; width: 300px }";

  assert_eq!(
    target_in_card(&format!(
      "{card} @container (unknown-feature: 1px), (width > 0px) {{ .target {{ width: 50px }} }}"
    )),
    50.0
  );
  assert_eq!(
    target_in_card(&format!(
      "{card} @container (unknown-feature: 1px) or (width > 0px) {{ .target {{ width: 50px }} }}"
    )),
    300.0
  );
}

/// A `style()` or `scroll-state()` condition parses, holding of no container, and leaves the other
/// conditions of its list.
#[test]
fn an_unsupported_container_function_leaves_the_rest_of_its_list() {
  let card = ".card { container-type: inline-size; width: 300px }";

  assert_eq!(
    target_in_card(&format!(
      "{card} @container style(--wide: 1), scroll-state(stuck: top), (width > 0px) {{ .target {{ width: 50px }} }}"
    )),
    50.0
  );
  assert_eq!(
    target_in_card(&format!(
      "{card} @container style(--wide: 1) {{ .target {{ width: 50px }} }}"
    )),
    300.0
  );
}

/// A query that names its container alone holds inside any box of that name, whatever its
/// `container-type`, as Blink's `ConsumeContainerQuery` takes a name with no condition.
#[test]
fn a_container_query_of_a_name_alone_holds_inside_that_name() {
  assert_eq!(
    target_in_card(
      ".card { container-name: card; width: 300px }
       @container card { .target { width: 50px } }
       @container other { .target { width: 60px } }"
    ),
    50.0
  );
}

/// A root its own limit matches scopes nothing, as Blink's `CalculateActivations` checks a new
/// activation against the limit, and a limit without `:scope` reads as `:scope` and a descendant,
/// which the root is not.
#[test]
fn a_scope_root_that_is_its_own_limit_scopes_nothing() {
  assert_eq!(
    card_widths("@scope (.card) to (.card) { p { width: 30px } }"),
    [1200.0, 30.0, 30.0]
  );
  assert_eq!(
    card_widths("@scope (.card) to (:scope) { p { width: 30px } }"),
    [1200.0, 1200.0, 1200.0]
  );
}

/// A nested `@scope` start in a top-level `@scope` reads as `:scope` and a descendant, as Blink's
/// `ConsumeScopeRule` parses it with the scope nesting type.
#[test]
fn a_scope_start_in_a_scope_body_is_relative_to_its_root() {
  assert_eq!(
    card_widths("@scope (.card) { @scope (.card) { p { width: 30px } } }"),
    [1200.0, 1200.0, 1200.0]
  );
  assert_eq!(
    card_widths("@scope (.outer) { @scope (.card) { p { width: 30px } } }"),
    [1200.0, 30.0, 30.0]
  );
}

/// Declarations directly in a top-level `@scope` apply to its root at no specificity, and the rule
/// after them still parses, as Blink's `ConsumeBlockContents` makes them nested declarations on
/// `:where(:scope)`.
#[test]
fn declarations_in_a_scope_body_apply_to_its_root() {
  assert_eq!(
    card_widths("@scope (.card) { width: 100px; p { width: 30px } }"),
    [100.0, 30.0, 30.0]
  );
  assert_eq!(
    card_widths(".card { width: 200px } @scope (.card) { width: 100px }")[0],
    200.0
  );
  assert_eq!(
    card_widths("* { width: 200px } @scope (.card) { width: 100px }")[0],
    100.0
  );
}

/// An `@scope` without a start in a linked style sheet roots at the parent of its `<link>`, as
/// Blink's `ImplicitScopeTrigger` reads the sheet's owner node.
#[test]
fn a_linked_scope_without_a_start_roots_at_its_link_parent() {
  let parsed = takumi::parse_html(
    r#"<div class="card"><link rel="stylesheet" href="a.css"><p>a</p></div><p>b</p>"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let css = parsed.css_with_links(|_| Some("@scope { p { width: 30px } }".to_owned()));
  let measured = measure_with_css(parsed.node, &css.concat());

  assert_eq!(measured.children[0].children[0].width, 30.0);
  assert_ne!(measured.children[1].width, 30.0);
}

/// Every `ComputedStyle` field is public, so code outside takumi can build one by struct update.
#[test]
fn computed_style_takes_a_struct_update() {
  let style = ComputedStyle {
    lang: None,
    ..ComputedStyle::default()
  };

  assert_eq!(style, ComputedStyle::default());
}

/// A `th` whose preset centers it, as the JS helpers' presets do, takes a parent's non-initial
/// `text-align` instead, as HTML's `th` rule does.
#[test]
fn a_table_header_preset_centers_only_under_an_initial_text_align() {
  let child_x = |parent_style: serde_json::Value| {
    let header = Node::container([Node::container([]).with_style(
      serde_json::from_value(serde_json::json!({
        "display": "inline-block", "width": 20, "height": 10
      }))
      .expect("style should deserialize"),
    )])
    .with_tag_name("th")
    .with_preset(
      serde_json::from_value::<Style>(serde_json::json!({
        "display": "block", "width": 200, "textAlign": "center"
      }))
      .expect("preset should deserialize"),
    );
    let root = Node::container([header])
      .with_style(serde_json::from_value(parent_style).expect("style should deserialize"));

    measure_with_css(root, "").children[0].children[0].transform[4]
  };

  assert_eq!(child_x(serde_json::json!({})), 90.0);
  assert_eq!(child_x(serde_json::json!({ "textAlign": "right" })), 180.0);
  assert_eq!(child_x(serde_json::json!({ "textAlign": "left" })), 0.0);
}

/// The text every run under `node` holds, in tree order.
fn run_text(node: &MeasuredNode) -> String {
  let mut text: String = node.runs.iter().map(|run| run.text.as_str()).collect();

  for child in &node.children {
    text.push_str(&run_text(child));
  }
  text
}

fn measured_html(html: &str) -> MeasuredNode {
  let node = Node::from_html(html, FromHtmlOptions::default()).expect("parses");

  measure_with_css(Node::container([node]), "body { margin: 0 }")
}

/// The offset of the first box `width` wide under `node`.
fn x_of_width(node: &MeasuredNode, width: f32) -> Option<f32> {
  if node.width == width {
    return Some(node.transform[4]);
  }

  node
    .children
    .iter()
    .find_map(|child| x_of_width(child, width))
}

/// `align` centers a block inside an inline box as it does the cell's own block, since the
/// anonymous block around it inherits `text-align`.
#[test]
fn a_cell_align_centers_a_block_inside_an_inline_box() {
  let x = |content: &str| {
    let html = format!(
      r#"<table width="300" cellspacing="0" cellpadding="0"><tr><td align="center">{content}</td></tr></table>"#
    );

    x_of_width(&measured_html(&html), 100.0)
  };
  let block = r#"<div style="width: 100px; height: 10px"></div>"#;

  assert_eq!(x(block), Some(100.0));
  assert_eq!(x(&format!("<span>{block}</span>")), Some(100.0));
}

/// HTML renders a closed `<details>` as its summary alone, an open one whole, and a `<details>`
/// without a summary under the default one. https://github.com/kane50613/takumi/issues/2958
#[test]
fn a_closed_details_shows_only_its_summary() {
  let closed = run_text(&measured_html(
    "<details><summary>FILTER</summary><p>HIDDEN</p>tail</details>",
  ));
  let open = run_text(&measured_html(
    "<details open><summary>FILTER</summary><p>SHOWN</p></details>",
  ));
  let unnamed = run_text(&measured_html("<details><p>HIDDEN</p></details>"));

  assert!(closed.contains("FILTER") && !closed.contains("HIDDEN") && !closed.contains("tail"));
  assert!(open.contains("FILTER") && open.contains("SHOWN"));
  assert!(unnamed.contains("Details") && !unnamed.contains("HIDDEN"));

  // An author's style cannot bring back what a closed `<details>` hides.
  let styled = run_text(&measured_html(
    r#"<details><summary>S</summary><p style="display:block">HIDDEN</p></details>"#,
  ));

  assert!(!styled.contains("HIDDEN"));
}

/// Siblings that share a class but differ in one attribute, one inline declaration, one custom
/// property, or their position each keep their own computed width, however the cascade groups
/// or reuses their styles.
#[test]
fn subtly_different_siblings_keep_their_own_styles() {
  let css = ".a { width: 10px; height: 4px } .a[data-x] { width: 20px } .a:nth-child(5) { width: 50px } \
             .v { width: var(--w, 1px) } @property --r { syntax: '<length>'; inherits: false; initial-value: 3px } \
             .r { width: var(--r) }";
  let html = r#"<div>
      <div class="a"></div>
      <div class="a" data-x></div>
      <div class="a" style="width: 11px"></div>
      <div class="a" style="width: 12px"></div>
      <div class="a"></div>
      <div class="a v" style="--w: 7px"></div>
      <div class="a v" style="--w: 8px"></div>
      <div class="a v"></div>
      <div class="a r" style="--r: 9px"></div>
      <div class="a r"></div>
      <div class="a" data-x="" style="width: 13px"></div>
      <div class="a"></div>
    </div>"#;
  let node = Node::from_html(html, FromHtmlOptions::default()).expect("parses");
  let measured = measure_with_css(Node::container([node]), css);
  let widths: Vec<f32> = measured.children[0]
    .children
    .iter()
    .map(|child| child.width)
    .collect();

  assert_eq!(
    widths,
    [
      10.0, 20.0, 11.0, 12.0, 50.0, 7.0, 8.0, 1.0, 9.0, 3.0, 13.0, 10.0
    ]
  );
}

/// A deep chain and a wide tree of distinct selectors cascade without overflowing the stack, and a
/// render's pixels are the same each time.
#[test]
fn deep_and_wide_cascades_stay_bounded_and_deterministic() {
  let mut deep = Node::container([]).with_class_name("leaf");

  for depth in 0..1_500 {
    deep = Node::container([deep]).with_class_name(if depth % 2 == 0 { "even" } else { "odd" });
  }

  measure_with_css(
    deep,
    ".even { padding-left: 0.01px } .odd > .even { color: red } .leaf { width: 3px }",
  );

  let wide = |count: usize| {
    let css: String = (0..count)
      .map(|index| {
        format!(
          ".c{index} {{ width: {}px }} .p .c{index}:nth-child({}) {{ height: 1px }}",
          index % 97,
          index % 7 + 1
        )
      })
      .collect();
    let children: Vec<Node> = (0..count)
      .map(|index| {
        Node::container([]).with_class_name(format!("c{index} c{}", (index * 7) % count))
      })
      .collect();
    let start = std::time::Instant::now();
    measure_with_css(Node::container(children).with_class_name("p"), &css);

    start.elapsed()
  };
  let small = wide(1_000);
  let large = wide(4_000);

  eprintln!("cascade of 1000 selectors: {small:?}, 4000: {large:?}");

  let html = r#"<div style="display: flex; gap: 4px"><div class="x" style="width: 30px; height: 30px"></div><div class="x" style="width: 40px; height: 30px; background: blue"></div></div>"#;
  let render = || {
    crate::test_utils::render_node(
      Node::from_html(html, FromHtmlOptions::default()).expect("parses"),
      Viewport::new((120, 60)),
    )
    .as_raw()
    .to_vec()
  };

  assert_eq!(render(), render());
}

/// A utility on an ancestor that gives an element's `::before` its `content` lets a stylesheet
/// rule style that `::before`, though no sheet rule sets `content`.
#[test]
fn a_reaching_utility_pseudo_element_takes_sheet_styles() {
  let html = r#"<div tw="[&_p]:before:content-['xxxx'] [&_p]:before:text-[40px]"><p style="margin: 0"></p></div>"#;
  let node = Node::from_html(html, FromHtmlOptions::default()).expect("parses");
  let stylesheet = StyleSheet::parse_loosy("p::before { color: rgb(255, 0, 0) }");
  let bitmap = takumi::render(
    RenderOptions::builder()
      .viewport(Viewport::new((200, 60)))
      .node(node)
      .stylesheet(stylesheet.into())
      .fonts(&crate::test_utils::CONTEXT)
      .build(),
  )
  .expect("renders");
  let red = bitmap
    .as_raw()
    .chunks(4)
    .filter(|pixel| pixel[0] > 200 && pixel[1] < 60 && pixel[2] < 60 && pixel[3] > 200)
    .count();

  assert!(
    red > 20,
    "the ::before text paints red, found {red} red pixels"
  );
}

/// Hostile `width`, `height`, `nowrap`, `colspan`, and `rowspan` values on table cells lay out
/// to finite boxes without panicking.
#[test]
fn hostile_table_cell_attributes_lay_out_finitely() {
  fn assert_finite(node: &MeasuredNode) {
    assert!(node.width.is_finite() && node.height.is_finite());
    assert!(node.transform.iter().all(|value| value.is_finite()));
    node.children.iter().for_each(assert_finite);
  }

  let huge = "9".repeat(60);
  let values = [
    "-5".to_owned(),
    "NaN".to_owned(),
    "1e40".to_owned(),
    "inf".to_owned(),
    format!("{huge}%"),
    huge.clone(),
    format!("{huge}.{huge}"),
    "0".to_owned(),
    "0%".to_owned(),
    "  ".to_owned(),
    "%".to_owned(),
    "50%%".to_owned(),
    "3*".to_owned(),
    "\u{0}12".to_owned(),
    "99999999999999999999%".to_owned(),
  ];

  for value in &values {
    let html = format!(
      r#"<table style="width: 300px"><tr><td width="{value}" height="{value}" nowrap="{value}" colspan="{value}" rowspan="{value}">a b c d</td><td width="{value}%">e</td></tr><tr><td colspan="99999" rowspan="99999">f</td></tr></table>"#
    );
    let node = Node::from_html(&html, FromHtmlOptions::default()).expect("parses");

    crate::test_utils::render_node(Node::container([node.clone()]), Viewport::new((400, 300)));
    assert_finite(&measure_with_css(Node::container([node]), ""));
  }
}

/// A drop-down `<select>` draws only its selected option, in a box as wide as its widest one.
/// https://github.com/kane50613/takumi/issues/2959
#[test]
fn a_drop_down_select_shows_its_selected_option() {
  let render = |html: &str| {
    let node = Node::from_html(html, FromHtmlOptions::default()).expect("parses");

    crate::test_utils::render_node(node, Viewport::new((300, 60)))
      .as_raw()
      .to_vec()
  };
  let selected = render("<select><option>ALPHA</option><option selected>BETA</option></select>");

  assert_eq!(
    selected,
    render(
      r#"<select><option style="visibility:hidden">ALPHA</option><option selected>BETA</option></select>"#
    )
  );
  assert_ne!(
    selected,
    render("<select><option selected>ALPHA</option><option>BETA</option></select>")
  );

  let width = |html: &str| measured_html(html).children[0].children[0].width;
  let wide =
    width("<select><option>A much wider option</option><option selected>B</option></select>");

  assert_eq!(
    wide,
    width("<select><option selected>A much wider option</option></select>")
  );
  assert!(wide > width("<select><option selected>B</option></select>"));
}

/// https://drafts.csswg.org/css-flexbox/#min-size-auto
#[test]
fn a_min_content_min_height_holds_a_scrolling_flex_item() {
  let root =
    Node::container([block_of([block("tall")]).with_class_name("item")]).with_class_name("column");
  let result = measure_with_css(
    Node::container([root]),
    r#"
      .column { display: flex; flex-direction: column; height: 40px; }
      .item { overflow: auto; min-height: min-content; }
      .tall { height: 80px; }
    "#,
  );

  assert_eq!(result.children[0].children[0].height, 80.0);
}

/// https://drafts.csswg.org/css-tables-3/#row-layout
#[test]
fn a_scrolling_percentage_box_takes_its_min_height_while_its_table_sizes_rows() {
  let scroller = block_of([block("tall")]).with_class_name("scroller");
  let cell = Node::container([scroller]).with_class_name("cell");
  let result = measure_with_css(
    Node::container([Node::container([cell]).with_class_name("table")]),
    r#"
      .table { display: table; height: 10px; }
      .cell { display: table-cell; }
      .scroller { height: 100%; min-height: 100px; overflow-y: scroll; }
      .tall { height: 200px; }
    "#,
  );

  assert_eq!(result.children[0].height, 100.0);
}

/// The top border pixel of each box, `tags` stacked, each with the preset `style`.
fn top_border_pixels(style: serde_json::Value, tags: &[&'static str]) -> Vec<Vec<u8>> {
  let preset: Style = serde_json::from_value(style).expect("style should deserialize");
  let boxes: Vec<Node> = tags
    .iter()
    .map(|tag| {
      Node::container([])
        .with_tag_name(*tag)
        .with_preset(preset.clone())
    })
    .collect();
  let image = takumi::render(
    RenderOptions::builder()
      .viewport(Viewport::new((20, 20 * tags.len() as u32)))
      .node(block_of(boxes))
      .fonts(&crate::test_utils::CONTEXT)
      .build(),
  )
  .unwrap();

  (0..tags.len() as u32)
    .map(|index| image.as_raw()[(20 * index as usize + 1) * 80 + 40..][..4].to_vec())
    .collect()
}

#[test]
fn an_hr_lightens_its_border_after_a_box_sharing_its_preset() {
  let style = serde_json::json!({ "display": "block", "height": "20px", "border": "4px inset", "color": "gray" });
  let alone = top_border_pixels(style.clone(), &["hr"]);
  let after_div = top_border_pixels(style, &["div", "hr"]);

  assert_eq!(after_div[1], alone[0]);
  assert_ne!(after_div[1], after_div[0]);
}

#[test]
fn a_table_hr_shades_its_border_from_current_color() {
  let style = serde_json::json!({ "display": "table", "width": "20px", "height": "20px", "border": "4px inset", "color": "rgb(200,0,0)" });

  assert_eq!(
    top_border_pixels(style.clone(), &["hr"]),
    top_border_pixels(style, &["div"])
  );
}

/// The top border pixel of an `<hr>` with `style`, its color red, and `css`, inside a `parent` box.
fn hr_border_pixel(parent: &str, style: &str, css: &str) -> Vec<u8> {
  let node = Node::from_html(
    &format!(
      r#"<div style="{parent}; width: 20px; height: 20px"><hr style="margin: 0; width: 20px; height: 20px; color: rgb(200,0,0); {style}"></div>"#
    ),
    FromHtmlOptions::default(),
  )
  .expect("html should parse");
  let image = takumi::render(
    RenderOptions::builder()
      .viewport(Viewport::new((20, 20)))
      .node(node)
      .stylesheet(StyleSheet::parse_loosy(css).into())
      .fonts(&crate::test_utils::CONTEXT)
      .build(),
  )
  .expect("the hr renders");

  image.as_raw()[80 + 40..][..4].to_vec()
}

/// A flex container turns its table-cell child into a block, whose shade is the block's.
#[test]
fn an_hr_a_flex_container_blockifies_shades_as_a_block() {
  let border = "border: 4px inset";

  assert_eq!(
    hr_border_pixel(
      "display: flex",
      &format!("display: table-cell; {border}"),
      ""
    ),
    hr_border_pixel("display: flex", border, "")
  );
}

/// The light shade is what the `<hr>` paints, so a child inheriting its border color takes
/// `currentcolor`.
#[test]
fn a_box_inheriting_an_hr_border_color_takes_current_color() {
  assert_eq!(
    hr_border_pixel(
      "display: block",
      "border: 0 inset",
      "hr::before { content: ''; display: block; height: 10px; border: 4px solid; border-color: inherit }"
    ),
    [200, 0, 0, 255]
  );
}

/// The height of a block around the parsed `html`.
fn height_of_html(html: &str) -> f32 {
  let node = Node::from_html(&format!("<div>{html}</div>"), FromHtmlOptions::default())
    .expect("html should parse");

  measure_with_css(Node::container([node]), "").children[0].height
}

#[test]
fn a_closed_dialog_shows_without_presets() {
  let height = |html, presets: StylePresets| {
    let options = FromHtmlOptions::builder().presets(presets).build();
    let node = Node::from_html(html, options).expect("html should parse");

    measure_with_css(Node::container([node]), "").height
  };

  assert!(height("<dialog>a</dialog>", StylePresets::empty()) > 0.0);
  assert_eq!(height("<dialog>a</dialog>", StylePresets::chromium()), 0.0);
  let custom = Style::default()
    .with(StyleDeclaration::display(Display::Block))
    .with(StyleDeclaration::height(Length::Px(37.0)));
  let presets = StylePresets::from(std::collections::HashMap::from([("dialog".into(), custom)]));
  assert_eq!(height("<dialog>a</dialog>", presets.clone()), 0.0);
  assert_eq!(height("<dialog open>a</dialog>", presets), 37.0);
}

/// `dialog:not([open])` is a user-agent rule, which `revert` lands on. `hidden` is a presentation
/// attribute, which `revert` rolls back, as Chrome does.
#[test]
fn revert_keeps_a_closed_dialog_hidden_and_shows_a_hidden_element() {
  assert_eq!(
    height_of_html(r#"<dialog style="position: static; display: revert">a</dialog>"#),
    0.0
  );
  assert!(height_of_html(r#"<dialog style="position: static; display: block">a</dialog>"#) > 0.0);
  assert!(height_of_html(r#"<p hidden style="display: revert">a</p>"#) > 0.0);
  assert!(height_of_html(r#"<span hidden style="display: revert">a</span>"#) > 0.0);
  assert_eq!(height_of_html(r#"<p hidden>a</p>"#), 0.0);
}

#[test]
fn a_reverted_border_color_stays_light_on_an_hr() {
  let pixels = |style: &str| {
    let node = Node::from_html(
      &format!(r#"<hr style="margin: 0; border-width: 4px; height: 20px; {style}">"#),
      FromHtmlOptions::default(),
    )
    .expect("html should parse");

    render_node(node, Viewport::new((20, 20))).as_raw().to_vec()
  };

  assert_eq!(pixels("border-color: revert"), pixels(""));
  assert_ne!(pixels("border-color: red"), pixels(""));
}

fn measure_html(html: &str) -> MeasuredNode {
  let options = FromHtmlOptions::builder()
    .presets(StylePresets::chromium())
    .build();
  let node = Node::from_html(html, options).expect("html should parse");

  measure_with_css(Node::container([node]), "").children[0].clone()
}

#[test]
fn wbr_breaks_a_word_that_overflows() {
  let height = |html: &str| measure_html(html).height;
  let one = height(r#"<div style="width: 90px">Workspace</div>"#);

  for white_space in ["normal", "nowrap"] {
    let two = height(&format!(
      r#"<div style="width: 90px; white-space: {white_space}">Workspace<wbr>Workspace</div>"#
    ));

    assert!(two > one * 1.5, "{white_space}: {two} {one}");
  }
}

#[test]
fn a_fieldset_grows_to_its_min_content_width() {
  let width = |style: &str| {
    measure_html(&format!(
      r#"<fieldset style="width: 100px; margin: 0; padding: 0; border: 0; {style}"><div style="width: 300px"></div></fieldset>"#
    ))
    .width
  };

  assert_eq!(width(""), 300.0);
  assert_eq!(width("min-width: 0"), 100.0);
}

#[test]
fn a_tall_select_centers_its_label() {
  let inner_top = |height: u32| {
    let select = measure_html(&format!(
      r#"<select style="height: {height}px"><option>All</option></select>"#
    ));

    select.children[0].transform[5] - select.transform[5]
  };

  assert_eq!(inner_top(60) - inner_top(40), 10.0);
}

#[test]
fn nth_child_counts_the_siblings_its_selector_list_matches() {
  let item = |class: &str| Node::container([]).with_class_name(class);
  let widths = |css: &str| {
    let root = Node::container([item("i"), item("i k"), item("i"), item("i k")]);
    let result = measure_with_css(
      root,
      &format!(".i {{ display: block; width: 10px; height: 10px }} {css}"),
    );

    result
      .children
      .iter()
      .map(|child| child.width)
      .collect::<Vec<_>>()
  };

  assert_eq!(
    widths(".i:nth-child(1 of .k) { width: 20px }"),
    [10.0, 20.0, 10.0, 10.0]
  );
  assert_eq!(
    widths(".i:nth-last-child(1 of .k) { width: 20px }"),
    [10.0, 10.0, 10.0, 20.0]
  );
  assert_eq!(
    widths(".i:nth-child(2n of .k) { width: 20px }"),
    [10.0, 10.0, 10.0, 20.0]
  );
}

/// The widths of the `div`s in `body`, each its own `style`, under a 20px Geist root.
fn cap_widths(styles: &[&str]) -> Vec<f32> {
  let divs: String = styles
    .iter()
    .map(|style| format!(r#"<div style="height: 1px; {style}"></div>"#))
    .collect();
  let html =
    format!(r#"<html style="font: 20px Geist"><body style="margin: 0">{divs}</body></html>"#);
  let node =
    Node::from_html(&html, FromHtmlOptions::builder().document(true).build()).expect("parses");

  measure_with_css(node, "").children[0]
    .children
    .iter()
    .map(|child| child.width)
    .collect()
}

/// `cap` resolves to the primary font's cap height and `rcap` to the root's, matching Chrome with
/// the same fonts.
#[test]
fn cap_and_rcap_read_the_cap_height_of_the_primary_font() {
  assert_eq!(
    cap_widths(&[
      "font: 100px/1 Geist; width: 1cap",
      "font: 100px/1 Geist; width: calc((1lh - 1cap) / 2)",
      "font: 50px Geist; width: 2rcap",
      "font: 100px Geist; width: max(1cap, 1ex)",
    ]),
    [71.0, 14.5, 28.390_625, 71.0]
  );
}

/// A font that records no cap height takes its `H` outline or else its ascent, a variable font's
/// cap height holds across its weights, and the unit scales from a zero to a huge font size, as in
/// Chrome.
#[test]
fn cap_falls_back_to_the_ascent_and_scales_with_the_font() {
  assert_eq!(
    cap_widths(&[
      "font: 100px 'Twemoji Mozilla'; width: 1cap",
      "font: 100 100px Archivo; width: 1cap",
      "font: 900 100px Archivo; width: 1cap",
      "font: 0px Geist; width: 1cap",
      "font: 10000px Geist; width: 1cap",
    ]),
    [87.5, 68.593_75, 68.593_75, 0.0, 7100.0]
  );
}

/// A container query's `cap` reads the container's font: 5cap is 355px in 100px Geist.
#[test]
fn a_container_query_reads_cap_from_the_container_font() {
  let width = |query: &str| {
    let node = Node::from_html(
      r#"<div class="card"><p class="title">x</p></div>"#,
      FromHtmlOptions::default(),
    )
    .expect("parses");
    let css = format!(
      ".card {{ container-type: inline-size; width: 400px; font: 100px Geist }} .title {{ width: 10px; margin: 0 }} @container {query} {{ .title {{ width: 20px }} }}"
    );

    measure_with_css(Node::container([node]), &css).children[0].children[0].width
  };

  assert_eq!(width("(min-width: 5cap)"), 20.0);
  assert_eq!(width("(min-width: 6cap)"), 10.0);
}

/// A tree built in code has no `<html>` root, so `rcap` reads the initial font at the viewport's
/// font size, whatever font the element itself uses.
#[test]
fn rcap_in_a_tree_without_a_root_reads_the_initial_font() {
  let width = |family: &str| {
    let node = Node::from_html(
      &format!(r#"<div style="font: 100px {family}; width: 10rcap; height: 1px"></div>"#),
      FromHtmlOptions::default(),
    )
    .expect("parses");

    measure_with_css(Node::container([node]), "").children[0].width
  };

  assert_eq!(width("Geist"), width("Archivo"));
  assert_eq!(width("Geist"), INITIAL_RCAP * 10.0);
}

/// The initial font's cap height at the 16px viewport font size.
const INITIAL_RCAP: f32 = 11.359_375;

/// The top node of a tree built in code reads `cap` and `rcap` from the initial font in its own
/// `font-size`, and `rcap` in its `line-height`, as a root element does.
#[test]
fn a_top_node_resolves_font_size_and_line_height_against_the_initial_font() {
  let top = |style: &str| {
    let node = Node::from_html(
      &format!(r#"<div style="{style}"><div style="width: 10em; height: 1px"></div></div>"#),
      FromHtmlOptions::default(),
    )
    .expect("parses");

    measure_with_css(node, "")
  };

  for unit in ["cap", "rcap"] {
    let child = top(&format!("font-size: 2{unit}")).children[0].width;

    assert_eq!(child, INITIAL_RCAP * 20.0, "{unit}");
  }

  let line = top("font: 100px Archivo; line-height: 10rcap; width: 1lh");

  assert_eq!(line.width, INITIAL_RCAP * 10.0);

  let root = Node::from_html(
    r#"<html style="font: 2rcap Archivo"><body style="margin: 0"><div style="width: 10rem; height: 1px"></div></body></html>"#,
    FromHtmlOptions::builder().document(true).build(),
  )
  .expect("parses");
  let root = measure_with_css(root, "");

  assert_eq!(root.children[0].children[0].width, INITIAL_RCAP * 20.0);
}

/// An SVG image sized in `cap` keeps a positive size, where no font is read.
#[test]
fn an_svg_image_sized_in_cap_keeps_a_size() {
  let node = Node::from_html(
    r#"<img src="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='10cap' height='5cap'%3E%3C/svg%3E">"#,
    FromHtmlOptions::default(),
  )
  .expect("parses");
  let root = measure_with_css(Node::container([node]), "");

  assert_eq!(
    (root.children[0].width, root.children[0].height),
    (60.0, 30.0)
  );
}

#[test]
fn tailwind_attribute_and_compound_variants() {
  for (html, expected) in [
    (
      r#"<div tw="group/card w-60" data-state="open"><p tw="w-10 group-data-[state=open]/card:w-20">x</p><p tw="w-10 group-data-[state=open]/other:w-20">y</p></div>"#,
      [80., 40.],
    ),
    (
      r#"<div tw="w-60"><p class="peer" aria-checked="true" tw="aria-checked:w-10">x</p><p tw="peer-aria-checked:w-20">y</p></div>"#,
      [40., 80.],
    ),
    (
      r#"<div class="card" tw="w-60"><p tw="in-[.card]:w-10">x</p><p tw="has-[>b]:w-20"><b>y</b></p></div>"#,
      [40., 80.],
    ),
    (
      r#"<div tw="w-60 *:w-10"><p>x</p><p data-n="42" tw="data-[n=42]:w-20">y</p></div>"#,
      [40., 80.],
    ),
    (
      r#"<div tw="w-60"><p tw="supports-[display:grid]:w-10">x</p><p tw="not-supports-[display:unknown]:w-20">y</p></div>"#,
      [40., 80.],
    ),
    (
      r#"<div tw="w-60"><p tw="not-dark:w-10">x</p><p tw="not-first:w-20">y</p></div>"#,
      [40., 80.],
    ),
  ] {
    let node = Node::from_html(html, FromHtmlOptions::default()).expect("parses");
    let root = measure_with_css(Node::container([node]), "");
    let widths: Vec<_> = root.children[0]
      .children
      .iter()
      .map(|child| child.width)
      .collect();
    assert_eq!(widths, expected, "{html}");
  }
}
