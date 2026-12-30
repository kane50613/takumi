//! Coverage of an axis-aligned rect, a port of `SkScan::AntiFillRect` (`antifillrect` and
//! `antifilldot8` in `src/core/SkScan_Antihair.cpp`), which `SkDraw::drawRect` uses instead of a
//! path fill whenever the matrix keeps rects rects.

use super::target::Target;

/// The pixels a side crosses in 24.8 fixed point, as a partial one, whole ones and a partial one,
/// and how much of 256 each covers.
fn pixels(start: i32, end: i32) -> ([(i32, i32); 3], [i32; 3]) {
  let (first, last) = (start >> 8, end >> 8);

  if first == (end - 1) >> 8 {
    return ([(first, 1), (0, 0), (0, 0)], [end - start, 0, 0]);
  }

  let (before, after) = (start & 0xFF, end & 0xFF);
  let whole = first + i32::from(before != 0);

  (
    [
      (first, i32::from(before != 0)),
      (whole, last - whole),
      (last, i32::from(after != 0)),
    ],
    [256 - before, 256, after],
  )
}

/// `SkScan::AntiFillRect` of `[left, top, right, bottom]`, clipped to the mask as to the device.
pub(super) fn fill_rect([left, top, right, bottom]: [f32; 4], target: &mut Target) {
  // `SkScalarToFixed` then `SkFixedToFDot8`.
  let to_fdot8 = |value: f32| ((value * 65536.0) as i32).wrapping_add(0x80) >> 8;
  let left = to_fdot8(left.max(0.0));
  let top = to_fdot8(top.max(0.0));
  let right = to_fdot8(right.min(target.size.width as f32));
  let bottom = to_fdot8(bottom.min(target.size.height as f32));

  if left >= right || top >= bottom {
    return;
  }

  let (columns, widths) = pixels(left, right);
  let (rows, mut heights) = pixels(top, bottom);

  // `antifilldot8` takes one off a rect inside one row, and off one inside one column.
  heights[0] -= i32::from(heights[1] == 0);

  target.grid(columns, rows, Target::store, |column, row| {
    if row == 1 {
      (widths[column] - i32::from(widths[1] == 0)).min(255) as u8
    } else if column == 1 {
      heights[row] as u8
    } else {
      ((heights[row] * widths[column]) >> 8) as u8
    }
  });
}
