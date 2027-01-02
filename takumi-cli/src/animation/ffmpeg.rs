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
  animation::{Progress, timeline::AnimationJob},
  input::{OutputArgs, StagedOutput, UsageError},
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

const YUV420P_INPUT_TAGS: &[&str] = &[
  "-color_range",
  "tv",
  "-colorspace",
  "bt709",
  "-color_primaries",
  "bt709",
  "-color_trc",
  "bt709",
  "-chroma_sample_location",
  "left",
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

  /// Explicit `ffmpeg` `-f` muxer name so `--format` works regardless of the filename extension.
  pub(crate) const fn muxer(self) -> &'static str {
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

enum PipedFrame {
  Rgba(Bitmap),
  Yuv(Vec<u8>),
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

/// Converts sRGB RGBA pixels to planar `yuv420p` (BT.709 limited range, 2x2 box chroma, left
/// siting), padding odd dimensions with black pixels. When `opaque` is `false`, straight-alpha
/// pixels are composited over black before conversion.
pub(crate) fn rgba_to_yuv420p_bt709(bitmap: &Bitmap, opaque: bool) -> Vec<u8> {
  if opaque {
    convert_yuv420p_bt709(bitmap, |s| {
      [i32::from(s[0]), i32::from(s[1]), i32::from(s[2])]
    })
  } else {
    convert_yuv420p_bt709(bitmap, |s| {
      let a = i32::from(s[3]);
      [s[0], s[1], s[2]].map(|c| (i32::from(c) * a + 127) / 255)
    })
  }
}

fn convert_yuv420p_bt709(bitmap: &Bitmap, rgb: impl Fn(&[u8]) -> [i32; 3]) -> Vec<u8> {
  let (w, h) = (bitmap.width() as usize, bitmap.height() as usize);
  let (ew, eh, stride) = (w + (w & 1), h + (h & 1), w * 4);
  let (y_len, uv_w, uv_len) = (ew * eh, ew / 2, (ew / 2) * (eh / 2));
  let mut out = vec![16_u8; y_len + uv_len * 2];
  let (y_plane, uv) = out.split_at_mut(y_len);
  let (u_plane, v_plane) = uv.split_at_mut(uv_len);
  let (src, zero_row) = (bitmap.as_raw(), (h & 1 == 1).then(|| vec![0_u8; stride]));
  let block = |p: [[i32; 3]; 4], yt: &mut [u8; 2], yb: &mut [u8; 2], u: &mut u8, v: &mut u8| {
    let y = |c: [i32; 3]| {
      (((11_966 * c[0] + 40_255 * c[1] + 4_064 * c[2] + 32_768) >> 16) + 16).clamp(16, 235) as u8
    };
    (*yt, *yb) = ([y(p[0]), y(p[1])], [y(p[2]), y(p[3])]);
    let sr = p[0][0] + p[1][0] + p[2][0] + p[3][0];
    let sg = p[0][1] + p[1][1] + p[2][1] + p[3][1];
    let sb = p[0][2] + p[1][2] + p[2][2] + p[3][2];
    *u = (((-6_596 * sr - 22_189 * sg + 28_785 * sb + 131_072) >> 18) + 128).clamp(16, 240) as u8;
    *v = (((28_785 * sr - 26_146 * sg - 2_639 * sb + 131_072) >> 18) + 128).clamp(16, 240) as u8;
  };
  for cy in 0..(eh / 2) {
    let y0 = cy * 2;
    let r0 = &src[y0 * stride..(y0 + 1) * stride];
    let r1 = if y0 + 1 < h {
      &src[(y0 + 1) * stride..(y0 + 2) * stride]
    } else {
      zero_row.as_deref().unwrap_or(&[])
    };
    let (yo0, yo1) = y_plane[y0 * ew..(y0 + 2) * ew].split_at_mut(ew);
    let (uo, vo) = (&mut u_plane[cy * uv_w..], &mut v_plane[cy * uv_w..]);
    let ((c0, rem0), (c1, rem1)) = (r0.as_chunks::<8>(), r1.as_chunks::<8>());
    let (yt, yb) = (yo0.as_chunks_mut::<2>().0, yo1.as_chunks_mut::<2>().0);
    for (cx, (a, b)) in c0.iter().zip(c1).enumerate() {
      let p = [rgb(a), rgb(&a[4..]), rgb(b), rgb(&b[4..])];
      block(p, &mut yt[cx], &mut yb[cx], &mut uo[cx], &mut vo[cx]);
    }
    if !rem0.is_empty() {
      let (cx, p) = (w / 2, [rgb(rem0), [0; 3], rgb(rem1), [0; 3]]);
      block(p, &mut yt[cx], &mut yb[cx], &mut uo[cx], &mut vo[cx]);
    }
  }
  out
}

/// Prefixes `path` with `file:` so `ffmpeg` never parses colons as protocols or leading dashes as
/// flags.
fn ffmpeg_file_arg(path: &Path) -> OsString {
  let mut arg = OsString::from("file:");
  arg.push(path.as_os_str());
  arg
}

/// Builds the `ffmpeg` command line and any warnings for piping frames at `fps` into `output`.
pub(crate) fn build_ffmpeg_args(
  format: VideoFormat,
  width: u32,
  height: u32,
  fps: u32,
  has_alpha: bool,
  output: &Path,
) -> (Vec<OsString>, Vec<String>) {
  let mut warnings = Vec::new();
  let pipe_yuv420p = matches!(format, VideoFormat::Mp4) || !has_alpha;
  let needs_even = !matches!((format, has_alpha), (VideoFormat::Mov, true));
  let (even_w, even_h) = (width + (width % 2), height + (height % 2));
  let is_odd = even_w != width || even_h != height;

  if needs_even && is_odd {
    warnings.push(format!(
      "`.{}` requires even dimensions; padded {width}x{height} to {even_w}x{even_h}.",
      format.extension()
    ));
  }
  if has_alpha && matches!(format, VideoFormat::Mp4) {
    warnings.push(
      "the page has transparency, which `.mp4` (H.264 yuv420p) cannot store; use `.mov` or `.webm` to keep alpha."
        .to_owned(),
    );
  }

  let (in_fmt, in_w, in_h) = if pipe_yuv420p {
    ("yuv420p", even_w, even_h)
  } else {
    ("rgba", width, height)
  };
  let size = format!("{in_w}x{in_h}");
  let rate = fps.to_string();

  let mut args: Vec<OsString> = Vec::with_capacity(42);
  args.extend(RAW_INPUT_PREFIX.iter().map(OsString::from));
  args.extend(
    [in_fmt, "-video_size", &size, "-framerate", &rate]
      .iter()
      .map(OsString::from),
  );
  if pipe_yuv420p {
    args.extend(YUV420P_INPUT_TAGS.iter().map(OsString::from));
  }
  args.extend(["-i", "pipe:0"].iter().map(OsString::from));

  let (codec_args, alpha_pix_fmt) = match (format, has_alpha) {
    (VideoFormat::Mov, true) => (PRORES_4444_CODEC, "yuva444p10le"),
    (VideoFormat::Webm, true) => (VP9_ALPHA_CODEC, "yuva420p"),
    (VideoFormat::Webm, false) => (VP9_OPAQUE_CODEC, "yuv420p"),
    (VideoFormat::Mp4, _) | (VideoFormat::Mov, false) => (H264_CODEC, "yuv420p"),
  };

  if !pipe_yuv420p {
    // Convert transparent sRGB RGBA to BT.709 limited-range YUVA explicitly; swscale defaults to BT.601.
    let color_scale =
      format!("scale=in_range=full:out_color_matrix=bt709:out_range=tv,format={alpha_pix_fmt}");
    let vf = if needs_even && is_odd {
      format!("pad={even_w}:{even_h}:0:0:color=0x00000000,{color_scale}")
    } else {
      color_scale
    };
    args.push(OsString::from("-vf"));
    args.push(OsString::from(vf));
  }

  args.extend(codec_args.iter().map(OsString::from));
  args.extend(BT709_TAGS.iter().map(OsString::from));
  args.push(OsString::from("-f"));
  args.push(OsString::from(format.muxer()));
  args.push(ffmpeg_file_arg(output));
  (args, warnings)
}

/// Renders `job` and pipes raw frames into `ffmpeg`, staging output through [`StagedOutput`] so
/// existing files stay intact on failure.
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
  let ffmpeg_bin = find_ffmpeg()?;
  let mut staged = StagedOutput::create(out_path)?;

  let frame0 = job.render_frame(job.window.frame_time_ms(0))?;
  let width = frame0.width();
  let height = frame0.height();
  let has_alpha = !is_opaque(&frame0);
  let pipe_yuv420p = matches!(format, VideoFormat::Mp4) || !has_alpha;
  let first_piped = Arc::new(if pipe_yuv420p {
    PipedFrame::Yuv(rgba_to_yuv420p_bt709(&frame0, !has_alpha))
  } else {
    PipedFrame::Rgba(frame0)
  });
  let temp_path = staged.release_for_external_writer().to_path_buf();

  let (args, warnings) =
    build_ffmpeg_args(format, width, height, job.window.fps, has_alpha, &temp_path);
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
    Some(first_piped),
    |bitmap| {
      if bitmap.width() != width || bitmap.height() != height {
        return Err(format!(
          "frame changed size from {width}x{height} to {}x{}; pass `--height` so every frame shares one size.",
          bitmap.width(),
          bitmap.height()
        ));
      }
      if pipe_yuv420p {
        let frame_opaque = is_opaque(&bitmap);
        if !has_alpha && !frame_opaque && !warned_late_alpha.swap(true, Ordering::Relaxed) {
          log::warn!(
            target: "takumi::animation",
            "transparency appeared after the first frame; use `.webm` or `.mov` with a transparent frame 0 (or `--from` at a transparent moment) to keep alpha."
          );
        }
        Ok(PipedFrame::Yuv(rgba_to_yuv420p_bt709(
          &bitmap,
          frame_opaque,
        )))
      } else {
        Ok(PipedFrame::Rgba(bitmap))
      }
    },
    |index, frame| {
      let bytes = match frame.as_ref() {
        PipedFrame::Rgba(bitmap) => bitmap.as_raw(),
        PipedFrame::Yuv(bytes) => bytes.as_slice(),
      };
      stdin
        .write_all(bytes)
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
  let bytes = fs::metadata(&temp_path)
    .ok()
    .map(|meta| meta.len() as usize);
  staged.commit()?;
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
    assert!(list.contains(&"1202x632".to_owned()));
    assert!(list.contains(&"+faststart".to_owned()));
    assert!(list.contains(&"bt709".to_owned()));
    assert!(list.contains(&"left".to_owned()));
    assert!(!list.contains(&"-vf".to_owned()));
    assert_eq!(
      &list[list.len() - 3..],
      &[
        "-f".to_owned(),
        "mp4".to_owned(),
        "file:-odd:name.mp4".to_owned()
      ]
    );
    assert_eq!(warnings.len(), 1);
  }

  #[test]
  fn rgba_to_yuv420p_bt709_maps_endpoints_and_pads_odd_dimensions() {
    let solid = |r: u8, g: u8, b: u8| {
      rgba_to_yuv420p_bt709(
        &Bitmap::from_raw(2, 2, [r, g, b, 255].repeat(4)).unwrap(),
        true,
      )
    };
    assert_eq!(solid(0, 0, 0), vec![16, 16, 16, 16, 128, 128]);
    assert_eq!(solid(255, 255, 255), vec![235, 235, 235, 235, 128, 128]);
    assert_eq!(solid(255, 0, 0), vec![63, 63, 63, 63, 102, 240]);
    assert_eq!(solid(0, 255, 0), vec![173, 173, 173, 173, 42, 26]);
    assert_eq!(solid(0, 0, 255), vec![32, 32, 32, 32, 240, 118]);

    let odd = rgba_to_yuv420p_bt709(
      &Bitmap::from_raw(3, 3, [255, 255, 255, 255].repeat(9)).unwrap(),
      true,
    );
    assert_eq!(odd.len(), 24);
    assert_eq!((odd[3], odd[12]), (16, 16));
  }

  #[test]
  fn rgba_to_yuv420p_bt709_composites_straight_alpha_over_black() {
    // Straight-alpha white at ~10% opacity (alpha=26) blends over black to rgb(26, 26, 26) -> Y=38,
    // not full white (Y=235).
    let faint_white = Bitmap::from_raw(2, 2, [255, 255, 255, 26].repeat(4)).unwrap();
    assert_eq!(
      rgba_to_yuv420p_bt709(&faint_white, false),
      vec![38, 38, 38, 38, 128, 128]
    );

    // Fully transparent white composites to pure black.
    let clear_white = Bitmap::from_raw(2, 2, [255, 255, 255, 0].repeat(4)).unwrap();
    assert_eq!(
      rgba_to_yuv420p_bt709(&clear_white, false),
      vec![16, 16, 16, 16, 128, 128]
    );

    // Fully opaque pixels match the fast opaque path identically.
    let opaque_color = Bitmap::from_raw(2, 2, [200, 100, 50, 255].repeat(4)).unwrap();
    assert_eq!(
      rgba_to_yuv420p_bt709(&opaque_color, false),
      rgba_to_yuv420p_bt709(&opaque_color, true)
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
    assert_eq!(
      &mov[mov.len() - 3..],
      &["-f".to_owned(), "mov".to_owned(), "file:out.mov".to_owned()]
    );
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
    assert_eq!(
      &webm[webm.len() - 3..],
      &[
        "-f".to_owned(),
        "webm".to_owned(),
        "file:out.webm".to_owned()
      ]
    );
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
