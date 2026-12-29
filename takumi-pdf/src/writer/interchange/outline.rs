//! The outline is a forest of closed headings. Only immediate children count as visible.
use crate::writer::{interactive::destination::XyzDestination, serialize::SerializeContext};
use pdf_writer::{Finish, Name, Ref, TextStr};

pub(crate) type Outline = Vec<OutlineNode>;
pub(crate) struct OutlineNode {
  pub(crate) text: String,
  pub(crate) destination: XyzDestination,
  pub(crate) children: Outline,
}

pub(crate) fn write(sc: &mut SerializeContext, root: Ref, headings: Outline) {
  let mut chunk = sc.new_chunk();
  let mut outline = chunk.outline(root);
  if let Some((first, last, count)) = children(sc, root, headings) {
    outline.first(first).last(last).count(count);
  }
  outline.finish();
  sc.output.object(chunk);
}

fn children(sc: &mut SerializeContext, parent: Ref, headings: Outline) -> Option<(Ref, Ref, i32)> {
  if headings.is_empty() {
    return None;
  }
  let count = i32::try_from(headings.len()).unwrap_or(i32::MAX);
  let first = sc.new_ref();
  let mut current = first;
  let mut previous = None;
  let mut iter = headings.into_iter();
  while let Some(heading) = iter.next() {
    let next = (iter.len() != 0).then(|| sc.new_ref());
    let nested = children(sc, current, heading.children);
    let mut chunk = sc.new_chunk();
    let mut item = chunk.outline_item(current);
    item.parent(parent);
    if let Some(id) = next {
      item.next(id);
    }
    if let Some(id) = previous {
      item.prev(id);
    }
    if let Some((start, end, n)) = nested {
      item.first(start).last(end).count(-n);
    }
    item.title(TextStr(&heading.text)).pair(
      Name(b"Dest"),
      sc.register_xyz_destination(heading.destination),
    );
    item.finish();
    sc.output.object(chunk);
    previous = Some(current);
    if let Some(id) = next {
      current = id;
    }
  }
  Some((first, current, count))
}
