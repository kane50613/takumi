//! CSS animation timeline inspection, time parsing, and parallel deduplicating frame streaming.

use std::error::Error;

use takumi::prelude::{AnimationTime, Fonts, FromCssStr, Viewport};
use takumi_core::{budget::MAX_FRAMES, style::AnimationSpan};

use crate::{document::Document, input::UsageError, product::Images};

/// Summary of running CSS animations discovered on a document's styled box tree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TimelineSummary {
  /// Latest whole-millisecond end time among finite running animations.
  pub(crate) max_finite_end_ms: Option<u64>,
  /// Longest single full cycle among infinite running animations (`2 * duration` for alternating).
  pub(crate) max_infinite_period_ms: Option<u64>,
  /// Full cycle periods (in milliseconds) of zero-delay infinite running animations.
  pub(crate) infinite_cycles_ms: Vec<u64>,
}

/// Largest millisecond timestamp represented exactly in `f32` (`2^24` ms ≈ 4.6 hours).
const MAX_EXACT_F32_MS: u64 = 1 << 24;

fn gcd(mut a: u64, mut b: u64) -> u64 {
  while b != 0 {
    let r = a % b;
    a = b;
    b = r;
  }
  a
}

fn lcm_bounded(a: u64, b: u64, max: u64) -> Option<u64> {
  if a == 0 || b == 0 {
    return None;
  }
  let g = gcd(a, b);
  (a / g).checked_mul(b).filter(|&v| v <= max)
}

impl TimelineSummary {
  /// Automatic clip length when `--duration` and `--to` are omitted.
  ///
  /// Finite animations govern the clip's end so an accompanying decorative loop does not cut off
  /// or stretch a reveal. Endless-only documents run for one full period of the longest loop.
  pub(crate) fn auto_duration_ms(&self) -> Option<u64> {
    self.max_finite_end_ms.or(self.max_infinite_period_ms)
  }

  /// Default timestamp for still pictures and PDFs when `--at` is omitted.
  ///
  /// Lands at or after the end of every finite animation so fade-in elements are visible as a
  /// visitor sees them, while aligning endless loops back to the start of their period (`0ms` when
  /// no finite animations exist).
  pub(crate) fn settled_time_ms(&self) -> u64 {
    let Some(finite_end) = self.max_finite_end_ms else {
      return 0;
    };
    if self.infinite_cycles_ms.is_empty() {
      return finite_end;
    }

    let mut cycle_lcm: Option<u64> = Some(1);
    for &cycle in &self.infinite_cycles_ms {
      if let Some(current) = cycle_lcm {
        cycle_lcm = lcm_bounded(current, cycle, MAX_EXACT_F32_MS);
      }
    }

    match cycle_lcm {
      Some(lcm) if lcm > 1 => finite_end
        .div_ceil(lcm)
        .checked_mul(lcm)
        .filter(|&t| t <= MAX_EXACT_F32_MS)
        .unwrap_or(finite_end),
      _ => finite_end,
    }
  }
}

/// A resolved `[start_ms, start_ms + duration_ms]` window sampled at `fps`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TimelineWindow {
  pub(crate) start_ms: u64,
  pub(crate) duration_ms: u64,
  pub(crate) fps: u32,
}

impl TimelineWindow {
  /// Resolves `--from`, `--to`, `--duration`, and `--fps` against the document's CSS animations.
  pub(crate) fn resolve(
    from_ms: u64,
    to_ms: Option<u64>,
    duration_ms: Option<u64>,
    fps: u32,
    summary: &TimelineSummary,
  ) -> Result<Self, Box<dyn Error>> {
    let length_ms = match (duration_ms, to_ms) {
      (Some(_), Some(_)) => {
        return Err(UsageError("use either `--duration` or `--to`, not both.".into()).into());
      }
      (Some(duration), None) => duration,
      (None, Some(end)) => {
        if end <= from_ms {
          return Err(
            UsageError(format!(
              "`--to` ({}) must be later than `--from` ({}).",
              format_duration(end),
              format_duration(from_ms)
            ))
            .into(),
          );
        }
        end - from_ms
      }
      (None, None) => {
        let Some(auto_end) = summary.auto_duration_ms() else {
          return Err(
            UsageError(
              "no running CSS animation was found in the document. Pass `--duration`, such as `--duration 3s`, or write a still image."
                .into(),
            )
            .into(),
          );
        };
        if auto_end <= from_ms {
          return Err(
            UsageError(format!(
              "`--from` ({}) is at or past the end of the animation ({}).",
              format_duration(from_ms),
              format_duration(auto_end)
            ))
            .into(),
          );
        }
        auto_end - from_ms
      }
    };

    if length_ms == 0 {
      return Err(UsageError("the animation duration must be longer than 0ms.".into()).into());
    }

    let clamped_fps = fps.clamp(1, 1000);
    let count = length_ms
      .saturating_mul(u64::from(clamped_fps))
      .div_ceil(1000);
    if count == 0 {
      return Err(UsageError("the animation has no frames to render.".into()).into());
    }
    if count > MAX_FRAMES {
      return Err(
        UsageError(format!(
          "the animation has {count} frames, over the limit of {MAX_FRAMES}. Lower `--fps` or shorten `--duration`."
        ))
        .into(),
      );
    }

    Ok(Self {
      start_ms: from_ms,
      duration_ms: length_ms,
      fps: clamped_fps,
    })
  }
}

