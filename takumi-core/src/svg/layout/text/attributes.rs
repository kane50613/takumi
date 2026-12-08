//! The `x`, `y`, `dx`, `dy` and `rotate` of each addressable character of a `text`, and the
//! characters each `textPath` and `textLength` reach, after Blink's
//! `SvgTextLayoutAttributesBuilder`.

use std::rc::Rc;

use cssparser::Parser;

use super::{ElementKind, LengthAdjust, SvgLayout, TextContent};
use crate::{
  geometry::Rect,
  layout::inline::{
    inline_item::{InlineItemType, LayoutObject},
    inline_node_data::InlineNodeData,
  },
  style::{FromCss, Length, ParseMode},
  svg::length::{LengthAxis, SvgLengthContext},
};

/// The position and rotation lists of one element, parsed once for every instance of it.
pub(in crate::svg::layout) struct PositionLists {
  x: Box<[Length]>,
  y: Box<[Length]>,
  dx: Box<[Length]>,
  dy: Box<[Length]>,
  rotate: Box<[f32]>,
}

/// Blink's `SvgCharacterData`: the attributes that position one addressable character.
#[derive(Clone, Copy, Default)]
pub(super) struct CharacterData {
  pub(super) x: Option<f32>,
  pub(super) y: Option<f32>,
  pub(super) dx: Option<f32>,
  pub(super) dy: Option<f32>,
  pub(super) rotate: Option<f32>,
  pub(super) anchored_chunk: bool,
}

impl CharacterData {
  /// Whether the character starts a fragment of its own.
  pub(super) fn is_positioned(&self) -> bool {
    self.x.is_some()
      || self.y.is_some()
      || self.dx.is_some()
      || self.dy.is_some()
      || self.rotate.is_some()
  }
}

/// Blink's `SvgTextContentRange`: the addressable characters `start..=end` of an element.
#[derive(Clone, Copy)]
pub(super) struct ContentRange {
  pub(super) element: usize,
  pub(super) start: usize,
  pub(super) end: usize,
}

/// Blink's `SvgInlineNodeData`.
pub(super) struct SvgInlineNodeData {
  /// The data of each addressable character that has some, by its index.
  pub(super) characters: Vec<(usize, CharacterData)>,
  /// The characters of each element with a `textLength`, in document order. Approximate: one
  /// around another applies only the inner one, which keeps the algorithm linear.
  pub(super) text_length_ranges: Vec<ContentRange>,
  pub(super) text_path_ranges: Vec<ContentRange>,
  /// The `textPath` range each addressable character is in.
  text_paths: Vec<Option<u32>>,
  /// Whether each addressable character is spaced by a `textLength`.
  spaced: Vec<bool>,
}

/// The elements whose list of one attribute holds values, innermost last, after Blink's
/// `LayoutAttributesStack`. An element whose list ran out leaves it, so each character costs
/// constant time however deep the elements nest.
struct ListStack<'a, T> {
  entries: Vec<ListEntry<'a, T>>,
}

struct ListEntry<'a, T> {
  element: usize,
  /// The index of its first character.
  start: usize,
  values: &'a [T],
  in_text_path: bool,
}

impl<T> Default for ListStack<'_, T> {
  fn default() -> Self {
    Self {
      entries: Vec::new(),
    }
  }
}

impl<'a, T> ListStack<'a, T> {
  fn open(&mut self, element: usize, start: usize, values: &'a [T], in_text_path: bool) {
    if !values.is_empty() {
      self.entries.push(ListEntry {
        element,
        start,
        values,
        in_text_path,
      });
    }
  }

  fn close(&mut self, element: usize) {
    if self
      .entries
      .last()
      .is_some_and(|entry| entry.element == element)
    {
      self.entries.pop();
    }
  }

  /// The element, whether it is in a `textPath`, and the value of the innermost list with one for
  /// the character at `index`.
  fn value(&mut self, index: usize) -> Option<(usize, bool, &'a T)> {
    while let Some(entry) = self.entries.last() {
      if let Some(value) = entry.values.get(index - entry.start) {
        return Some((entry.element, entry.in_text_path, value));
      }

      self.entries.pop();
    }

    None
  }

  /// The value of the innermost list for the character at `index`, its last one past its end, as
  /// a `rotate` list's last value repeats.
  fn repeating_value(&self, index: usize) -> Option<&'a T> {
    let entry = self.entries.last()?;

