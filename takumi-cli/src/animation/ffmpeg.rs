//! Video encoding by piping raw frames into the `ffmpeg` binary on `PATH`.

use std::{
  env,
  error::Error,
  ffi::OsString,
  fs,
  io::{self, Read, Write},
  path::{Path, PathBuf},
  process::{Command, Stdio},
  sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
  },
  thread,
};

use takumi::prelude::Bitmap;

use crate::{
  animation::{Progress, check_output_parent, timeline::AnimationJob},
  input::{OutputArgs, UsageError},
  logger::Logger,
};

const RAW_INPUT_PREFIX: &[&str] = &[
  "-y",
  "-hide_banner",
  "-loglevel",
  "error",
  "-f",
  "rawvideo",
  "-pixel_format",
];

const H264_CODEC: &[&str] = &[
  "-c:v",
  "libx264",
  "-preset",
  "fast",
  "-crf",
  "18",
  "-pix_fmt",
  "yuv420p",
  "-movflags",
  "+faststart",
];

const PRORES_4444_CODEC: &[&str] = &[
  "-c:v",
  "prores_ks",
  "-profile:v",
  "4444",
  "-vendor",
  "apl0",
  "-pix_fmt",
  "yuva444p10le",
];

const VP9_OPAQUE_CODEC: &[&str] = &[
  "-c:v",
  "libvpx-vp9",
  "-b:v",
  "0",
  "-crf",
  "28",
  "-deadline",
  "good",
  "-cpu-used",
  "4",
  "-row-mt",
  "1",
  "-pix_fmt",
  "yuv420p",
];

const VP9_ALPHA_CODEC: &[&str] = &[
  "-c:v",
  "libvpx-vp9",
  "-b:v",
  "0",
  "-crf",
  "28",
  "-deadline",
  "good",
  "-cpu-used",
  "4",
  "-row-mt",
  "1",
  "-pix_fmt",
  "yuva420p",
  "-auto-alt-ref",
  "0",
];

const BT709_TAGS: &[&str] = &[
  "-colorspace",
  "bt709",
  "-color_primaries",
  "bt709",
  "-color_trc",
  "bt709",
  "-color_range",
  "tv",
];

/// Container formats encoded through an external `ffmpeg` process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VideoFormat {
  Mp4,
  Webm,
  Mov,
}

impl VideoFormat {
  /// Extension name used in diagnostics.
  pub(crate) const fn extension(self) -> &'static str {
    match self {
      Self::Mp4 => "mp4",
      Self::Webm => "webm",
      Self::Mov => "mov",
    }
  }
}

/// Dimensions and final file size returned after encoding a video.
pub(crate) struct VideoResult {
  pub(crate) width: u32,
  pub(crate) height: u32,
  pub(crate) bytes: Option<usize>,
}

/// Searches `PATH` for an executable `ffmpeg` binary.
pub(crate) fn find_ffmpeg() -> Result<PathBuf, Box<dyn Error>> {
  let executable = if cfg!(windows) {
    "ffmpeg.exe"
  } else {
    "ffmpeg"
  };

  if let Some(paths) = env::var_os("PATH") {
    for directory in env::split_paths(&paths) {
      let candidate = directory.join(executable);
      if candidate.is_file() {
        return Ok(candidate);
      }
    }
  }

  Err(
    "`ffmpeg` was not found on PATH, which video output needs. Install it with `brew install ffmpeg` (macOS), `apt install ffmpeg` (Debian/Ubuntu), or `winget install Gyan.FFmpeg` (Windows), or pipe APNG with `-o - --format apng`."
      .into(),
  )
}

/// Returns `true` when every pixel in `bitmap` has alpha `255`.
pub(crate) fn is_opaque(bitmap: &Bitmap) -> bool {
  const ALPHA_PAIR: u64 = 0xFF00_0000_FF00_0000;
  let (pairs, tail) = bitmap.as_raw().as_chunks::<8>();
  let (groups, rest) = pairs.as_chunks::<4>();

  for &[a, b, c, d] in groups {
    let all =
      u64::from_le_bytes(a) & u64::from_le_bytes(b) & u64::from_le_bytes(c) & u64::from_le_bytes(d);
    if all & ALPHA_PAIR != ALPHA_PAIR {
      return false;
    }
  }

  rest
    .iter()
    .all(|&pair| u64::from_le_bytes(pair) & ALPHA_PAIR == ALPHA_PAIR)
    && tail
      .as_chunks::<4>()
      .0
      .iter()
      .all(|&pixel| pixel[3] == 0xFF)
}

