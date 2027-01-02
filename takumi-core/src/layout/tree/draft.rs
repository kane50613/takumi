//! Boxes while the tree is built, when a parent may still wrap, drop, or move its children.

use std::{
  collections::VecDeque,
  ops::{Index, IndexMut},
  rc::Rc,
};

use super::boxes::{BoxFlags, BoxId, BoxRef, Boxes, LayoutBox, NodeOrigin};
use crate::{
  budget::{Budget, GENERATED_TEXT_BYTES},
  geometry::{Rect, Size},
  layout::{
    layout_style::{LayoutLength, LayoutStyle},
    table::TableStructure,
  },
  layout_unit::BoxStrut,
  sort_key::sort_by_key,
  style::{Display, Position, TextBoxTrim},
  timeline::TimedSchedule,
};

/// A box in a [`BoxBuilder`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DraftId(u32);

struct Draft {
  layout_box: LayoutBox,
  /// The style it lays out with in place of its computed one.
  layout_style: Option<Rc<LayoutStyle>>,
  children: Vec<DraftId>,
  canvas_background: Option<DraftId>,
}

/// Makes boxes in any order, and lists them in document order once their places are known.
pub struct BoxBuilder {
  drafts: Vec<Draft>,
  pub(super) generated_text: Budget,
  pub(super) timed_windows: TimedSchedule,
}

impl Default for BoxBuilder {
  fn default() -> Self {
    Self::with_schedule(TimedSchedule::default())
  }
}

impl BoxBuilder {
  pub(super) fn with_schedule(timed_windows: TimedSchedule) -> Self {
    Self {
      drafts: Vec::new(),
      generated_text: Budget::new(GENERATED_TEXT_BYTES),
      timed_windows,
    }
  }
}

impl Index<DraftId> for BoxBuilder {
  type Output = LayoutBox;

  fn index(&self, id: DraftId) -> &LayoutBox {
    &self.drafts[id.0 as usize].layout_box
  }
}

impl IndexMut<DraftId> for BoxBuilder {
  fn index_mut(&mut self, id: DraftId) -> &mut LayoutBox {
    &mut self.drafts[id.0 as usize].layout_box
  }
}

impl BoxBuilder {
  /// Takes in a box holding `children`.
  pub(crate) fn push(&mut self, layout_box: LayoutBox, children: Vec<DraftId>) -> DraftId {
    let id = DraftId(self.drafts.len() as u32);

    self.drafts.push(Draft {
      layout_box,
      layout_style: None,
      children,
      canvas_background: None,
    });
    id
  }

  /// Takes in a box holding `children` that lays out with `style` instead of its computed style.
  pub(super) fn push_styled(
    &mut self,
    mut layout_box: LayoutBox,
    children: Vec<DraftId>,
    style: Rc<LayoutStyle>,
  ) -> DraftId {
    layout_box.flags |= BoxFlags::OWN_LAYOUT_STYLE;
    let id = self.push(layout_box, children);

    self.drafts[id.0 as usize].layout_style = Some(style);
    id
  }

  /// Takes the finished `boxes` back in, and returns their root.
  pub fn reopen(&mut self, boxes: Boxes) -> DraftId {
    self.timed_windows.extend(boxes.timed_windows);
    let base = self.drafts.len() as u32;
    let draft = |id: BoxId| DraftId(base + usize::from(id) as u32);
    let canvas_background = boxes.canvas_background;

    for mut layout_box in boxes.boxes {
      let id = DraftId(self.drafts.len() as u32);
      let parent = layout_box.parent.take().map(draft);
      let style = layout_box
        .flags
        .contains(BoxFlags::OWN_LAYOUT_STYLE)
        .then(|| Rc::new(boxes.layout_styles[layout_box.layout_style as usize].clone()));

      layout_box.table = None;
      layout_box.layout_parent = None;
      layout_box.inline_container = None;
      layout_box.flags = layout_box.flags.of_construction();
      self.push(layout_box, Vec::new());
      self.drafts[id.0 as usize].layout_style = style;
      if let Some(parent) = parent {
        let parent = &mut self.drafts[parent.0 as usize];

        if canvas_background.map(draft) == Some(id) {
          parent.canvas_background = Some(id);
        } else {
          parent.children.push(id);
        }
      }
    }
    DraftId(base)
  }

  /// The boxes it holds.
  pub fn children(&self, id: DraftId) -> &[DraftId] {
    &self.drafts[id.0 as usize].children
  }

  /// The boxes it holds, to add to or take from.
  pub fn children_mut(&mut self, id: DraftId) -> &mut Vec<DraftId> {
    &mut self.drafts[id.0 as usize].children
  }

