//! The last source text a renderer parsed, so a render after `needs` reads it once.

use std::sync::Arc;

use arc_swap::ArcSwapOption;
use takumi_core::{
  diagnostics::{self, Warning},
  layout::node::Node,
};

/// What a source text holds: the node tree, and the CSS of its `<style>` elements.
pub type ParsedSource = (Node, Vec<String>);

/// A parsed source with the warnings parsing it gave, which every read of a cached parse gives again.
#[derive(Clone)]
pub struct WarnedParse {
  parsed: ParsedSource,
  warnings: Vec<Warning>,
}

impl WarnedParse {
  /// What `parse` returns, giving its warnings now and keeping them for [`WarnedParse::read`].
  pub fn run<E>(parse: impl FnOnce() -> Result<ParsedSource, E>) -> Result<Self, E> {
    let (parsed, warnings) = diagnostics::collect(parse);

    warnings.iter().cloned().for_each(diagnostics::warn);

    parsed.map(|parsed| Self { parsed, warnings })
  }

  /// The parsed source, for the read [`WarnedParse::run`] already gave the warnings of.
  pub fn source(&self) -> ParsedSource {
    self.parsed.clone()
  }

  /// The parsed source, giving the warnings parsing it gave.
  pub fn read(&self) -> ParsedSource {
    self.warnings.iter().cloned().for_each(diagnostics::warn);

    self.parsed.clone()
  }
}

/// How a source text reads, which keeps the same text read two ways apart.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
  /// HTML markup.
  Html,
  /// An element tree as JSON.
  Json,
}

/// A source text, how it reads, and what it parsed to.
struct CachedSource {
  kind: SourceKind,
  text: Box<str>,
  parsed: WarnedParse,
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
    parse: impl FnOnce(&str) -> Result<ParsedSource, E>,
  ) -> Result<ParsedSource, E> {
    if let Some(held) = &*self.0.load()
      && held.kind == kind
      && *held.text == *text
    {
      return Ok(held.parsed.read());
    }

    let parsed = WarnedParse::run(|| parse(text))?;
    let source = parsed.source();

    self.0.store(Some(Arc::new(CachedSource {
      kind,
      text: text.into(),
      parsed,
    })));

    Ok(source)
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
    let parse = |text: &str| -> Result<ParsedSource, ()> {
      parses.set(parses.get() + 1);
      Ok((Node::text(text), Vec::new()))
    };

    cache.parse(SourceKind::Json, "a", parse).unwrap();
    cache.parse(SourceKind::Json, "a", parse).unwrap();
    cache.parse(SourceKind::Html, "a", parse).unwrap();
    cache.parse(SourceKind::Json, "b", parse).unwrap();

    assert_eq!(parses.get(), 3);
  }

  /// A read the cache answers gives the warnings the parse gave, as the first read did.
  #[test]
  fn a_cached_read_gives_the_parse_warnings_again() {
    let cache = SourceCache::default();
    let read = || {
      diagnostics::collect(|| {
        cache.parse(SourceKind::Html, "a", |_| {
          diagnostics::warn(Warning::InvalidCss {
            message: "x".into(),
          });

          Ok::<_, ()>((Node::default(), Vec::new()))
        })
      })
      .1
    };

    assert_eq!(read().len(), 1);
    assert_eq!(read().len(), 1);
  }
}
