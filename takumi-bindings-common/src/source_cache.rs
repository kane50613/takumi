//! The last source text a renderer parsed, so a render after `needs` reads it once.

use std::sync::Arc;

use arc_swap::ArcSwapOption;
use takumi_core::{
  diagnostics::{ParseWarnings, Warnings},
  layout::node::Node,
};

/// What a source text holds: the node tree, and the CSS of its `<style>` elements.
pub type ParsedSource = (Node, Vec<String>);

/// How a source text reads, which keeps the same text read two ways apart.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
  /// HTML markup.
  Html,
  /// A node tree as JSON.
  Json,
}

/// A source text, how it reads, and what it parsed to.
struct CachedSource {
  kind: SourceKind,
  text: Box<str>,
  parsed: ParsedSource,
  warnings: ParseWarnings,
}

/// The one source text a renderer parsed last.
#[derive(Default)]
pub struct SourceCache(ArcSwapOption<CachedSource>);

impl SourceCache {
  /// `text` read as `kind`, parsed with `parse` unless it is the text parsed last.
  pub fn parse<E>(
    &self,
    kind: SourceKind,
    text: &str,
    output: &Warnings,
    parse: impl FnOnce(&str, &Warnings) -> Result<ParsedSource, E>,
  ) -> Result<ParsedSource, E> {
    if let Some(held) = &*self.0.load()
      && held.kind == kind
      && *held.text == *text
    {
      held.warnings.report(output);
      return Ok(held.parsed.clone());
    }

    let (parsed, warnings) = ParseWarnings::record(|warnings| parse(text, warnings));
    warnings.report(output);
    let parsed = parsed?;

    self.0.store(Some(Arc::new(CachedSource {
      kind,
      text: text.into(),
      parsed: parsed.clone(),
      warnings,
    })));

    Ok(parsed)
  }
}

#[cfg(test)]
mod tests {
  use std::cell::Cell;

  use super::*;

  #[test]
  fn parses_the_same_text_once() {
    let cache = SourceCache::default();
    let parses = Cell::new(0);
    let parse = |text: &str, _: &Warnings| -> Result<ParsedSource, ()> {
      parses.set(parses.get() + 1);
      Ok((Node::text(text), Vec::new()))
    };

    cache
      .parse(SourceKind::Json, "a", &Warnings::default(), parse)
      .unwrap();
    cache
      .parse(SourceKind::Json, "a", &Warnings::default(), parse)
      .unwrap();
    cache
      .parse(SourceKind::Html, "a", &Warnings::default(), parse)
      .unwrap();
    cache
      .parse(SourceKind::Json, "b", &Warnings::default(), parse)
      .unwrap();

    assert_eq!(parses.get(), 3);
  }
}
