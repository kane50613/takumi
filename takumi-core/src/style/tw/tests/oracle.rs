//! Compares each utility against the CSS Tailwind's own compiler writes for it.
use std::{
  collections::{BTreeMap, HashMap, HashSet},
  env, fs,
  sync::Arc,
};

use xxhash_rust::xxh3::xxh3_64;

use crate::{
  Fonts,
  context::{BoxStyle, RenderResources},
  layout::{node::Node, tree::RenderNode},
  style::{
    ComputedStyle, LonghandId, SizingContext, StyleSheet, TailwindValues, tw::cascade_order,
  },
  viewport::Viewport,
};

fn styles(sheet: StyleSheet, node: Node) -> Vec<ComputedStyle> {
  let context = BoxStyle::root(
    RenderResources::builder()
      .fonts(Fonts::default().snapshot())
      .stylesheet(Arc::new(sheet))
      .build(),
    SizingContext::builder()
      .viewport(Viewport::new((1200, 630)))
      .build(),
  );
  let tree = RenderNode::from_node(&context, Node::container([node]));
  let mut found = Vec::new();
  let mut queue = vec![&tree];

  while let Some(node) = queue.pop() {
    if node.node.is_some() {
      found.push(node.context.style.clone());
    }
    queue.extend(node.children.iter().flatten().rev());
  }
  found
}

#[test]
#[ignore = "needs Tailwind compiler output"]
fn utilities_match_tailwind() {
  let dir = env::var("TW_ORACLE").expect("run scripts/tailwind-table.mts --oracle first");
  let cases = fs::read_to_string(format!("{dir}/oracle.jsonl")).unwrap();
  let children = || [Node::container([]), Node::container([])];
  let plain = styles(StyleSheet::default(), Node::container(children()));
  let mut kinds: BTreeMap<String, Vec<String>> = BTreeMap::new();
  let mut comparisons = 0;
  assert!(!cases.is_empty());

  for case in cases.lines() {
    let (name, reference, css): (String, String, String) = serde_json::from_str(case).unwrap();
    let ours: TailwindValues = name.parse().unwrap();

    if ours.rules(None).is_empty() {
      let theirs = styles(
        StyleSheet::parse_loosy(&css),
        Node::container(children()).with_class_name(reference.as_str()),
      );
      let shows = theirs.iter().zip(&plain).any(|(a, b)| {
        LonghandId::ALL.iter().any(|&id| {
          a.value(id)
            .zip(b.value(id))
            .is_some_and(|(a, b)| !a.equals(b))
        })
      });
      if shows {
        kinds.entry("missing".into()).or_default().push(name);
      }
      continue;
    }

    // A conic mask needs a stop list before its angle can change the image, and a border style shows
    // on the borders preflight leaves.
    let base = if name.trim_start_matches('-').starts_with("mask-conic-") {
      "@layer base { * { --tw-mask-conic-stops: from var(--tw-mask-conic-position), black, transparent; } }"
    } else {
      "@layer base { * { border: 0 solid } }"
    };
    let ours = styles(
      StyleSheet::parse_loosy(base),
      Node::container(children()).with_tw(ours),
    );
    let theirs = styles(
      StyleSheet::parse_list_loosy([base, &css]),
      Node::container(children()).with_class_name(reference.as_str()),
    );
    let mut wrong = Vec::new();

    for (box_index, (ours, theirs)) in ours.iter().zip(&theirs).enumerate() {
      for &id in LonghandId::ALL.iter() {
        if let (Some(a), Some(b)) = (ours.value(id), theirs.value(id))
          && !a.equals(b)
        {
          wrong.push(format!(
            "{}{}",
            ["root ", "", "child1 ", "child2 "]
              .get(box_index)
              .unwrap_or(&"? "),
            id.css_name()
          ));
        }
      }
    }
    if ours.len() != theirs.len() {
      wrong.push(format!("{} boxes, not {}", ours.len(), theirs.len()));
    }
    comparisons += 1;
    if !wrong.is_empty() {
      kinds.entry(wrong.join(", ")).or_default().push(name);
    }
  }
  assert!(comparisons > 0);
  eprintln!("Compared {comparisons} utilities with Tailwind");
  assert!(kinds.is_empty(), "{kinds:#?}");
}

#[test]
#[ignore = "needs Tailwind compiler output"]
fn utilities_sort_as_tailwind_sorts_them() {
  let dir = env::var("TW_ORACLE").expect("run scripts/tailwind-table.mts --oracle first");
  let theirs = fs::read_to_string(format!("{dir}/order.txt")).unwrap();
  let names: HashMap<u64, &str> = theirs
    .lines()
    .map(|name| (xxh3_64(name.as_bytes()), name))
    .collect();
  let mut classes: Vec<&str> = theirs.lines().collect();

  // Any order but Tailwind's.
  classes.sort_unstable();

  let values: TailwindValues = classes.join(" ").parse().unwrap();
  let rules = values.rules(None);
  let mut ours: Vec<&str> = cascade_order(rules.iter().map(Arc::as_ref))
    .into_iter()
    // A class takumi does not draw, such as `bg-fixed`, reads as a theme name nobody defined.
    .filter(|rule| rule.needs.is_empty())
    .filter_map(|rule| names.get(&rule.id).copied())
    .collect();
  let known: HashSet<&str> = ours.iter().copied().collect();
  let theirs: Vec<&str> = theirs.lines().filter(|name| known.contains(name)).collect();
  ours.dedup();
  assert!(!ours.is_empty());
  assert_eq!(ours.len(), theirs.len());
  for (index, (a, b)) in ours.iter().zip(theirs).enumerate() {
    assert_eq!(*a, b, "class {index}");
  }
}
