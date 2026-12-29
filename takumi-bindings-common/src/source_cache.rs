//! The parse a needs pass leaves for the render that follows.

use std::sync::{Mutex, PoisonError};
use takumi_core::layout::node::Node;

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
  text: String,
  parsed: Option<ParsedSource>,
  rendered: bool,
}

/// Whether the binding still has a render to run after this pass.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pass {
  /// Keep the parse for the following render.
  Needs,
  /// Consume the tree the needs pass left.
  Render,
}

/// The last source. A single render keeps just its text. A repeated document
/// keeps the parse too, since the layout tree consumes and edits its input.
#[derive(Default)]
pub struct SourceCache(Mutex<Option<CachedSource>>);

impl SourceCache {
  /// A needs pass and the render following it count as one use of a document.
  pub fn parse<E>(
    &self,
    kind: SourceKind,
    text: String,
    pass: Pass,
    parse: impl FnOnce(&str) -> Result<ParsedSource, E>,
  ) -> Result<ParsedSource, E> {
    let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(held) = slot
      .as_mut()
      .filter(|held| held.kind == kind && held.text == text)
    {
      if pass == Pass::Render && !held.rendered {
        held.rendered = true;
        if let Some(tree) = held.parsed.take() {
          return Ok(tree);
        }
      }
      if let Some(tree) = &held.parsed {
        return Ok(tree.clone());
      }
      let tree = parse(&text)?;
      held.parsed = Some(tree.clone());
      return Ok(tree);
    }

    let parsed = parse(&text)?;
    *slot = Some(CachedSource {
      kind,
      text,
      parsed: (pass == Pass::Needs).then(|| parsed.clone()),
      rendered: pass == Pass::Render,
    });
    Ok(parsed)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::cell::Cell;

  #[test]
  fn concurrent_needs_share_one_parse() {
    use std::{
      sync::atomic::{AtomicUsize, Ordering},
      thread,
    };

    let cache = SourceCache::default();
    let calls = AtomicUsize::new(0);
    thread::scope(|scope| {
      for _ in 0..8 {
        scope.spawn(|| {
          cache
            .parse(SourceKind::Html, "a".into(), Pass::Needs, |s| {
              calls.fetch_add(1, Ordering::Relaxed);
              thread::yield_now();
              Ok::<_, ()>((Node::text(s), Vec::new()))
            })
            .unwrap();
        });
      }
    });
    assert_eq!(calls.load(Ordering::Relaxed), 1);
  }

  #[test]
  fn transfers_a_single_document_and_reuses_a_repeated_one() {
    let cache = SourceCache::default();
    let parses = Cell::new(0);
    let read = |kind, text: &str, pass| {
      cache
        .parse(kind, text.to_owned(), pass, |s| {
          parses.set(parses.get() + 1);
          Ok::<_, ()>((Node::text(s), Vec::new()))
        })
        .unwrap();
    };
    let retains_tree = || cache.0.lock().unwrap().as_ref().unwrap().parsed.is_some();
    read(SourceKind::Html, "a", Pass::Needs);
    assert!(retains_tree());
    // Loading fonts can require another needs pass for the same render.
    read(SourceKind::Html, "a", Pass::Needs);
    read(SourceKind::Html, "a", Pass::Render);
    assert!(!retains_tree());
    assert_eq!(parses.get(), 1);
    read(SourceKind::Html, "a", Pass::Needs);
    read(SourceKind::Html, "a", Pass::Render);
    read(SourceKind::Html, "a", Pass::Render);
    assert_eq!(parses.get(), 2);
    read(SourceKind::Json, "a", Pass::Render);
    assert!(!retains_tree());
    read(SourceKind::Json, "a", Pass::Render);
    read(SourceKind::Json, "a", Pass::Render);
    assert_eq!(parses.get(), 4);
    read(SourceKind::Json, "b", Pass::Render);
    assert!(!retains_tree());
    assert_eq!(parses.get(), 5);
  }
}
