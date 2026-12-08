//! Blink's `SvgTextLayoutAlgorithm`, which positions the fragments of a `text`'s line by its
//! characters' `x`, `y`, `dx`, `dy`, `rotate`, `textLength`, `text-anchor`, and `textPath`.
//! <https://svgwg.org/svg2-draft/text.html#TextLayoutAlgorithm>

use super::{
  LengthAdjust, TextContent,
  attributes::{ContentRange, SvgInlineNodeData},
  line::TextFragment,
};
use crate::{
  geometry::Rect,
  style::{Affine, Angle, Direction, TextAnchor},
  svg::layout::budget::Budget,
};

/// Blink's `SvgPerCharacterInfo`, of one addressable character.
#[derive(Clone, Copy)]
struct Character {
  /// The index of its fragment in visual order.
  fragment: usize,
  /// Whether a character before it in its fragment places it.
  middle: bool,
  anchored_chunk: bool,
  x: f32,
  y: f32,
  rotate: Option<f32>,
  inline_size: f32,
  length_adjust_scale: f32,
  text_length_shift: f32,
  text_length_resolved: bool,
  /// Whether it starts the range of an element whose `textLength` is resolved.
  starts_resolved_range: bool,
  hidden: bool,
  in_text_path: bool,
  baseline_shift: f32,
}

/// A fragment where the algorithm put it, and how its glyphs and decorations are drawn there.
pub(super) struct PlacedFragment<'f, 'c> {
  pub(super) fragment: &'f TextFragment<'c>,
  /// Where its alphabetic baseline starts.
  pub(super) origin: (f32, f32),
  /// Blink's `FragmentItem::BuildSvgTransformForPaint`.
  pub(super) transform: Affine,
  /// Its width before `lengthAdjust` scales it.
  pub(super) width: f32,
}

/// The fragments of a `text` that draw, and the box Blink's `LayoutSVGText` takes.
pub(super) struct LaidOutText<'f, 'c> {
  pub(super) content: &'f TextContent,
  pub(super) fragments: Vec<PlacedFragment<'f, 'c>>,
  pub(super) bounds: Rect<f32>,
}

/// Positions `fragments`, none when no character takes room.
pub(super) fn lay_out<'f, 'c>(
  content: &'f TextContent,
  svg: &SvgInlineNodeData,
  fragments: &'f [TextFragment<'c>],
  budget: &mut Budget,
) -> Option<LaidOutText<'f, 'c>> {
  let mut characters = set_flags(fragments);

  if characters.is_empty() {
    return None;
  }

  for (index, character) in characters.iter_mut().enumerate() {
    let data = svg.character(index);

    character.rotate = data.rotate;
    character.anchored_chunk |= data.anchored_chunk;
  }

  adjust_positions_dx_dy(&mut characters, svg);

  // Blink's `ApplyTextLengthAttribute`. Nested ranges cost their characters again each, so the
  // work is charged to the budget.
  for range in &svg.text_length_ranges {
    if !resolve_text_length(&mut characters, content, range, budget) {
      return None;
    }
  }

  adjust_positions_xy(&mut characters, fragments, svg);
  apply_anchoring(&mut characters, fragments, svg);
  position_on_path(&mut characters, content, svg);

  write_back(content, fragments, &characters)
}

