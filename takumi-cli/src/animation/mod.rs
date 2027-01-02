//! Animation rendering for built-in formats (GIF, APNG, WebP), `ffmpeg`-backed video
//! (MP4, WebM, MOV), and labeled contact sheets (`--sheet`).

pub(crate) mod ffmpeg;
pub(crate) mod sheet;
pub(crate) mod timeline;

use std::{
  borrow::Cow,
  error::Error,
  fs::File,
  io::{self, BufWriter, IsTerminal, Write},
  path::Path,
  sync::Arc,
  time::{Duration, Instant},
};

use takumi::{
  prelude::{
    AnimatedGifOptions, AnimatedPngOptions, AnimatedWebpOptions, AnimationFormat, AnimationFrame,
    Bitmap, SequentialScene, Viewport,
  },
  unstable::raster::write_animation,
  write_animated_gif, write_animated_png, write_animated_webp,
};

use crate::{
  animation::{
    ffmpeg::{VideoFormat, encode_video},
    sheet::{MAX_SHEET_COUNT, MIN_SHEET_COUNT, render_contact_sheet},
    timeline::{AnimationJob, TimelineWindow, inspect_timeline},
  },
  input::{OutputArgs, UsageError},
  logger::{Logger, print},
  product::{Loaded, report_written},
};

/// Default frame rate for animated images and video.
pub(crate) const DEFAULT_FPS: u32 = 30;

/// Parses the optional frame count for `--sheet`.
pub(crate) fn parse_sheet_count(value: &str) -> Result<u32, String> {
  let count: u32 = value.parse().map_err(|_| {
    format!(
      "`{value}` is not a contact sheet frame count. Use a whole number between {MIN_SHEET_COUNT} and {MAX_SHEET_COUNT}."
    )
  })?;
  if !(MIN_SHEET_COUNT..=MAX_SHEET_COUNT).contains(&count) {
    return Err(format!(
      "`--sheet {count}` is out of range. Use between {MIN_SHEET_COUNT} and {MAX_SHEET_COUNT} frames."
    ));
  }
  Ok(count)
}

/// Animation options shared across animated formats, video, and contact sheets.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct AnimationOptions {
  pub(crate) fps: Option<u32>,
  pub(crate) duration_ms: Option<u64>,
  pub(crate) from_ms: Option<u64>,
  pub(crate) to_ms: Option<u64>,
  pub(crate) quality: Option<u8>,
}

impl AnimationOptions {
  /// Returns `true` when any timeline flag (`--fps`, `--duration`, `--from`, `--to`) was passed.
  pub(crate) fn has_timeline_flags(self) -> bool {
    self.fps.is_some()
      || self.duration_ms.is_some()
      || self.from_ms.is_some()
      || self.to_ms.is_some()
  }

  /// Resolved frame rate (default 30 fps).
  pub(crate) fn resolved_fps(self) -> u32 {
    self.fps.unwrap_or(DEFAULT_FPS)
  }

  /// Resolved timeline start in milliseconds (default 0).
  pub(crate) fn resolved_from_ms(self) -> u64 {
    self.from_ms.unwrap_or(0)
  }
}

/// Built-in animated image formats written without external tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BuiltinAnimationFormat {
  Gif,
  Apng,
  Webp,
}

impl BuiltinAnimationFormat {
  fn into_animation_format(self, quality: Option<u8>) -> AnimationFormat {
    match self {
      Self::Gif => AnimationFormat::Gif(AnimatedGifOptions::default()),
      Self::Apng => AnimationFormat::Apng(AnimatedPngOptions::default()),
      Self::Webp => AnimationFormat::WebP(webp_options(quality)),
    }
  }

  pub(crate) const fn name(self) -> &'static str {
    match self {
      Self::Gif => "gif",
      Self::Apng => "apng",
      Self::Webp => "webp",
    }
  }

  const fn min_delay_ms(self) -> u32 {
    match self {
      Self::Gif => 20,
      Self::Apng | Self::Webp => 1,
    }
  }
}