  pub(crate) fn layout_style_mut(&mut self, id: DraftId) -> Option<&mut LayoutStyle> {
    self.drafts[id.0 as usize]
      .layout_style
      .as_mut()
      .map(Rc::make_mut)
  }

  pub(super) fn set_canvas_background(&mut self, id: DraftId, background: DraftId) {
    self.drafts[id.0 as usize].canvas_background = Some(background);
  }

  /// Whether its children form an inline formatting context.
  pub(super) fn lays_out_inline(&self, id: DraftId) -> bool {
    self[id].lays_out_inline(self.children(id).iter().map(|&child| &self[child]))
  }

  /// Whether an out-of-flow box sits among the inline content the box lays out.
  pub(super) fn holds_inline_out_of_flow(&self, id: DraftId) -> bool {
    let mut pending = vec![id];

    while let Some(id) = pending.pop() {
      for &child in self.children(id) {
        if self[child].is_out_of_flow() {
          return true;
        }
        if self[child].is_inline_span() {
          pending.push(child);
        }
      }
    }
    false
  }

  /// The boxes in `root`, listed in document order.
  pub fn finish(self, root: DraftId) -> Boxes {
    self.finish_apart(root, &[]).0
  }

  /// The boxes in `root`, and those in each of `others`, which are in none of the rest.
  pub fn finish_apart(mut self, root: DraftId, others: &[DraftId]) -> (Boxes, Vec<Boxes>) {
    // The drafts are sorted where they are, one list after another, as a second copy of a large
    // document costs more than the rest of this.
    let mut places = Places {
      of: vec![None; self.drafts.len()],
      len: 0,
    };
    let has_background = self.place(root, &mut places);
    let apart: Vec<(usize, bool)> = others
      .iter()
      .map(|&other| (places.len as usize, self.place(other, &mut places)))
      .collect();
    let listed = places.len as usize;

    self.sort(places);
    self.drafts.truncate(listed);

    let mut others: Vec<Boxes> = apart
      .into_iter()
      .rev()
      .map(|(start, has_background)| {
        list(
          self.drafts.split_off(start),
          has_background,
          TimedSchedule::default(),
        )
      })
      .collect();

    others.reverse();
    let root_boxes = list(self.drafts, has_background, self.timed_windows);
    (root_boxes, others)
  }

  /// Gives `root` and what it holds the next places in document order, with the background of the
  /// canvas after them, and says whether there is one.
  fn place(&mut self, root: DraftId, places: &mut Places) -> bool {
    let start = places.len;
    let mut canvas = None;
    let mut pending = vec![(root, None, 0)];

    while let Some((id, parent, position)) = pending.pop() {
      let Some(place) = places.take(id) else {
        continue;
      };
      let Draft {
        layout_box,
        children,
        canvas_background,
        ..
      } = &mut self.drafts[id.0 as usize];
      let id = BoxId::new((place - start) as usize);
      let first = pending.len();

      layout_box.parent = parent;
      layout_box.position = position;
      layout_box.end = place - start + 1;
      if let Some(background) = *canvas_background {
        canvas = Some((background, id));
      }
      pending.extend(
        (0..)
          .zip(children.iter())
          .map(|(position, &child)| (child, Some(id), position)),
      );
      pending[first..].reverse();
    }

    let Some((background, owner)) = canvas else {
      return false;
    };
    let Some(place) = places.take(background) else {
      return false;
    };
    let layout_box = &mut self[background];

    layout_box.parent = Some(owner);
    layout_box.end = place - start + 1;
    true
  }

  /// Moves each draft to its place, and those without one to the end.
  fn sort(&mut self, Places { of, mut len }: Places) {
    let mut places: Vec<usize> = of
      .into_iter()
      .map(|place| {
        place.unwrap_or_else(|| {
          len += 1;
          len - 1
        }) as usize
      })
      .collect();

    for index in 0..places.len() {
      while places[index] != index {
        let place = places[index];

        self.drafts.swap(index, place);
        places.swap(index, place);
      }
    }
  }
}

/// Where each draft goes in the order of the finished lists.
struct Places {
  of: Vec<Option<u32>>,
  len: u32,
}

impl Places {
  /// The next place, for `id`, none when it has one.
  fn take(&mut self, id: DraftId) -> Option<u32> {
    let of = &mut self.of[id.0 as usize];

    if of.is_some() {
      return None;
    }

    let place = self.len;

    *of = Some(place);
    self.len += 1;
    Some(place)
  }
}

