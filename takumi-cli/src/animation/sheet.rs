//! Contact sheet rendering: samples evenly spaced frames and arranges them into one labeled grid.

use std::{collections::HashMap, error::Error, num::NonZeroU64, sync::Arc};

use takumi::{
  parse_html,
  prelude::{
    Bitmap, FontResource, Fonts, FromHtmlOptions, ImageSource, RenderOptions, StyleSheet, Viewport,
  },
  unstable::raster::render,
};
use takumi_core::resources::image_buffer::ImageBuffer;

use crate::{
  animation::timeline::{
    AnimationJob, TimelineSummary, TimelineWindow, format_duration, format_timestamp,
  },
  input::DEFAULT_FONT,
};

/// Minimum and maximum frame counts accepted by `--sheet`.
pub(crate) const MIN_SHEET_COUNT: u32 = 2;
pub(crate) const MAX_SHEET_COUNT: u32 = 64;

struct SheetThumb {
  width: u32,
  height: u32,
  rgba: Vec<u8>,
}

/// Downscales `bitmap` on the calling worker thread to fit inside `(max_w, max_h)` while keeping
/// its own aspect ratio, dropping the full-resolution buffer before the thumbnail is retained.
fn downscale_to_fit(bitmap: Bitmap, max_w: u32, max_h: u32) -> SheetThumb {
  let src_w = bitmap.width();
  let src_h = bitmap.height();
  if src_w == 0 || src_h == 0 || (src_w <= max_w && src_h <= max_h) {
    return SheetThumb {
      width: src_w,
      height: src_h,
      rgba: bitmap.into_raw(),
    };
  }

  let (dst_w, dst_h) = if u64::from(src_w) * u64::from(max_h) >= u64::from(src_h) * u64::from(max_w)
  {
    let w = max_w.max(1);
    let h =
      ((u64::from(src_h) * u64::from(w) + u64::from(src_w) / 2) / u64::from(src_w)).max(1) as u32;
    (w, h.min(max_h.max(1)))
  } else {
    let h = max_h.max(1);
    let w =
      ((u64::from(src_w) * u64::from(h) + u64::from(src_h) / 2) / u64::from(src_h)).max(1) as u32;
    (w.min(max_w.max(1)), h)
  };

  let src = bitmap.as_raw();
  let sw = src_w as usize;
  let sh = src_h as usize;
  let dw = dst_w as usize;
  let dh = dst_h as usize;
  let mut rgba = vec![0_u8; dw * dh * 4];

  for dy in 0..dh {
    let y0 = (dy * sh) / dh;
    let y1 = (((dy + 1) * sh) / dh).max(y0 + 1).min(sh);
    for dx in 0..dw {
      let x0 = (dx * sw) / dw;
      let x1 = (((dx + 1) * sw) / dw).max(x0 + 1).min(sw);
      let mut sum_r: u64 = 0;
      let mut sum_g: u64 = 0;
      let mut sum_b: u64 = 0;
      let mut sum_a: u64 = 0;
      let count = ((x1 - x0) * (y1 - y0)) as u64;

      for sy in y0..y1 {
        let row = sy * sw * 4;
        for sx in x0..x1 {
          let i = row + sx * 4;
          let a = u64::from(src[i + 3]);
          sum_a += a;
          sum_r += u64::from(src[i]) * a;
          sum_g += u64::from(src[i + 1]) * a;
          sum_b += u64::from(src[i + 2]) * a;
        }
      }

      let out = (dy * dw + dx) * 4;
      let out_a = ((sum_a + count / 2) / count) as u8;
      if let Some(alpha_sum) = NonZeroU64::new(sum_a) {
        let half = sum_a / 2;
        rgba[out] = ((sum_r + half) / alpha_sum) as u8;
        rgba[out + 1] = ((sum_g + half) / alpha_sum) as u8;
        rgba[out + 2] = ((sum_b + half) / alpha_sum) as u8;
      }
      rgba[out + 3] = out_a;
    }
  }

  SheetThumb {
    width: dst_w,
    height: dst_h,
    rgba,
  }
}

/// Computes `count` evenly spaced timestamps across `[window.start_ms, window.start_ms + window.duration_ms]`
/// inclusive so both the first and final instants appear on the sheet.
pub(crate) fn sample_times(window: TimelineWindow, count: u32) -> Vec<u64> {
  let count = count.clamp(MIN_SHEET_COUNT, MAX_SHEET_COUNT);
  let last = u64::from(count - 1);
  (0..count)
    .map(|index| window.start_ms + window.duration_ms * u64::from(index) / last)
    .collect()
}