fn webp_options(quality: Option<u8>) -> AnimatedWebpOptions {
  match quality {
    Some(quality) => AnimatedWebpOptions::builder()
      .lossless(false)
      .quality(quality)
      .build(),
    None => AnimatedWebpOptions::default(),
  }
}

/// Animated output format routed through [`render_animation_output`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnimationOutput {
  Builtin(BuiltinAnimationFormat),
  Video(VideoFormat),
}

/// Throttled single-line progress reporter on stderr when attached to a terminal.
pub(crate) struct Progress {
  interactive: bool,
  started: Instant,
  last_print: Option<Instant>,
  printed: bool,
}

impl Progress {
  pub(crate) fn new() -> Self {
    let interactive = !Logger::is_quiet() && io::stderr().is_terminal();
    Self {
      interactive,
      started: Instant::now(),
      last_print: None,
      printed: false,
    }
  }

  pub(crate) fn update(&mut self, completed: u32, total: u32) {
    if !self.interactive {
      return;
    }
    let now = Instant::now();
    let should_print = match self.last_print {
      None => now.duration_since(self.started) >= Duration::from_millis(250),
      Some(last) => completed == total || now.duration_since(last) >= Duration::from_millis(120),
    };
    if !should_print {
      return;
    }
    self.last_print = Some(now);
    self.printed = true;
    let elapsed = now.duration_since(self.started).as_secs_f64();
    let rate = if elapsed > 0.0 {
      f64::from(completed) / elapsed
    } else {
      0.0
    };
    let _ = write!(
      io::stderr(),
      "\rrendering {completed}/{total} frames ({rate:.1} fps)..."
    );
    let _ = io::stderr().flush();
  }

  pub(crate) fn clear(&mut self) {
    if self.printed {
      let _ = write!(io::stderr(), "\r\x1b[2K");
      let _ = io::stderr().flush();
      self.printed = false;
    }
  }
}

/// Formats animation dimensions, duration, and frame rate for [`report_written`].
pub(crate) fn format_animation_detail(size: Option<(u32, u32)>, window: TimelineWindow) -> String {
  let timing = format!(
    "{:.1} s at {} fps",
    window.duration_ms as f64 / 1000.0,
    window.fps
  );
  match size {
    Some((width, height)) => format!("{width}x{height}, {timing}"),
    None => timing,
  }
}

/// Validates that the parent directory of `output` exists before starting a multi-frame render.
pub(crate) fn check_output_parent(output: &Path) -> Result<(), Box<dyn Error>> {
  if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty())
    && !parent.exists()
  {
    return Err(
      format!(
        "{}: the directory {} does not exist. Create it before writing there.",
        output.display(),
        parent.display()
      )
      .into(),
    );
  }
  Ok(())
}

/// Renders an animated image (`gif`, `apng`, `webp`) or `ffmpeg`-backed video (`mp4`, `webm`,
/// `mov`).
pub(crate) fn render_animation_output(
  loaded: Loaded,
  viewport: Viewport,
  format: AnimationOutput,
  options: AnimationOptions,
  output: &OutputArgs,
  deny_warnings: bool,
) -> Result<(), Box<dyn Error>> {
  let mut progress = Progress::new();
  let fps = options.resolved_fps();

  if let AnimationOutput::Builtin(builtin_kind) = format {
    let builtin = builtin_kind.into_animation_format(options.quality);
    let max_fps = builtin.max_fps();
    if fps > max_fps {
      return Err(
        UsageError(format!(
          "`--fps {fps}` is too high for `.{}` (max {max_fps} fps; decoders clamp delays under {}ms).",
          builtin_kind.name(),
          builtin_kind.min_delay_ms()
        ))
        .into(),
      );
    }
  }

  let summary = inspect_timeline(&loaded.document, viewport, &loaded.fonts, &loaded.images);
  let window = TimelineWindow::resolve(
    options.resolved_from_ms(),
    options.to_ms,
    options.duration_ms,
    fps,
    &summary,
  )?;

  let job = AnimationJob {
    document: &loaded.document,
    viewport,
    fonts: &loaded.fonts,
    images: &loaded.images,
    window,
    summary,
  };

  let (size, written_bytes) = match format {
    AnimationOutput::Builtin(builtin_kind) => {
      let builtin = builtin_kind.into_animation_format(options.quality);
      if window.start_ms == 0 {
        let written = encode_builtin_streaming(&job, builtin, output, deny_warnings)?;
        (written.size, Some(written.bytes))
      } else {
        let encoded = encode_builtin_range(&job, builtin_kind, options.quality, &mut progress)?;
        Logger::deny_warnings(deny_warnings)?;
        output.write(&encoded.bytes, false, false)?;
        (encoded.size, Some(encoded.bytes.len()))
      }
    }
    AnimationOutput::Video(video) => {
      let result = encode_video(&job, video, output, deny_warnings, &mut progress)?;
      (Some((result.width, result.height)), result.bytes)
    }
  };

  progress.clear();
  if let Some(path) = output.file_path() {
    let detail = format_animation_detail(size, window);
    report_written(&path.display().to_string(), Some(&detail), written_bytes);
  }
  Ok(())
}