/// The list of `drafts`, which are in document order. The last is the background of the canvas
/// when it `has_background`.
fn list(drafts: Vec<Draft>, has_background: bool, timed_windows: TimedSchedule) -> Boxes {
  let mut own_styles = Vec::with_capacity(drafts.len());
  let mut boxes = Boxes {
    query_exhausted: false,
    has_text_box_trim: false,
    boxes: drafts
      .into_iter()
      .map(|draft| {
        own_styles.push(draft.layout_style);
        draft.layout_box
      })
      .collect(),
    layout_children: Vec::new(),
    layout_styles: Vec::new(),
    canvas_background: None,
    timed_windows,
  };
  let background = has_background.then(|| boxes.boxes.pop()).flatten();

  for index in (1..boxes.boxes.len()).rev() {
    let end = boxes.boxes[index].end;

    if let Some(parent) = boxes.boxes[index].parent {
      let parent = &mut boxes.boxes[usize::from(parent)];

      parent.end = parent.end.max(end);
    }
  }
  boxes.resolve_layout_styles(&own_styles);
  boxes.assign_layout_children();

  if let Some(background) = background {
    boxes.canvas_background = Some(BoxId::new(boxes.boxes.len()));
    boxes.boxes.push(background);
  }
  boxes
}

/// The styles the latest boxes lay out with, which an equal style shares instead of a copy.
#[derive(Default)]
pub(super) struct RecentStyles(VecDeque<u32>);

impl RecentStyles {
  const LEN: usize = 32;

  /// The place in `styles` of `style`, or of an equal one a recent box lays out with.
  pub(super) fn share(&mut self, styles: &mut Vec<LayoutStyle>, style: LayoutStyle) -> u32 {
    // A hit moves to the back, so a style every row repeats stays while rarer ones age out.
    let shared = self
      .0
      .iter()
      .position(|&shared| styles[shared as usize] == style)
      .and_then(|index| self.0.remove(index))
      .unwrap_or_else(|| {
        if self.0.len() == Self::LEN {
          self.0.pop_front();
        }
        styles.push(style);
        styles.len() as u32 - 1
      });

    self.0.push_back(shared);
    shared
  }
}

/// What of a box makes its parent depend on a percentage of the parent's block size.
#[derive(Clone, Copy, Default)]
struct Percentages {
  /// Its own block size or position.
  any: bool,
  /// Its children, when they have such a percentage.
  of_children: bool,
}

impl Percentages {
  fn of(layout_box: &LayoutBox, style: &LayoutStyle) -> Self {
    if style.is_out_of_flow() {
      return Self::default();
    }

    Self {
      any: layout_box.depends_on_percentage_block_size(style)
        || (style.position == Position::Relative
          && (style.inset.top.has_percent() || style.inset.bottom.has_percent())),
      of_children: layout_box.is_inline_span() || layout_box.origin == NodeOrigin::Anonymous,
    }
  }
}

/// The innermost inline spans around a point in inline content that contain out-of-flow boxes.
#[derive(Clone, Copy, Default)]
struct InlineContainers {
  absolute: Option<BoxId>,
  fixed: Option<BoxId>,
}

impl Boxes {
  fn resolve_layout_styles(&mut self, own: &[Option<Rc<LayoutStyle>>]) {
    let mut recent = RecentStyles::default();
    let mut resolved = vec![false; self.boxes.len()];
    let mut percentages = vec![Percentages::default(); self.boxes.len()];
    let border = |border: BoxStrut| Rect {
      left: border.left.to_float(),
      right: border.right.to_float(),
      top: border.top.to_float(),
      bottom: border.bottom.to_float(),
    };

    for index in 0..self.boxes.len() {
      let is_table = self.boxes[index].context.style.base_data.display.is_table();

      // A table around it resolved it.
      if resolved[index] && !is_table {
        continue;
      }

      let mut resolve =
        |boxes: &mut Self, id: BoxId, template: BoxId, adjust: &dyn Fn(&mut LayoutStyle)| {
          let index = usize::from(id);
          if id != template {
            boxes.boxes[index].layout_style = boxes.boxes[usize::from(template)].layout_style;
            percentages[index] = percentages[usize::from(template)];
            resolved[index] = true;
            return;
          }
          let layout_box = &mut boxes.boxes[index];
          boxes.has_text_box_trim |=
            layout_box.context.style.misc3_data.text_box_trim != TextBoxTrim::None;
          let mut style =
            layout_box.layout_style_in(own[index].as_deref(), layout_box.context.zoom());

          percentages[index] = Percentages::of(layout_box, &style);
          adjust(&mut style);
          layout_box.layout_style = recent.share(&mut boxes.layout_styles, style);
          resolved[index] = true;
        };
      let id = BoxId::new(index);

      if !is_table {
        resolve(self, id, id, &|_| {});
        continue;
      }

      let table = TableStructure::of(self.get(id));

      resolve(self, id, id, &|style| {
        if table.borders.is_collapsed {
          style.border = border(table.borders.table_border());
          style.padding = Rect::all(LayoutLength::Fixed(0.0));
        }
      });
      let part = |style: &mut LayoutStyle| {
        style.border = border(BoxStrut::ZERO);
        style.padding = Rect::all(LayoutLength::Fixed(0.0));
      };

      for section in &table.sections {
        resolve(self, section.node, section.node, &part);
        for row in &section.rows {
          resolve(self, row.node, row.template, &part);
          for cell in row.cells.iter() {
            resolve(self, row.instance(cell).node, cell.node, &|style| {
              style.border = border(cell.borders);
              style.size = Size::all(LayoutLength::Auto);
              style.min_size = Size::all(LayoutLength::Auto);
              style.max_size = Size::all(LayoutLength::Auto);
              style.margin = Rect::all(LayoutLength::Fixed(0.0));
            });
          }
        }
      }
      for &column in &table.columns {
        let hide = |style: &mut LayoutStyle| style.display = Display::None;
        let children: Vec<BoxId> = self.get(column).children().map(|child| child.id).collect();

        resolve(self, column, column, &hide);
        for child in children {
          resolve(self, child, child, &hide);
        }
      }
      self.boxes[index].table = Some(Rc::new(table));
    }

    for (index, percentages) in percentages.iter().enumerate().rev() {
      let layout_box = &self.boxes[index];
      let holds = layout_box.has_descendant_that_depends_on_percentage_block_size();

      if let Some(parent) = layout_box.parent
        && (percentages.any || (percentages.of_children && holds))
      {
        self.boxes[usize::from(parent)].flags |= BoxFlags::HOLDS_PERCENTAGE_BLOCK_SIZE;
      }
    }
  }