/// Builds a temporary path beside `output` (`promo.partial.mp4`) so `ffmpeg` keeps the container
/// extension without clobbering an existing file before encoding succeeds.
pub(crate) fn partial_output_path(output: &Path) -> PathBuf {
  let stem = output
    .file_stem()
    .unwrap_or_else(|| std::ffi::OsStr::new("video"));
  let mut name = stem.to_os_string();
  name.push(".partial");
  if let Some(ext) = output.extension() {
    name.push(".");
    name.push(ext);
  }
  output.with_file_name(name)
}

/// Prefixes `path` with `file:` so `ffmpeg` never parses colons as protocols or leading dashes as
/// flags.
fn ffmpeg_file_arg(path: &Path) -> OsString {
  let mut arg = OsString::from("file:");
  arg.push(path.as_os_str());
  arg
}

/// Builds the `ffmpeg` command line and any warnings for piping `width` × `height` RGBA frames at
/// `fps` into `output`.
pub(crate) fn build_ffmpeg_args(
  format: VideoFormat,
  width: u32,
  height: u32,
  fps: u32,
  has_alpha: bool,
  output: &Path,
) -> (Vec<OsString>, Vec<String>) {
  let mut warnings = Vec::new();
  let mut args: Vec<OsString> = Vec::with_capacity(36);
  let size = format!("{width}x{height}");
  let rate = fps.to_string();

  args.extend(RAW_INPUT_PREFIX.iter().map(OsString::from));
  args.extend(
    [
      "rgba",
      "-video_size",
      &size,
      "-framerate",
      &rate,
      "-i",
      "pipe:0",
    ]
    .iter()
    .map(OsString::from),
  );

  let needs_even = !matches!((format, has_alpha), (VideoFormat::Mov, true));
  let is_odd = !width.is_multiple_of(2) || !height.is_multiple_of(2);
  let pad_filter = if needs_even && is_odd {
    let (even_w, even_h) = (width + (width % 2), height + (height % 2));
    warnings.push(format!(
      "`.{}` requires even dimensions; padded {width}x{height} to {even_w}x{even_h}.",
      format.extension()
    ));
    let color = if has_alpha && matches!(format, VideoFormat::Webm) {
      "0x00000000"
    } else {
      "black"
    };
    Some(format!("pad={even_w}:{even_h}:0:0:color={color}"))
  } else {
    None
  };

  if has_alpha && matches!(format, VideoFormat::Mp4) {
    warnings.push(
      "the page has transparency, which `.mp4` (H.264 yuv420p) cannot store; use `.mov` or `.webm` to keep alpha."
        .to_owned(),
    );
  }

  let (codec_args, scale_target) = match (format, has_alpha) {
    (VideoFormat::Mov, true) => (PRORES_4444_CODEC, "yuva444p10le"),
    (VideoFormat::Webm, true) => (VP9_ALPHA_CODEC, "yuva420p"),
    (VideoFormat::Webm, false) => (VP9_OPAQUE_CODEC, "yuv420p"),
    (VideoFormat::Mp4, _) | (VideoFormat::Mov, false) => (H264_CODEC, "yuv420p"),
  };

  // Convert sRGB RGBA to BT.709 limited-range YUV explicitly; swscale defaults to BT.601.
  let color_scale =
    format!("scale=in_range=full:out_color_matrix=bt709:out_range=tv,format={scale_target}");
  let vf = match pad_filter {
    Some(pad) => format!("{pad},{color_scale}"),
    None => color_scale,
  };
  args.push(OsString::from("-vf"));
  args.push(OsString::from(vf));
  args.extend(codec_args.iter().map(OsString::from));
  args.extend(BT709_TAGS.iter().map(OsString::from));
  args.push(ffmpeg_file_arg(output));
  (args, warnings)
}