/// Renders a labeled contact sheet bitmap of `count` frames from `loaded`.
pub(crate) fn render_sheet_bitmap(
  loaded: Loaded,
  viewport: Viewport,
  options: AnimationOptions,
  count: u32,
) -> Result<Bitmap, Box<dyn Error>> {
  let summary = inspect_timeline(&loaded.document, viewport, &loaded.fonts, &loaded.images);
  let window = TimelineWindow::resolve(
    options.resolved_from_ms(),
    options.to_ms,
    options.duration_ms,
    options.resolved_fps(),
    &summary,
  )?;
  let job = AnimationJob {
    document: &loaded.document,
    viewport,
    fonts: &loaded.fonts,
    images: &loaded.images,
    window,
    summary,
  };
  render_contact_sheet(&job, count)
}

struct CountingWriter<W> {
  inner: W,
  bytes: usize,
  header: [u8; 32],
  header_len: usize,
}

impl<W> CountingWriter<W> {
  fn new(inner: W) -> Self {
    Self {
      inner,
      bytes: 0,
      header: [0; 32],
      header_len: 0,
    }
  }

  fn dimensions(&self) -> Option<(u32, u32)> {
    probe_header_dimensions(&self.header[..self.header_len])
  }
}

impl<W: Write> Write for CountingWriter<W> {
  fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
    let n = self.inner.write(buf)?;
    let room = self.header.len() - self.header_len;
    if room > 0 {
      let take = room.min(n);
      self.header[self.header_len..self.header_len + take].copy_from_slice(&buf[..take]);
      self.header_len += take;
    }
    self.bytes += n;
    Ok(n)
  }

  fn flush(&mut self) -> io::Result<()> {
    self.inner.flush()
  }
}

fn probe_header_dimensions(header: &[u8]) -> Option<(u32, u32)> {
  if header.len() >= 24 && header.starts_with(b"\x89PNG\r\n\x1a\n") {
    let width = u32::from_be_bytes([header[16], header[17], header[18], header[19]]);
    let height = u32::from_be_bytes([header[20], header[21], header[22], header[23]]);
    return Some((width, height));
  }
  if header.len() >= 10 && (header.starts_with(b"GIF89a") || header.starts_with(b"GIF87a")) {
    let width = u32::from(u16::from_le_bytes([header[6], header[7]]));
    let height = u32::from(u16::from_le_bytes([header[8], header[9]]));
    return Some((width, height));
  }
  if header.len() >= 30 && &header[0..4] == b"RIFF" && &header[8..16] == b"WEBPVP8X" {
    let width = u32::from_le_bytes([header[24], header[25], header[26], 0]) + 1;
    let height = u32::from_le_bytes([header[27], header[28], header[29], 0]) + 1;
    return Some((width, height));
  }
  None
}

struct WrittenAnimation {
  size: Option<(u32, u32)>,
  bytes: usize,
}

