//! Container selection and the layout metrics used to evaluate container queries.

use super::element::ArenaElement;
use crate::{
  geometry::Size,
  style::{ContainerName, ContainerQuery, ContainerType, FontUnits, SizingContext},
  viewport::Viewport,
};
use rustc_hash::FxHashMap;
use std::{borrow::Borrow, iter::successors};

/// A query container as a layout left it: its `container-type`, its names, the size of its content
/// box, and the font sizes its relative lengths resolve in.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct QueryContainer {
  pub(crate) container_type: ContainerType,
  pub(crate) name: ContainerName,
  pub(crate) size: Size<f32>,
  /// What a relative length in a query reads: the container's own font and line height.
  pub(crate) font: QueryFont,
}

impl QueryContainer {
  /// The sizes container units read inside it: its own on the axes it contains, `outer`'s on the
  /// others.
  pub(crate) fn size_within(&self, outer: Size<Option<f32>>) -> Size<Option<f32>> {
    let contained = self.contained_size();

    Size {
      width: contained.width.or(outer.width),
      height: contained.height.or(outer.height),
    }
  }

  /// Its size on the axes its `container-type` contains, the others unknown.
  fn contained_size(&self) -> Size<Option<f32>> {
    Size {
      width: self
        .container_type
        .contains_inline_size()
        .then_some(self.size.width),
      height: self
        .container_type
        .contains_block_size()
        .then_some(self.size.height),
    }
  }
}

/// A container's font metrics, which the relative lengths in a query read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct QueryFont {
  pub(crate) font_size: f32,
  pub(crate) root_font_size: Option<f32>,
  pub(crate) line_height: f32,
  pub(crate) root_line_height: Option<f32>,
  pub(crate) root_cap: Option<f32>,
  pub(crate) units: FontUnits,
}

impl QueryFont {
  /// The metrics of a box sized in `sizing`.
  pub(crate) fn of(sizing: &SizingContext) -> Self {
    // Normalize negative or NaN font sizes and glyph metrics before comparing containers.
    let metric = |value: f32| value.max(0.0);
    Self {
      font_size: metric(sizing.font_size),
      root_font_size: sizing.root_font_size.map(metric),
      line_height: sizing.line_height,
      root_line_height: sizing.root_line_height,
      root_cap: sizing.root_cap.map(metric),
      units: FontUnits {
        ch: metric(sizing.ch),
        ex: metric(sizing.ex),
        cap: metric(sizing.cap),
      },
    }
  }

  /// A query's sizing at `viewport` in these metrics.
  fn sizing(self, viewport: Viewport) -> SizingContext {
    let mut sizing = SizingContext::for_media(viewport).with_font_metrics(
      self.font_size,
      self.root_font_size,
      self.line_height,
      self.root_line_height,
      self.units,
    );

    sizing.root_cap = self.root_cap;
    sizing
  }
}

/// The query containers of a tree, by their place in its pre-order.
pub(crate) type QueryContainers = FxHashMap<usize, QueryContainer>;

/// Whether every one of `queries` holds, as [`container_query_holds`] decides.
pub(super) fn container_queries_hold<Q: Borrow<ContainerQuery>>(
  queries: &[Q],
  start: Option<ArenaElement<'_>>,
  containers: Option<&QueryContainers>,
  viewport: Viewport,
) -> bool {
  queries
    .iter()
    .all(|query| container_query_holds(query.borrow(), start, containers, viewport))
}

/// Whether a condition of `query` holds of its query container: the nearest of `start` and its
/// ancestors that the condition names, if it names one, and whose `container-type` contains each
/// axis it reads, if it asks about a size. <https://drafts.csswg.org/css-conditional-5/#container-rule>
fn container_query_holds(
  query: &ContainerQuery,
  start: Option<ArenaElement<'_>>,
  containers: Option<&QueryContainers>,
  viewport: Viewport,
) -> bool {
  let Some(containers) = containers else {
    return false;
  };

  query.conditions().iter().any(|condition| {
    let reads_block_axis = condition.reads_block_axis();
    let found = successors(start, ArenaElement::parent_element).find_map(|ancestor| {
      containers
        .get(&ancestor.index)
        .filter(|container| {
          (!condition.queries_size()
            || if reads_block_axis {
              container.container_type.contains_block_size()
            } else {
              container.container_type.contains_inline_size()
            })
            && condition
              .name
              .as_deref()
              .is_none_or(|name| container.name.has(name))
        })
        .map(|container| (ancestor, container))
    });

    found.is_some_and(|(element, container)| {
      let mut sizing = container.font.sizing(viewport);

      // A container unit in the query reads the container's own query containers, as Blink's
      // `CSSContainerValues` starts from the container's parent and `FindSizeForContainerAxis`
      // looks for each axis on its own.
      let outer_size = |axis: fn(Size<Option<f32>>) -> Option<f32>| {
        successors(element.parent_element(), ArenaElement::parent_element).find_map(|ancestor| {
          containers
            .get(&ancestor.index)
            .and_then(|outer| axis(outer.contained_size()))
        })
      };

      sizing.container_size = Size {
        width: outer_size(|size| size.width),
        height: outer_size(|size| size.height),
      };
      condition.matches(container.contained_size(), viewport, &sizing)
    })
  })
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::LineHeight;

  #[test]
  fn a_container_of_an_infinite_line_height_at_no_font_size_equals_itself() {
    let mut sizing = SizingContext::for_media(Viewport::new((1, 1)));
    sizing.font_size = 0.0;
    sizing.line_height = LineHeight::Unitless(f32::INFINITY).to_px(&sizing, 0.0);

    assert_eq!(QueryFont::of(&sizing), QueryFont::of(&sizing));
  }
}
