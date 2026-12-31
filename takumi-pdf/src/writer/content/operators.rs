use std::ops::{Deref, DerefMut};

use pdf_writer::{Buf, Content};

/// Two edges this close, in the units of the page, are one: far less than a viewer can show.
const TOUCHING: f32 = 0.005;

/// A filled rectangle as `re` takes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct FilledRect {
  pub(super) x: f32,
  pub(super) y: f32,
  pub(super) w: f32,
  pub(super) h: f32,
}

impl FilledRect {
  /// Both as one, when they are as tall as each other and stand side by side.
  fn beside(self, other: Self) -> Option<Self> {
    let touches = |a: f32, b: f32| (a - b).abs() <= TOUCHING;
    if self.w <= 0.0 || other.w <= 0.0 || !touches(self.y, other.y) || !touches(self.h, other.h) {
      return None;
    }
    let (left, right) = if touches(self.x + self.w, other.x) {
      (self, other)
    } else if touches(other.x + other.w, self.x) {
      (other, self)
    } else {
      return None;
    };
    Some(Self {
      x: left.x,
      w: right.x + right.w - left.x,
      ..self
    })
  }
}

/// A content stream whose last operators can still change: a rectangle grows by the one beside it,
/// and an artifact goes on in the next. Any other operator writes them out first, since it needs
/// the stream mutably.
pub(super) struct Operators {
  content: Content,
  rect: Option<FilledRect>,
  ends_artifact: bool,
  text_line: Option<f32>,
}

impl Operators {
  pub(super) fn new(content: Content) -> Self {
    Self {
      content,
      rect: None,
      ends_artifact: false,
      text_line: None,
    }
  }

  pub(super) fn fill_rect(&mut self, rect: FilledRect) {
    if !self.ends_artifact
      && let Some(last) = &mut self.rect
      && let Some(both) = last.beside(rect)
    {
      *last = both;
      return;
    }
    self.write_pending();
    self.rect = Some(rect);
  }

  pub(super) fn begin_run(&mut self, baseline: f32) {
    if !self.ends_artifact && self.text_line == Some(baseline) {
      self.text_line = None;
    } else {
      self.write_pending();
      self.content.begin_text();
    }
  }

  pub(super) fn end_run(&mut self, baseline: f32) {
    self.text_line = Some(baseline);
  }

  pub(super) fn end_artifact(&mut self) {
    self.ends_artifact = true;
  }

  /// Whether the artifact that just ended goes on instead.
  pub(super) fn resume_artifact(&mut self) -> bool {
    std::mem::take(&mut self.ends_artifact)
  }

  pub(super) fn finish(mut self) -> Buf {
    self.write_pending();
    self.content.finish()
  }

  fn write_pending(&mut self) {
    if self.text_line.take().is_some() {
      self.content.end_text();
    }
    if let Some(FilledRect { x, y, w, h }) = self.rect.take() {
      self.content.rect(x, y, w, h);
      self.content.fill_nonzero();
    }
    if self.resume_artifact() {
      self.content.end_marked_content();
    }
  }
}

impl Deref for Operators {
  type Target = Content;

  fn deref(&self) -> &Content {
    &self.content
  }
}

impl DerefMut for Operators {
  fn deref_mut(&mut self) -> &mut Content {
    self.write_pending();
    &mut self.content
  }
}

#[cfg(test)]
mod tests {
  use pdf_writer::{Name, Settings};

  use super::*;

  fn rect(x: f32, w: f32) -> FilledRect {
    FilledRect {
      x,
      y: 0.0,
      w,
      h: 5.0,
    }
  }

  fn written(draw: impl FnOnce(&mut Operators)) -> String {
    let mut operators = Operators::new(Content::with_settings(Settings { pretty: false }));
    draw(&mut operators);
    String::from_utf8(operators.finish().into_vec()).unwrap()
  }

  #[test]
  fn cells_of_one_row_are_one_rectangle_in_either_direction() {
    let row = written(|o| o.fill_rect(rect(0.0, 30.0)));
    for order in [[0.0, 10.0, 20.0], [20.0, 10.0, 0.0]] {
      assert_eq!(
        written(|o| {
          for x in order {
            assert!(x == order[0] || o.resume_artifact());
            o.fill_rect(rect(x, 10.0));
            o.end_artifact();
          }
          assert!(o.resume_artifact());
        }),
        row
      );
    }
  }

  #[test]
  fn a_gap_or_an_operator_between_keeps_two_rectangles() {
    let two = |gap: f32| {
      written(|o| {
        o.fill_rect(rect(0.0, 10.0));
        o.fill_rect(rect(10.0 + gap, 10.0));
      })
    };
    assert_eq!(two(1.0).matches("re").count(), 2);
    assert_eq!(two(0.0).matches("re").count(), 1);

    let colored = written(|o| {
      o.fill_rect(rect(0.0, 10.0));
      o.set_fill_gray(0.5);
      o.fill_rect(rect(10.0, 10.0));
    });
    assert_eq!(colored.matches("re").count(), 2);
  }

  #[test]
  fn only_adjacent_runs_on_the_same_line_share_a_text_object() {
    let text = written(|o| {
      for baseline in [1.0, 1.0, 2.0] {
        o.begin_run(baseline);
        o.end_run(baseline);
      }
      o.fill_rect(rect(0.0, 10.0));
      o.begin_run(2.0);
      o.end_run(2.0);
    });
    assert_eq!(text.matches("BT").count(), 3);
    assert_eq!(text.matches("ET").count(), 3);
    assert!(text.find("ET").unwrap() < text.find("re").unwrap());
  }

  #[test]
  fn an_artifact_ends_before_the_next_operator() {
    let text = written(|o| {
      o.begin_marked_content(Name(b"Artifact"));
      o.fill_rect(rect(0.0, 10.0));
      o.end_artifact();
      o.begin_text();
    });
    let at = |s: &str| text.find(s).unwrap();
    assert!(at("re") < at("EMC") && at("EMC") < at("BT"));
  }
}