/// Streams a `start_ms == 0` animation through `takumi::write_animation` directly into the output
/// file or stdout (buffering only when `--deny-warnings` requires checking warnings before writing).
fn encode_builtin_streaming(
  job: &AnimationJob<'_>,
  format: AnimationFormat,
  output: &OutputArgs,
  deny_warnings: bool,
) -> Result<WrittenAnimation, Box<dyn Error>> {
  let duration_ms = u32::try_from(job.window.duration_ms)
    .map_err(|_| UsageError("the animation duration exceeds the encoder limit.".into()))?;
  let render_options = job
    .document
    .render_options(job.viewport, job.fonts, job.images.clone());
  let warnings = render_options.warnings.clone();
  let scene = SequentialScene::builder()
    .duration_ms(duration_ms)
    .options(render_options)
    .build();

  if deny_warnings {
    let mut bytes = Vec::new();
    write_animation(&[scene], job.window.fps, format, &mut bytes, &warnings)?;
    print(&warnings);
    Logger::deny_warnings(true)?;
    let size = probe_header_dimensions(&bytes);
    let len = bytes.len();
    output.write(&bytes, false, false)?;
    return Ok(WrittenAnimation { size, bytes: len });
  }

  if output.is_stdout() {
    let stdout = io::stdout();
    if stdout.is_terminal() {
      return Err(
        UsageError(
          "refusing to write a binary animation to a terminal. Redirect standard output or pass `-o <file>`."
            .into(),
        )
        .into(),
      );
    }
    let mut writer = CountingWriter::new(BufWriter::new(stdout.lock()));
    write_animation(&[scene], job.window.fps, format, &mut writer, &warnings)?;
    writer.flush()?;
    print(&warnings);
    return Ok(WrittenAnimation {
      size: writer.dimensions(),
      bytes: writer.bytes,
    });
  }

  let Some(path) = output.file_path() else {
    return Err(UsageError("the command needs `-o` to write its output.".into()).into());
  };

  check_output_parent(path)?;
  let file = File::create(path).map_err(|error| format!("{}: {error}", path.display()))?;
  let mut writer = CountingWriter::new(BufWriter::new(file));
  write_animation(&[scene], job.window.fps, format, &mut writer, &warnings)?;
  writer.flush()?;
  print(&warnings);
  Ok(WrittenAnimation {
    size: writer.dimensions(),
    bytes: writer.bytes,
  })
}

struct EncodedRange {
  bytes: Vec<u8>,
  size: Option<(u32, u32)>,
}

/// Renders a sliced (`--from > 0`) built-in animation through the parallel deduplicating pipeline.
fn encode_builtin_range(
  job: &AnimationJob<'_>,
  kind: BuiltinAnimationFormat,
  quality: Option<u8>,
  progress: &mut Progress,
) -> Result<EncodedRange, Box<dyn Error>> {
  let mut frames = Vec::with_capacity(job.window.frame_count as usize);
  let mut size = None;

  let stats = job.stream_frames(None, Ok, |index, duration_ms, bitmap, _drawn| {
    if size.is_none() {
      size = Some((bitmap.width(), bitmap.height()));
    }
    let owned = match Arc::try_unwrap(bitmap) {
      Ok(bitmap) => bitmap,
      Err(shared) => (*shared).clone(),
    };
    frames.push(AnimationFrame::new(owned, duration_ms));
    progress.update(index + 1, job.window.frame_count);
    Ok(())
  })?;

  log::info!(
    target: "takumi::animation",
    "rendered {} frames ({} drawn)",
    job.window.frame_count,
    stats.drawn_frames
  );

  let mut bytes = Vec::new();
  match kind {
    BuiltinAnimationFormat::Gif => {
      write_animated_gif(
        Cow::Owned(frames),
        &mut bytes,
        AnimatedGifOptions::default(),
      )?;
    }
    BuiltinAnimationFormat::Apng => {
      write_animated_png(&frames, &mut bytes, AnimatedPngOptions::default())?;
    }
    BuiltinAnimationFormat::Webp => {
      write_animated_webp(Cow::Owned(frames), &mut bytes, webp_options(quality))?;
    }
  }

  Ok(EncodedRange { bytes, size })
}