/// Timestamps rendered for contact-sheet tiles; steps back 1 ms only when a timed element sets the
/// window endpoint so ordinary animations keep their inclusive end frame.
pub(crate) fn render_sample_times(
  window: TimelineWindow,
  summary: &TimelineSummary,
  times: &[u64],
) -> Vec<u64> {
  let window_end = window.start_ms.saturating_add(window.duration_ms);
  let step_back_end = summary.max_timed_end_ms == Some(window_end) && window_end > window.start_ms;
  times
    .iter()
    .map(|&time_ms| {
      if step_back_end && time_ms == window_end {
        time_ms - 1
      } else {
        time_ms
      }
    })
    .collect()
}

/// Renders `count` evenly spaced frames in parallel, scaling each down to thumbnail size on its
/// worker thread, and lays them out as a single labeled contact sheet bitmap using takumi itself.
pub(crate) fn render_contact_sheet(
  job: &AnimationJob<'_>,
  count: u32,
) -> Result<Bitmap, Box<dyn Error>> {
  let times = sample_times(job.window, count);
  let render_times = render_sample_times(job.window, &job.summary, &times);
  let Some((&first_time, rest_times)) = render_times.split_first() else {
    return Err("contact sheet had no frames to render".into());
  };

  let first = job.render_frame(first_time)?;
  let src_w = first.width().max(1);
  let src_h = first.height().max(1);
  let columns: u32 = if times.len() <= 4 {
    times.len() as u32
  } else if times.len() <= 9 {
    3
  } else {
    4
  };
  let rows = (times.len() as u32).div_ceil(columns);

  let pad: u32 = 24;
  let gap: u32 = 16;
  let header_h: u32 = 44;
  let label_h: u32 = 30;
  let target_tile_w: u32 = if columns <= 3 { 480 } else { 380 };
  let tile_w = target_tile_w.min(src_w.max(240));
  let tile_h = ((u64::from(tile_w) * u64::from(src_h)) / u64::from(src_w)).clamp(80, 720) as u32;

  let sheet_w = pad * 2 + columns * tile_w + (columns.saturating_sub(1)) * gap;
  let card_h = tile_h + label_h;
  let sheet_h = pad * 2 + header_h + rows * card_h + (rows.saturating_sub(1)) * gap;

  let first_thumb = downscale_to_fit(first, tile_w, tile_h);
  let rest_thumbs = job.render_at_times_with(rest_times, |bitmap| {
    downscale_to_fit(bitmap, tile_w, tile_h)
  })?;
  let mut thumbs = Vec::with_capacity(times.len());
  thumbs.push(first_thumb);
  thumbs.extend(rest_thumbs);

  let mut sheet_images: HashMap<Arc<str>, ImageSource> = HashMap::with_capacity(thumbs.len());
  let mut cells_html = String::new();

  for (index, (thumb, &time_ms)) in thumbs.into_iter().zip(&times).enumerate() {
    let key: Arc<str> = Arc::from(format!("frame-{index}"));
    let buffer = ImageBuffer::from_rgba_bytes(thumb.rgba, thumb.width, thumb.height)
      .ok_or("failed to build image buffer for contact sheet frame")?;
    sheet_images.insert(Arc::clone(&key), ImageSource::from(buffer));

    let label = format_timestamp(time_ms);
    let frame_num = index + 1;
    cells_html.push_str(&format!(
      "<div class=\"cell\"><div class=\"thumb\"><img src=\"frame-{index}\" /></div><div class=\"meta\"><span class=\"time\">{label}</span><span class=\"idx\">#{frame_num}</span></div></div>"
    ));
  }

  let range_text = if job.window.start_ms > 0 {
    format!(
      "{}..{} ({})",
      format_duration(job.window.start_ms),
      format_duration(job.window.start_ms + job.window.duration_ms),
      format_duration(job.window.duration_ms)
    )
  } else {
    format_duration(job.window.duration_ms)
  };
  let summary_text = format!(
    "{src_w} × {src_h} · {range_text} · {} fps · {} frames",
    job.window.fps,
    times.len()
  );

  let html = format!(
    r#"<!doctype html>
<html>
<head>
<style>
  * {{ box-sizing: border-box; margin: 0; padding: 0; }}
  body {{
    width: {sheet_w}px;
    height: {sheet_h}px;
    padding: {pad}px;
    background: #111318;
    color: #e5e9f0;
    font-family: Geist, sans-serif;
    display: flex;
    flex-direction: column;
  }}
  header {{
    height: {header_h}px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding-bottom: 14px;
    font-size: 16px;
    color: #a9b3c4;
  }}
  .title {{
    color: #f3f6fb;
    font-weight: 600;
  }}
  .grid {{
    display: grid;
    grid-template-columns: repeat({columns}, {tile_w}px);
    gap: {gap}px;
  }}
  .cell {{
    width: {tile_w}px;
    height: {card_h}px;
    background: #191d26;
    border: 1px solid #2b3240;
    border-radius: 8px;
    overflow: hidden;
    display: flex;
    flex-direction: column;
  }}
  .thumb {{
    width: {tile_w}px;
    height: {tile_h}px;
    background-color: #202530;
    background-image:
      linear-gradient(45deg, #2a303e 25%, transparent 25%),
      linear-gradient(-45deg, #2a303e 25%, transparent 25%),
      linear-gradient(45deg, transparent 75%, #2a303e 75%),
      linear-gradient(-45deg, transparent 75%, #2a303e 75%);
    background-size: 16px 16px;
    background-position: 0 0, 0 8px, 8px -8px, -8px 0;
    display: flex;
    align-items: center;
    justify-content: center;
  }}
  .thumb img {{
    width: {tile_w}px;
    height: {tile_h}px;
    object-fit: contain;
  }}
  .meta {{
    height: {label_h}px;
    padding: 0 10px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 13px;
    font-variant-numeric: tabular-nums;
  }}
  .time {{
    color: #f1f5f9;
    font-weight: 600;
  }}
  .idx {{
    color: #828ea3;
  }}
</style>
</head>
<body>
  <header>
    <span class="title">Animation sheet</span>
    <span>{summary_text}</span>
  </header>
  <div class="grid">{cells_html}</div>
</body>
</html>"#
  );

  let parsed = parse_html(&html, FromHtmlOptions::builder().document(true).build())?;
  let stylesheet = Arc::new(StyleSheet::parse_owned_list_loosy(parsed.css));
  let mut sheet_fonts = Fonts::default();
  sheet_fonts.register(FontResource::new(DEFAULT_FONT))?;

  let options = RenderOptions::builder()
    .viewport(Viewport::new((sheet_w, sheet_h)))
    .fonts(&sheet_fonts)
    .node(parsed.node)
    .images(sheet_images)
    .stylesheet(stylesheet)
    .build();

  Ok(render(options)?)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn render_sample_times_only_steps_back_when_timed_element_ends_window() {
    let timed_ends_earlier = TimelineSummary {
      max_finite_end_ms: Some(1000),
      max_timed_end_ms: Some(100),
      has_timed_elements: true,
      ..TimelineSummary::default()
    };
    let window = TimelineWindow::resolve(0, None, None, 30, &timed_ends_earlier).unwrap();
    let times = sample_times(window, 3);
    assert_eq!(
      render_sample_times(window, &timed_ends_earlier, &times),
      vec![0, 500, 1000]
    );

    let timed_sets_end = TimelineSummary {
      max_finite_end_ms: Some(1000),
      max_timed_end_ms: Some(1000),
      has_timed_elements: true,
      ..TimelineSummary::default()
    };
    let timed_window = TimelineWindow::resolve(0, None, None, 30, &timed_sets_end).unwrap();
    let timed_times = sample_times(timed_window, 3);
    assert_eq!(
      render_sample_times(timed_window, &timed_sets_end, &timed_times),
      vec![0, 500, 999]
    );
  }

  #[test]
  fn sample_times_span_window_inclusively() {
    let window =
      TimelineWindow::resolve(1000, Some(4000), None, 30, &TimelineSummary::default()).unwrap();
    assert_eq!(sample_times(window, 4), vec![1000, 2000, 3000, 4000]);
    assert_eq!(sample_times(window, 9).first().copied(), Some(1000));
    assert_eq!(sample_times(window, 9).last().copied(), Some(4000));
  }

  #[test]
  fn downscale_to_fit_preserves_aspect_handles_alpha_and_skips_upscale() {
    let small = Bitmap::from_raw(4, 2, [10, 20, 30, 255].repeat(8)).unwrap();
    let kept = downscale_to_fit(small, 100, 100);
    assert_eq!((kept.width, kept.height), (4, 2));
    assert_eq!(kept.rgba.len(), 32);

    let mut raw = Vec::with_capacity(4 * 2 * 4);
    for _ in 0..2 {
      raw.extend_from_slice(&[200, 0, 0, 255, 200, 0, 0, 255, 0, 200, 0, 0, 0, 200, 0, 0]);
    }
    let big = Bitmap::from_raw(4, 2, raw).unwrap();
    let scaled = downscale_to_fit(big, 2, 1);
    assert_eq!((scaled.width, scaled.height), (2, 1));
    assert_eq!(&scaled.rgba[0..4], &[200, 0, 0, 255]);
    assert_eq!(&scaled.rgba[4..8], &[0, 0, 0, 0]);
  }
}