  /// Finds the children each box lays out, the boxes in lines among them.
  fn assign_layout_children(&mut self) {
    let mut children = Vec::new();

    for index in 0..self.boxes.len() {
      let id = BoxId::new(index);
      let start = self.layout_children.len() as u32;

      let lays_out_inline = self
        .get(id)
        .lays_out_inline(self.get(id).children().map(BoxRef::get));

      if lays_out_inline {
        self.boxes[index].flags |= BoxFlags::INLINE_CHILDREN;
      }
      // Lines hold it, and the block they are in found its children.
      if self.boxes[index].flags.contains(BoxFlags::IN_LINES) {
        continue;
      }

      if lays_out_inline {
        self.assign_inline_content(id);
      } else {
        children.extend(self.get(id).children().map(|child| child.id));

        let display = self.boxes[index].context.style.base_data.display;

        if display.is_flex() || display.is_grid() {
          sort_by_key(&mut children, |&child| {
            self.get(child).context.style.misc3_data.order.0
          });
        }
        for &child in &children {
          self.boxes[usize::from(child)].layout_parent = Some(id);
        }
        self.layout_children.append(&mut children);
      }
      self.boxes[index].layout_children = start..self.layout_children.len() as u32;
    }
  }

  /// Sorts what the lines of `block` hold into text and spans, atomic boxes, and out-of-flow boxes,
  /// the way [`InlineNode::collect_inlines`](crate::layout::inline::inline_node::InlineNode)
  /// walks it.
  fn assign_inline_content(&mut self, block: BoxId) {
    let subtree = self.get(block).subtree();
    let mut spans: Vec<(usize, InlineContainers)> = Vec::new();
    let mut index = subtree.start + 1;

    while index < subtree.end {
      while spans.last().is_some_and(|&(end, _)| end <= index) {
        spans.pop();
      }

      let containers = spans
        .last()
        .map_or_else(Default::default, |&(_, held)| held);
      let id = BoxId::new(index);
      let layout_box = &mut self.boxes[index];
      let end = layout_box.end as usize;

      if layout_box.is_out_of_flow() {
        layout_box.layout_parent = Some(block);
        layout_box.inline_container = match layout_box.context.style.base_data.position {
          Position::Fixed => containers.fixed,
          _ => containers.absolute,
        };
        self.layout_children.push(id);
        index = end;
      } else if layout_box.is_inline_span() {
        layout_box.flags |= BoxFlags::IN_LINES;
        spans.push((
          end,
          InlineContainers {
            absolute: layout_box
              .contains_absolute_as_inline()
              .then_some(id)
              .or(containers.absolute),
            fixed: layout_box
              .contains_fixed_as_inline()
              .then_some(id)
              .or(containers.fixed),
          },
        ));
        index += 1;
      } else {
        layout_box.layout_parent = Some(block);
        layout_box.flags |= BoxFlags::ATOMIC_INLINE;
        index = end;
      }
    }
  }
}
