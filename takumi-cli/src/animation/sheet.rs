//! Contact sheet rendering: samples evenly spaced frames and arranges them into one labeled grid.

use std::{collections::HashMap, error::Error, sync::Arc};

use takumi::{
  parse_html,
  prelude::{
    Bitmap, FontResource, Fonts, FromHtmlOptions, ImageSource, RenderOptions, StyleSheet, Viewport,
  },
  unstable::raster::render,
};
use takumi_core::resources::image_buffer::ImageBuffer;

use crate::{
  animation::timeline::{AnimationJob, TimelineWindow, format_duration, format_timestamp},
  input::DEFAULT_FONT,
};

/// Minimum and maximum frame counts accepted by `--sheet`.
pub(crate) const MIN_SHEET_COUNT: u32 = 2;
pub(crate) const MAX_SHEET_COUNT: u32 = 64;

/// Computes `count` evenly spaced timestamps across `[window.start_ms, window.start_ms + window.duration_ms]`
/// inclusive so both the first and final instants appear on the sheet.
pub(crate) fn sample_times(window: TimelineWindow, count: u32) -> Vec<u64> {
  let count = count.clamp(MIN_SHEET_COUNT, MAX_SHEET_COUNT);
  let last = u64::from(count - 1);
  (0..count)
    .map(|index| window.start_ms + window.duration_ms * u64::from(index) / last)
    .collect()
}

/// Renders `count` evenly spaced frames in parallel and lays them out as a single labeled contact
/// sheet bitmap using takumi itself.
pub(crate) fn render_contact_sheet(
  job: &AnimationJob<'_>,
  count: u32,
) -> Result<Bitmap, Box<dyn Error>> {
  let times = sample_times(job.window, count);
  let frames = job.render_at_times(&times)?;
  let Some(first) = frames.first() else {
    return Err("contact sheet had no frames to render".into());
  };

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

  let mut sheet_images: HashMap<Arc<str>, ImageSource> = HashMap::with_capacity(frames.len());
  let mut cells_html = String::new();

  for (index, (frame, &time_ms)) in frames.into_iter().zip(&times).enumerate() {
    let key: Arc<str> = Arc::from(format!("frame-{index}"));
    let raw = match Arc::try_unwrap(frame) {
      Ok(bitmap) => bitmap.into_raw(),
      Err(shared) => shared.as_raw().to_vec(),
    };
    let buffer = ImageBuffer::from_rgba_bytes(raw, src_w, src_h)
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
  use crate::animation::timeline::TimelineSummary;

  #[test]
  fn sample_times_span_window_inclusively() {
    let window =
      TimelineWindow::resolve(1000, Some(4000), None, 30, &TimelineSummary::default()).unwrap();
    assert_eq!(sample_times(window, 4), vec![1000, 2000, 3000, 4000]);
    assert_eq!(sample_times(window, 9).first().copied(), Some(1000));
    assert_eq!(sample_times(window, 9).last().copied(), Some(4000));
  }
}