/// Parses a non-negative CSS `<time>` value such as `1.5s` or `500ms` into milliseconds.
pub(crate) fn parse_time(value: &str) -> Result<u64, String> {
  let trimmed = value.trim();
  let parsed = AnimationTime::from_css_str(trimmed).map_err(|_| {
    format!("`{value}` is not a time. Use a CSS time with a unit, such as `1.5s` or `500ms`.")
  })?;

  let ms = match parsed {
    AnimationTime::Milliseconds(ms) => f64::from(ms),
    AnimationTime::Seconds(seconds) => f64::from(seconds) * 1000.0,
    AnimationTime::Math(_) => {
      return Err(format!(
        "`{value}` uses a math expression; pass a plain time such as `1.5s` or `500ms`."
      ));
    }
  };

  if !ms.is_finite() || ms < 0.0 {
    return Err(format!(
      "`{value}` must be 0 or longer, such as `0s`, `500ms`, or `1.5s`."
    ));
  }
  if ms > f64::from(u32::MAX) {
    return Err(format!("`{value}` is too long."));
  }

  Ok(ms.round() as u64)
}

/// Parses a strictly positive CSS `<time>` value into milliseconds.
pub(crate) fn parse_positive_time(value: &str) -> Result<u64, String> {
  let ms = parse_time(value)?;
  if ms == 0 {
    return Err(format!("`{value}` must be longer than 0ms."));
  }
  Ok(ms)
}

/// Formats milliseconds as a compact human-readable duration (`0s`, `250ms`, `1.5s`, `10s`).
pub(crate) fn format_duration(ms: u64) -> String {
  if ms == 0 {
    return "0s".to_owned();
  }
  if ms < 1000 {
    return format!("{ms}ms");
  }
  if ms.is_multiple_of(1000) {
    return format!("{}s", ms / 1000);
  }
  let raw = format!("{:.2}", ms as f64 / 1000.0);
  let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
  format!("{trimmed}s")
}

/// Resolves the document's styled tree once and summarizes every running CSS animation.
pub(crate) fn inspect_timeline(
  document: &Document,
  viewport: Viewport,
  fonts: &Fonts,
  images: &Images,
) -> TimelineSummary {
  let options = document.render_options(viewport, fonts, images.clone());
  let boxes = options.into_render_tree();
  let mut summary = TimelineSummary::default();

  let canvas_iter = boxes.root().canvas_background().into_iter();
  for box_ref in canvas_iter.chain(boxes.root().descendants()) {
    for span in box_ref.context.animation_spans() {
      match span {
        AnimationSpan::Static => {}
        AnimationSpan::Finite { end_ms, .. } => {
          summary.max_finite_end_ms = Some(
            summary
              .max_finite_end_ms
              .map_or(end_ms, |cur| cur.max(end_ms)),
          );
        }
        AnimationSpan::Infinite {
          start_ms,
          cycle_ms,
          aligned,
        } => {
          if aligned && cycle_ms > 0 {
            summary.infinite_cycles_ms.push(cycle_ms);
          }
          let period = start_ms.saturating_add(cycle_ms).min(u64::from(u32::MAX));
          summary.max_infinite_period_ms = Some(
            summary
              .max_infinite_period_ms
              .map_or(period, |cur| cur.max(period)),
          );
        }
      }
    }
  }

  summary
}

/// Returns the default settled timestamp for still images and PDFs.
pub(crate) fn settled_time_ms(
  document: &Document,
  viewport: Viewport,
  fonts: &Fonts,
  images: &Images,
) -> u64 {
  inspect_timeline(document, viewport, fonts, images).settled_time_ms()
}

/// Shared state for rendering frames of an animated document across one resolved timeline window.
pub(crate) struct AnimationJob<'a> {
  pub(crate) document: &'a Document,
  pub(crate) viewport: Viewport,
  pub(crate) fonts: &'a Fonts,
  pub(crate) images: &'a Images,
  pub(crate) window: TimelineWindow,
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn parses_css_times_and_rejects_invalid_values() {
    assert_eq!(parse_time("0s").unwrap(), 0);
    assert_eq!(parse_time("0ms").unwrap(), 0);
    assert_eq!(parse_time("500ms").unwrap(), 500);
    assert_eq!(parse_time("1.5s").unwrap(), 1500);
    assert_eq!(parse_positive_time("250ms").unwrap(), 250);

    assert!(parse_time("1.5").is_err());
    assert!(parse_time("-1s").is_err());
    assert!(parse_time("abc").is_err());
    assert!(parse_positive_time("0s").is_err());
  }

  #[test]
  fn formats_durations() {
    assert_eq!(format_duration(0), "0s");
    assert_eq!(format_duration(250), "250ms");
    assert_eq!(format_duration(1000), "1s");
    assert_eq!(format_duration(1500), "1.5s");
    assert_eq!(format_duration(2750), "2.75s");
  }

  #[test]
  fn auto_duration_prefers_finite_end_and_falls_back_to_infinite_period() {
    let both = TimelineSummary {
      max_finite_end_ms: Some(2600),
      max_infinite_period_ms: Some(1000),
      infinite_cycles_ms: vec![1000],
    };
    assert_eq!(both.auto_duration_ms(), Some(2600));
    assert_eq!(both.settled_time_ms(), 3000);

    let infinite_only = TimelineSummary {
      max_finite_end_ms: None,
      max_infinite_period_ms: Some(2000),
      infinite_cycles_ms: vec![2000],
    };
    assert_eq!(infinite_only.auto_duration_ms(), Some(2000));
    assert_eq!(infinite_only.settled_time_ms(), 0);

    let finite_only = TimelineSummary {
      max_finite_end_ms: Some(800),
      max_infinite_period_ms: None,
      infinite_cycles_ms: vec![],
    };
    assert_eq!(finite_only.settled_time_ms(), 800);

    let none = TimelineSummary::default();
    assert_eq!(none.auto_duration_ms(), None);
    assert_eq!(none.settled_time_ms(), 0);
  }
}