    entry
      .values
      .get(index - entry.start)
      .or_else(|| entry.values.last())
  }
}

/// The lists of the open `text` and `tspan` elements, one stack for each attribute.
#[derive(Default)]
struct PositionStacks<'a> {
  x: ListStack<'a, Length>,
  y: ListStack<'a, Length>,
  dx: ListStack<'a, Length>,
  dy: ListStack<'a, Length>,
  rotate: ListStack<'a, f32>,
  /// How many of the open elements are in the open `textPath`.
  in_text_path: usize,
}

impl<'a> PositionStacks<'a> {
  fn open(&mut self, element: usize, lists: &'a PositionLists, start: usize, in_text_path: bool) {
    self.x.open(element, start, &lists.x, in_text_path);
    self.y.open(element, start, &lists.y, in_text_path);
    self.dx.open(element, start, &lists.dx, in_text_path);
    self.dy.open(element, start, &lists.dy, in_text_path);
    self
      .rotate
      .open(element, start, &lists.rotate, in_text_path);
    self.in_text_path += usize::from(in_text_path);
  }

  fn close(&mut self, element: usize, in_text_path: bool) {
    self.x.close(element);
    self.y.close(element);
    self.dx.close(element);
    self.dy.close(element);
    self.rotate.close(element);
    self.in_text_path -= usize::from(in_text_path);
  }
}

impl SvgInlineNodeData {
  /// Blink's `SvgTextLayoutAttributesBuilder::Build` over the items of `content`.
  pub(super) fn new(content: &TextContent, data: &InlineNodeData, view_box: Rect<f32>) -> Self {
    let lengths = SvgLengthContext::new(view_box);
    let px = |element: usize, length: &Length, axis| {
      lengths.resolve(*length, axis, content.elements[element].styled.sizing())
    };
    let mut stacks = PositionStacks::default();
    let mut text_length_stack = Vec::new();
    let mut characters = Vec::new();
    let mut text_length_ranges = Vec::new();
    let mut text_path_ranges = Vec::new();
    let mut index = 0;
    let mut in_text_path = false;
    let mut text_path_start = 0;
    let mut first_in_text_path = false;

    if let Some(lists) = content.elements[0].positions.as_deref() {
      stacks.open(0, lists, 0, false);
    }

    if content.elements[0].text_length.is_some() {
      text_length_stack.push((0, 0));
    }

    for item in &data.items {
      let Some(node) = item.layout_object.map(LayoutObject::node) else {
        continue;
      };
      let element = TextContent::element_index(node);

      match item.item_type {
        InlineItemType::OpenTag => {
          if content.elements[element].kind == ElementKind::TextPath {
            first_in_text_path = true;
            in_text_path = true;
            text_path_start = index;
          } else if let Some(lists) = content.elements[element].positions.as_deref() {
            stacks.open(element, lists, index, in_text_path);
          }

          if content.elements[element].text_length.is_some() {
            text_length_stack.push((element, index));
          }

          continue;
        }
        InlineItemType::CloseTag => {
          if content.elements[element].kind == ElementKind::TextPath {
            in_text_path = false;
            first_in_text_path = false;

            if index != text_path_start {
              text_path_ranges.push(ContentRange {
                element,
                start: text_path_start,
                end: index - 1,
              });
            }
          } else if content.elements[element].positions.is_some() {
            stacks.close(element, in_text_path);
          }

          if let Some(&(owner, start)) = text_length_stack.last()
            && owner == element
          {
            text_length_stack.pop();

            if start != index {
              text_length_ranges.push(ContentRange {
                element,
                start,
                end: index - 1,
              });
            }
          }

          continue;
        }
        InlineItemType::Text => {}
        _ => continue,
      }

      for _ in data.text_content[item.start_offset()..item.end_offset()].chars() {
        let resolve = |value: Option<(usize, bool, &Length)>, axis| {
          value.map(|(element, _, length)| px(element, length, axis))
        };
        let x = stacks.x.value(index);
        let y = stacks.y.value(index);
        // Blink's `ShouldStartAnchoredChunk`: an absolute `x` or `y` starts a chunk, within a
        // `textPath` only an `x` from inside it once an element there is open.
        let starts_chunk = if in_text_path && stacks.in_text_path > 0 {
          x.is_some_and(|(_, in_text_path, _)| in_text_path)
        } else {
          x.is_some() || y.is_some()
        };
        let mut character = CharacterData {
          x: resolve(x, LengthAxis::X),
          y: resolve(y, LengthAxis::Y),
          dx: resolve(stacks.dx.value(index), LengthAxis::X),
          dy: resolve(stacks.dy.value(index), LengthAxis::Y),
          rotate: stacks.rotate.repeating_value(index).copied(),
          anchored_chunk: first_in_text_path || starts_chunk,
        };

        if in_text_path {
          character.y = None;
        }

        // The first character of a `textPath` and of the `text` start at 0, which resets the
        // shifts and anchors the chunk.
        if (first_in_text_path || index == 0) && character.x.is_none() {
          character.x = Some(0.0);
        }

        first_in_text_path = false;

        if character.is_positioned() || character.anchored_chunk {
          characters.push((index, character));
        }

        index += 1;
      }
    }

    if text_length_stack.first() == Some(&(0, 0)) && index > 0 {
      text_length_ranges.push(ContentRange {
        element: 0,
        start: 0,
        end: index - 1,
      });
    }

    // The ranges come inner elements first, so one that contains a kept range starts at or before
    // the last kept start.
    let mut last_start = None;

    text_length_ranges.retain(|range: &ContentRange| {
      let keep = last_start.is_none_or(|start| start < range.start);

      if keep {
        last_start = Some(range.start);
      }

      keep
    });
    text_length_ranges.sort_by_key(|range| range.start);

    let mut text_paths = vec![None; index];
    let mut spaced = vec![false; index];

    for (position, range) in text_path_ranges.iter().enumerate() {
      text_paths[range.start..=range.end].fill(Some(position as u32));
    }

    for range in &text_length_ranges {
      if content.elements[range.element].length_adjust == LengthAdjust::Spacing {
        spaced[range.start..=range.end].fill(true);
      }
    }

    Self {
      characters,
      text_length_ranges,
      text_path_ranges,
      text_paths,
      spaced,
    }
  }

