use std::{
  collections::HashMap,
  collections::hash_map::Entry,
  sync::atomic::{AtomicUsize, Ordering},
};

use cssparser::{ParseError, Parser};

use crate::{
  error::{StyleSheetParseError, StyleSheetParseErrorKind},
  style::CssWideKeyword,
};

/// A name in a cascade layer path.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum LayerName {
  /// An explicitly named layer.
  Named(String),
  /// An anonymous layer, which no other `@layer` names, as Blink's anonymous `CascadeLayer`s are
  /// all distinct.
  Anonymous(usize),
}

impl LayerName {
  /// A new anonymous layer.
  pub(super) fn anonymous() -> Self {
    static NEXT_ANONYMOUS: AtomicUsize = AtomicUsize::new(0);

    Self::Anonymous(NEXT_ANONYMOUS.fetch_add(1, Ordering::Relaxed))
  }

  pub(super) fn heap_bytes(&self) -> usize {
    match self {
      Self::Named(name) => name.capacity(),
      Self::Anonymous(_) => 0,
    }
  }
}

pub(crate) type LayerPath = Vec<LayerName>;

/// Approximate: a cascade layer path nests at most this many layers deep, and an `@layer` rule
/// naming a deeper layer is invalid, where Blink has no limit.
pub(super) const MAX_LAYER_DEPTH: usize = 64;

/// The cascade layer tree, each layer's direct sublayers in the order they first appear, as Blink's
/// `CascadeLayer` holds them. Layer 0 is the implicit outer layer.
pub(super) struct LayerTree {
  pub(super) sublayers: Vec<Vec<usize>>,
  /// The sublayer of a layer by its name.
  pub(super) by_name: HashMap<(usize, LayerName), usize>,
}

impl Default for LayerTree {
  fn default() -> Self {
    Self {
      sublayers: vec![Vec::new()],
      by_name: HashMap::new(),
    }
  }
}

impl LayerTree {
  /// Adds the layer at `path` and each layer above it that is not yet in the tree, and returns it.
  pub(super) fn insert(&mut self, path: &[LayerName]) -> usize {
    let mut layer = 0;

    for name in path {
      layer = match self.by_name.entry((layer, name.clone())) {
        Entry::Occupied(entry) => *entry.get(),
        Entry::Vacant(entry) => {
          let sublayer = self.sublayers.len();

          entry.insert(sublayer);
          self.sublayers[layer].push(sublayer);
          self.sublayers.push(Vec::new());
          sublayer
        }
      };
    }
    layer
  }

  /// Each layer's order, after its sublayers', as Blink's `ComputeLayerOrder` numbers the tree.
  /// The outer layer's is the count of the others.
  pub(super) fn orders(&self) -> Vec<usize> {
    let mut orders = vec![0; self.sublayers.len()];
    let mut next = 0;
    let mut stack = vec![(0, 0)];

    while let Some(top) = stack.last_mut() {
      let (layer, child) = *top;

      match self.sublayers[layer].get(child) {
        Some(&sublayer) => {
          top.1 += 1;
          stack.push((sublayer, 0));
        }
        None => {
          orders[layer] = next;
          next += 1;
          stack.pop();
        }
      }
    }
    orders
  }
}

/// A `<layer-name>`, whose segments are any `<ident>` but a CSS-wide keyword, so `default` is one.
/// <https://drafts.csswg.org/css-cascade-5/#layer-names>
pub(crate) fn parse_layer_name<'i>(
  input: &mut Parser<'i>,
) -> Result<LayerPath, ParseError<StyleSheetParseError>> {
  let mut segments = Vec::new();

  loop {
    let name = input.expect_ident()?;

    if CssWideKeyword::spells(name) {
      return Err(ParseError::unexpected_token());
    }
    segments.push(LayerName::Named(name.to_string()));
    if segments.len() > MAX_LAYER_DEPTH {
      return Err(ParseError::unexpected_token());
    }

    if input.try_parse(|input| input.expect_delim('.')).is_err() {
      break;
    }
  }

  Ok(segments)
}

pub(super) fn extend_layer_name(
  current_layer: Option<&LayerPath>,
  layer_name: &[LayerName],
) -> Result<LayerPath, ParseError<StyleSheetParseError>> {
  if current_layer.map_or(0, Vec::len) + layer_name.len() > MAX_LAYER_DEPTH {
    return Err(ParseError::unexpected_token());
  }
  let mut combined = current_layer.cloned().unwrap_or_default();

  combined.extend(layer_name.iter().cloned());
  Ok(combined)
}

pub(super) fn ensure_single_layer_name(
  layer_names: &[LayerPath],
) -> Result<(), ParseError<StyleSheetParseError>> {
  if layer_names.len() <= 1 {
    return Ok(());
  }

  Err(ParseError::custom(
    StyleSheetParseErrorKind::LayerBlockMultipleNames,
  ))
}