/// Renders `job` and pipes raw frames into `ffmpeg`, writing to a sibling partial file and
/// renaming into place only on success.
pub(crate) fn encode_video(
  job: &AnimationJob<'_>,
  format: VideoFormat,
  output: &OutputArgs,
  deny_warnings: bool,
  progress: &mut Progress,
) -> Result<VideoResult, Box<dyn Error>> {
  if output.is_stdout() {
    return Err(
      UsageError(format!(
        "`.{}` cannot be written to standard output. Pass a file path to `-o`, or stream APNG with `-o - --format apng | ffmpeg -i - ...`.",
        format.extension()
      ))
      .into(),
    );
  }

  let out_path = output
    .file_path()
    .ok_or_else(|| UsageError("the command needs `-o` to write its output.".into()))?;
  check_output_parent(out_path)?;
  let ffmpeg_bin = find_ffmpeg()?;

  let frame0 = Arc::new(job.render_frame(job.window.frame_time_ms(0))?);
  let width = frame0.width();
  let height = frame0.height();
  let has_alpha = !is_opaque(&frame0);
  let partial = partial_output_path(out_path);

  let (args, warnings) =
    build_ffmpeg_args(format, width, height, job.window.fps, has_alpha, &partial);
  for warning in warnings {
    log::warn!(target: "takumi::animation", "{warning}");
  }
  Logger::deny_warnings(deny_warnings)?;

  log::info!(
    target: "takumi::animation",
    "spawning ffmpeg for {}x{} @ {} fps ({} frames, alpha={has_alpha})",
    width,
    height,
    job.window.fps,
    job.window.frame_count
  );

  let mut child = Command::new(&ffmpeg_bin)
    .args(&args)
    .stdin(Stdio::piped())
    .stdout(Stdio::null())
    .stderr(Stdio::piped())
    .spawn()
    .map_err(|error| {
      if error.kind() == io::ErrorKind::NotFound {
        "`ffmpeg` was not found on PATH. Install it with `brew install ffmpeg` (macOS), `apt install ffmpeg` (Debian/Ubuntu), or `winget install Gyan.FFmpeg` (Windows).".to_owned()
      } else {
        format!("could not start `{}`: {error}", ffmpeg_bin.display())
      }
    })?;

  let mut stdin = child
    .stdin
    .take()
    .ok_or("ffmpeg standard input was not piped")?;
  let stderr = child.stderr.take();
  let stderr_reader = thread::spawn(move || {
    let mut text = String::new();
    if let Some(mut pipe) = stderr {
      let _ = pipe.read_to_string(&mut text);
    }
    text
  });

  let warned_late_alpha = AtomicBool::new(false);
  let stream_result = job.stream_frames(
    Some(frame0),
    |bitmap| {
      if bitmap.width() != width || bitmap.height() != height {
        return Err(format!(
          "frame changed size from {width}x{height} to {}x{}; pass `--height` so every frame shares one size.",
          bitmap.width(),
          bitmap.height()
        ));
      }
      if !has_alpha
        && !warned_late_alpha.load(Ordering::Relaxed)
        && !is_opaque(&bitmap)
        && !warned_late_alpha.swap(true, Ordering::Relaxed)
      {
        log::warn!(
          target: "takumi::animation",
          "transparency appeared after the first frame; use `.webm` or `.mov` with a transparent frame 0 (or `--from` at a transparent moment) to keep alpha."
        );
      }
      Ok(bitmap)
    },
    |index, _duration_ms, bitmap, _drawn| {
      stdin
        .write_all(bitmap.as_raw())
        .map_err(|error| format!("writing frame {index} to ffmpeg failed: {error}"))?;
      progress.update(index + 1, job.window.frame_count);
      Ok(())
    },
  );

  drop(stdin);
  let status = child
    .wait()
    .map_err(|error| format!("waiting for ffmpeg failed: {error}"))?;
  let stderr_text = stderr_reader.join().unwrap_or_default();

  let finalize = || -> Result<(), Box<dyn Error>> {
    match stream_result {
      Ok(stats) => {
        log::info!(
          target: "takumi::animation",
          "piped {} frames ({} drawn) to ffmpeg",
          job.window.frame_count,
          stats.drawn_frames
        );
      }
      Err(error) => {
        if !stderr_text.trim().is_empty() {
          return Err(format!("{error}\nffmpeg: {}", stderr_text.trim()).into());
        }
        return Err(error);
      }
    }

    if !status.success() {
      let detail = stderr_text.trim();
      if detail.is_empty() {
        return Err(format!("ffmpeg exited with status {status}.").into());
      }
      return Err(format!("ffmpeg failed ({status}): {detail}").into());
    }

    Logger::deny_warnings(deny_warnings)?;
    fs::rename(&partial, out_path).map_err(|error| format!("{}: {error}", out_path.display()))?;
    Ok(())
  };

  if let Err(error) = finalize() {
    let _ = fs::remove_file(&partial);
    return Err(error);
  }

  let bytes = fs::metadata(out_path).ok().map(|meta| meta.len() as usize);
  Ok(VideoResult {
    width,
    height,
    bytes,
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  fn arg_strings(args: &[OsString]) -> Vec<String> {
    args
      .iter()
      .map(|a| a.to_string_lossy().into_owned())
      .collect()
  }

  #[test]
  fn mp4_uses_h264_yuv420p_bt709_faststart_file_prefix_and_pads_odd_sizes() {
    let (args, warnings) = build_ffmpeg_args(
      VideoFormat::Mp4,
      1201,
      631,
      30,
      false,
      Path::new("-odd:name.mp4"),
    );
    let list = arg_strings(&args);
    assert!(list.contains(&"libx264".to_owned()));
    assert!(list.contains(&"yuv420p".to_owned()));
    assert!(list.contains(&"+faststart".to_owned()));
    assert!(list.contains(&"bt709".to_owned()));
    assert_eq!(list.last().map(String::as_str), Some("file:-odd:name.mp4"));
    let vf_idx = list.iter().position(|x| x == "-vf").unwrap();
    assert!(list[vf_idx + 1].contains("pad=1202:632:0:0:color=black"));
    assert!(list[vf_idx + 1].contains("out_color_matrix=bt709"));
    assert_eq!(warnings.len(), 1);
  }

  #[test]
  fn partial_output_path_stays_beside_target_with_same_extension() {
    assert_eq!(
      partial_output_path(Path::new("dir/promo.mp4")),
      PathBuf::from("dir/promo.partial.mp4")
    );
    assert_eq!(
      partial_output_path(Path::new("clip")),
      PathBuf::from("clip.partial")
    );
  }

  #[test]
  fn mov_and_webm_switch_to_alpha_codecs_when_transparent() {
    let (mov_args, mov_warnings) =
      build_ffmpeg_args(VideoFormat::Mov, 1200, 630, 30, true, Path::new("out.mov"));
    let mov = arg_strings(&mov_args);
    assert!(mov.contains(&"prores_ks".to_owned()));
    assert!(mov.contains(&"4444".to_owned()));
    assert!(mov.contains(&"yuva444p10le".to_owned()));
    assert!(mov_warnings.is_empty());

    let (webm_args, webm_warnings) = build_ffmpeg_args(
      VideoFormat::Webm,
      1200,
      630,
      30,
      true,
      Path::new("out.webm"),
    );
    let webm = arg_strings(&webm_args);
    assert!(webm.contains(&"libvpx-vp9".to_owned()));
    assert!(webm.contains(&"yuva420p".to_owned()));
    assert!(webm.contains(&"-auto-alt-ref".to_owned()));
    assert!(webm_warnings.is_empty());
  }

  #[test]
  fn mp4_warns_when_page_is_transparent() {
    let (_, warnings) =
      build_ffmpeg_args(VideoFormat::Mp4, 1200, 630, 30, true, Path::new("out.mp4"));
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("cannot store"));
  }

  #[test]
  fn is_opaque_detects_single_translucent_pixel() {
    let mut raw = vec![255_u8; 16 * 16 * 4];
    let opaque = Bitmap::from_raw(16, 16, raw.clone()).unwrap();
    assert!(is_opaque(&opaque));

    raw[10 * 4 + 3] = 254;
    let transparent = Bitmap::from_raw(16, 16, raw).unwrap();
    assert!(!is_opaque(&transparent));
  }
}