/// Blink's `SetFlags`: a character for each addressable one, at the position the line gave its
/// fragment, in logical order.
fn set_flags(fragments: &[TextFragment<'_>]) -> Vec<Character> {
  let mut order: Vec<usize> = (0..fragments.len()).collect();

  order.sort_by_key(|&index| fragments[index].start);

  let mut characters = Vec::new();

  for index in order {
    let fragment = &fragments[index];

    if fragment.characters == 0 {
      continue;
    }

    let first = Character {
      fragment: index,
      middle: false,
      anchored_chunk: characters.is_empty(),
      x: fragment.inline_offset,
      y: fragment.block_offset + fragment.ascent(),
      rotate: None,
      inline_size: fragment.inline_size,
      length_adjust_scale: 1.0,
      text_length_shift: 0.0,
      text_length_resolved: false,
      starts_resolved_range: false,
      hidden: false,
      in_text_path: false,
      baseline_shift: 0.0,
    };

    characters.push(first);
    characters.extend((1..fragment.characters).map(|_| Character {
      middle: true,
      anchored_chunk: false,
      ..first
    }));
  }

  characters
}

fn is_first_in_text_path(svg: &SvgInlineNodeData, characters: &[Character], index: usize) -> bool {
  characters[index].anchored_chunk
    && svg
      .text_path_at(index)
      .is_some_and(|range| range.start == index)
}

/// Blink's `AdjustPositionsDxDy`.
fn adjust_positions_dx_dy(characters: &mut [Character], svg: &SvgInlineNodeData) {
  let mut shift = (0.0, 0.0);

  for index in 0..characters.len() {
    let data = svg.character(index);

    if data.x.is_some() {
      shift.0 = 0.0;
    }

    if data.y.is_some() {
      shift.1 = 0.0;
    }

    if is_first_in_text_path(svg, characters, index) {
      shift = (0.0, 0.0);
    }

    shift.0 += data.dx.unwrap_or(0.0);
    shift.1 += data.dy.unwrap_or(0.0);
    characters[index].x += shift.0;
    characters[index].y += shift.1;
  }
}

/// Blink's `ResolveTextLength`, false once the budget is spent.
fn resolve_text_length(
  characters: &mut [Character],
  content: &TextContent,
  range: &ContentRange,
  budget: &mut Budget,
) -> bool {
  let span = range.start..range.end + 1;

  if !budget.spend_painted(span.len()) {
    return false;
  }

  let element = &content.elements[range.element];
  let Some(text_length) = element.text_length else {
    return true;
  };
  let (min, max) = extent(&characters[span.clone()]);

  if min == f32::INFINITY {
    return true;
  }

  let delta = text_length - (max - min);
  let shift = if element.length_adjust == LengthAdjust::SpacingAndGlyphs {
    if min >= max {
      return true;
    }

    let scale = text_length / (max - min);

    for character in &mut characters[span.clone()] {
      let original = character.x;

      character.x = min + (character.x - min) * scale;
      character.text_length_shift += character.x - original;

      if !character.middle && !character.text_length_resolved {
        character.length_adjust_scale = scale;
        character.inline_size *= scale;
      }

      character.text_length_resolved = true;
    }

    delta
  } else {
    // Each resolved descendant counts as one character, which its first one stands for.
    let takes_shift = |character: &Character| {
      !character.middle && (!character.text_length_resolved || character.starts_resolved_range)
    };
    let count = characters[span.clone()]
      .iter()
      .filter(|character| takes_shift(character))
      .count();
    let per_character = if count > 1 {
      delta / (count - 1) as f32
    } else {
      0.0
    };
    let mut order: Vec<usize> = span.clone().collect();
    let mut shift = 0.0;

    order.sort_by_key(|&index| characters[index].fragment);

    for index in order {
      let character = &mut characters[index];

      character.x += shift;
      character.text_length_shift += shift;

      if takes_shift(character) {
        shift += per_character;
      }

      character.text_length_resolved = true;
    }

    shift
  };
  let tail = characters[span.end..]
    .iter()
    .take_while(|character| !character.anchored_chunk)
    .count();

  for character in &mut characters[span.end..span.end + tail] {
    character.x += shift;
  }

  characters[range.start].starts_resolved_range = true;
  budget.spend_painted(tail)
}

/// The least and greatest inline positions `characters` reach.
fn extent(characters: &[Character]) -> (f32, f32) {
  characters.iter().fold(
    (f32::INFINITY, f32::NEG_INFINITY),
    |(min, max), character| {
      (
        min.min(character.x),
        max.max(character.x + character.inline_size),
      )
    },
  )
}

/// Blink's `AdjustPositionsXY`.
fn adjust_positions_xy(
  characters: &mut [Character],
  fragments: &[TextFragment<'_>],
  svg: &SvgInlineNodeData,
) {
  let mut shift = (0.0, 0.0);

  for index in 0..characters.len() {
    let data = svg.character(index);
    let character = characters[index];
    let fragment = &fragments[character.fragment];
    let css = (
      fragment.inline_offset,
      fragment.block_offset + fragment.ascent(),
    );

    if let Some(x) = data.x {
      shift.0 = x - css.0 - character.text_length_shift;
    }

    // The block offset the line gave is the baseline shift, which an absolute `y` keeps.
    if let Some(y) = data.y {
      shift.1 = y;
    }

    if is_first_in_text_path(svg, characters, index) {
      shift.1 = 0.0;
    }

    characters[index].x += shift.0;
    characters[index].y += shift.1;

    if character.middle && character.anchored_chunk {
      characters[index].anchored_chunk = false;

      if let Some(next) = characters.get_mut(index + 1) {
        next.anchored_chunk = true;
      }
    }
  }
}

/// Blink's `ApplyAnchoring`: each chunk moves by its `text-anchor`, a chunk in a `textPath` up to
/// its end.
fn apply_anchoring(
  characters: &mut [Character],
  fragments: &[TextFragment<'_>],
  svg: &SvgInlineNodeData,
) {
  let mut start = 0;

  while start < characters.len() {
    let mut end = characters[start + 1..]
      .iter()
      .position(|character| character.anchored_chunk)
      .map_or(characters.len(), |offset| start + 1 + offset);

    if let Some(range) = svg.text_path_at(start) {
      end = end.min(range.end + 1);
    }

    let (min, max) = extent(&characters[start..end]);

    if min != f32::INFINITY {
      let style = &fragments[characters[start].fragment].node.context.style;
      let anchor = match (
        style.svg_inherited_data.text_anchor,
        style.inherited_data.direction,
      ) {
        (TextAnchor::Start, Direction::Rtl) => TextAnchor::End,
        (TextAnchor::End, Direction::Rtl) => TextAnchor::Start,
        (anchor, _) => anchor,
      };
      let shift = characters[start].x - min + anchor.offset(max - min);

      for character in &mut characters[start..end] {
        character.x += shift;
      }
    }

    start = end;
  }
}

/// Blink's `PositionOnPath`: the characters of each `textPath` along its path, and those after it
/// from where it ends.
fn position_on_path(characters: &mut [Character], content: &TextContent, svg: &SvgInlineNodeData) {
  let mut path_end: Option<(f32, f32)> = None;
  let mut in_path: Option<&ContentRange> = None;

  for index in 0..characters.len() {
    if let Some(range) = svg.text_path_at(index) {
      in_path = Some(range);

      let text_path = content.elements[range.element].text_path.as_ref();
      let previous = index.checked_sub(1).map(|previous| characters[previous]);
      let character = &mut characters[index];

      character.in_text_path = true;

      if let (true, Some(previous)) = (character.middle, previous) {
        character.x = previous.x;
        character.y = previous.y;
        character.rotate = previous.rotate;
      } else if let Some(text_path) = text_path {
        let mid = character.x + character.inline_size / 2.0 + text_path.start_offset;

        match text_path.path.normal_at(f64::from(mid)) {
          Some(normal) => {
            let angle = normal.angle + character.rotate.unwrap_or(0.0);

            character.rotate = Some(angle);

            if angle == 0.0 {
              character.x = normal.x - character.inline_size / 2.0;
              character.y += normal.y;
            } else {
              character.baseline_shift = character.y;
              character.x = normal.x;
              character.y = normal.y;
            }
          }
          None => character.hidden = true,
        }
      } else {
        character.hidden = true;
      }
    } else {
      if let Some(range) = in_path.take() {
        let character = characters[index];
        let end = match &content.elements[range.element].text_path {
          Some(text_path) => text_path.path.end().unwrap_or((0.0, 0.0)),
          None => characters[..index]
            .iter()
            .rev()
            .find(|character| !character.hidden && !character.middle)
            .map_or((0.0, 0.0), |last| (last.x + last.inline_size, last.y)),
        };

        path_end = Some((end.0 - character.x, end.1 - character.y));
      }

      if let Some((x, y)) = path_end {
        let character = &mut characters[index];

        if character.anchored_chunk {
          path_end = None;
        } else {
          character.x += x;
          character.y += y;
        }
      }
    }
  }
}

/// Blink's `WriteBackToFragmentItems` and the transforms `FragmentItem` builds from what it writes.
fn write_back<'f, 'c>(
  content: &'f TextContent,
  fragments: &'f [TextFragment<'c>],
  characters: &[Character],
) -> Option<LaidOutText<'f, 'c>> {
  let mut placed = Vec::new();
  let mut bounds: Option<Rect<f32>> = None;

  for character in characters.iter().filter(|character| !character.middle) {
    let fragment = &fragments[character.fragment];
    let (x, top) = (character.x, character.y - fragment.ascent());
    let width = character.inline_size;
    let angle = character.rotate.unwrap_or(0.0);
    let scale = character.length_adjust_scale;
    let baseline = top + fragment.glyph_ascent();
    let rotated = character.in_text_path && angle != 0.0;
    let length_adjust = if scale == 1.0 {
      Affine::IDENTITY
    } else if rotated {
      Affine::scale(scale, 1.0)
    } else {
      Affine::translation(x - scale * x, 0.0) * Affine::scale(scale, 1.0)
    };
    // `FragmentItem::BuildSvgTransformForBoundingBox`, about the start of the baseline or, on a
    // path, the middle of it.
    let along_path = |inner: Affine| {
      let y = top + fragment.ascent();

      Affine::translation(x, y)
        * Affine::rotation(Angle::new(angle))
        * Affine::translation(-width / 2.0, character.baseline_shift)
        * inner
        * Affine::translation(-x, -y)
    };
    let bounding_box = if angle == 0.0 {
      Affine::IDENTITY
    } else if character.in_text_path {
      along_path(Affine::IDENTITY)
    } else {
      Affine::translation(x, baseline)
        * Affine::rotation(Angle::new(angle))
        * Affine::translation(-x, -baseline)
    };
    let transform = if rotated {
      along_path(length_adjust)
    } else {
      length_adjust * bounding_box
    };

    if character.hidden {
      continue;
    }

    if let Some(rect) = Rect::positive_from_xywh(x, top, width, fragment.height)
      .and_then(|rect| rect.transformed(bounding_box))
    {
      bounds = Some(bounds.map_or(rect, |bounds| bounds.union(&rect)));
    }

    placed.push(PlacedFragment {
      fragment,
      origin: (x, baseline),
      transform,
      width: width / scale,
    });
  }

  Some(LaidOutText {
    content,
    fragments: placed,
    bounds: bounds?,
  })
}