  /// The `textPath` range the character at `index` is in.
  pub(super) fn text_path_at(&self, index: usize) -> Option<&ContentRange> {
    let range = (*self.text_paths.get(index)?)?;

    self.text_path_ranges.get(range as usize)
  }

  /// Blink's `LineBreaker::ShouldCreateNewSvgSegment`: whether the character at `index` starts a
  /// fragment of its own, as one that is positioned, on a path, or spaced by `textLength` does.
  pub(super) fn starts_fragment(&self, index: usize) -> bool {
    self.text_path_at(index).is_some()
      || self.spaced.get(index).copied().unwrap_or(false)
      || self.character(index).is_positioned()
  }

  /// The data of the character at `index`, none for one without any.
  pub(super) fn character(&self, index: usize) -> CharacterData {
    self
      .characters
      .binary_search_by_key(&index, |&(at, _)| at)
      .map_or_else(|_| CharacterData::default(), |at| self.characters[at].1)
  }
}

impl PositionLists {
  fn parse(layout: &SvgLayout, index: usize) -> Self {
    let lengths = |name| {
      layout
        .attribute(index, name)
        .map(length_list)
        .unwrap_or_default()
    };

    Self {
      x: lengths("x"),
      y: lengths("y"),
      dx: lengths("dx"),
      dy: lengths("dy"),
      rotate: layout
        .number_list(index, "rotate")
        .map(Into::into)
        .unwrap_or_default(),
    }
  }
}

impl SvgLayout<'_> {
  pub(super) fn position_lists(&mut self, index: usize) -> Rc<PositionLists> {
    if let Some(lists) = self.position_lists.get(&index) {
      return Rc::clone(lists);
    }

    let lists = Rc::new(PositionLists::parse(self, index));

    self.position_lists.insert(index, Rc::clone(&lists));
    lists
  }
}

/// The lengths a list holds, none unless every one parses, as Blink's
/// `SVGLengthList::SetValueAsString` clears the list on an error.
fn length_list(text: &str) -> Box<[Length]> {
  let mut parser = Parser::new(text);
  let mut lengths = Vec::new();

  while !parser.is_exhausted() {
    let Ok(length) = Length::from_css_in(&mut parser, ParseMode::SvgAttribute) else {
      return Box::default();
    };

    lengths.push(length);

    let _ = parser.try_parse(Parser::expect_comma);
  }

  lengths.into()
}
