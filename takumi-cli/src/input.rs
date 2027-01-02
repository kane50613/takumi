//! The flags every product shares: the input and what it may read, and where the output goes.

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::{
  env,
  error::Error,
  ffi::{OsStr, OsString},
  fs::{self, File, OpenOptions},
  io::{self, IsTerminal, Read, Write},
  path::{Path, PathBuf},
  process,
  sync::atomic::{AtomicU64, Ordering},
};

use clap::ValueHint;
use encoding_rs::{Encoding, UTF_8};
use takumi::prelude::{FontResource, Fonts};
use url::Url;

use crate::sandbox::{Sandbox, absolute_path, directory_url};

/// The font text falls back to when the document loads none of its own.
pub(crate) const DEFAULT_FONT: &[u8] = include_bytes!("../assets/Geist[wght].woff2");

#[derive(clap::Args)]
pub(crate) struct InputOptions {
  /// A font file or folder of font files to register. Repeat it for more.
  #[arg(long = "font", value_name = "FILE|DIR")]
  pub(crate) fonts: Vec<PathBuf>,

  /// Extra CSS applied after the page's own styles: a file path, or inline rules containing `{`.
  #[arg(long = "css", value_name = "FILE|RULES")]
  pub(crate) css: Vec<OsString>,

  /// The directory the document may read files from.
  #[arg(long, value_name = "DIR", value_hint = ValueHint::DirPath)]
  pub(crate) root: Option<PathBuf>,

  /// Another directory the document may read files from. Repeat it for more.
  #[arg(long = "allow-read", value_name = "DIR", value_hint = ValueHint::DirPath)]
  pub(crate) allow_read: Vec<PathBuf>,

  /// Allows a local HTML file or standard input to fetch public `http://` and `https://` resources.
  #[arg(long)]
  pub(crate) allow_net: bool,
}

/// A style sheet of `--css`, and the file it came from when it was not written inline.
pub(crate) struct ExtraCss {
  pub(crate) rules: String,
  pub(crate) file: Option<Url>,
}

/// The input document, the fonts the command line names, and the directories it may read.
#[derive(clap::Args)]
pub(crate) struct InputArgs {
  /// The HTML file, `http://` or `https://` URL, or `-` to read HTML from standard input.
  input: OsString,

  #[command(flatten)]
  options: InputOptions,
}

/// The HTML an [`InputArgs`] names and the URL its relative references start from.
pub(crate) struct Input {
  pub(crate) html: String,
  pub(crate) location: Url,
  pub(crate) sandbox: Sandbox,
  pub(crate) svg_width: Option<u32>,
  pub(crate) extra_css: Vec<ExtraCss>,
}

impl InputArgs {
  pub(crate) fn new(input: OsString, options: InputOptions) -> Self {
    Self { input, options }
  }

  /// Whether the input is `-`, standard input.
  pub(crate) fn is_stdin(&self) -> bool {
    self.input.as_os_str() == OsStr::new("-")
  }

  /// Reads the input and sets up the sandbox its document reads through.
  pub(crate) fn read(&self) -> Result<Input, Box<dyn Error>> {
    if let Some(raw) = self.input.to_str().filter(|s| is_http_url(s)) {
      let url = Url::parse(raw).map_err(|error| format!("{raw}: {error}"))?;
      let sandbox = Sandbox::new_remote(&url);
      let extra_css = self.extra_css()?;
      let loaded = sandbox.read_with_charset(&url)?;
      let html = decode_http_html(
        loaded.bytes,
        loaded.charset.as_deref(),
        loaded.final_url.as_str(),
      )?;

      return Ok(Input {
        html,
        location: loaded.final_url,
        sandbox,
        svg_width: None,
        extra_css,
      });
    }

    let (html, location, default_root, is_svg) = if self.is_stdin() {
      let mut stdin = io::stdin();

      if stdin.is_terminal() {
        return Err("the input is `-`, but standard input is a terminal. Pipe HTML into takumi or name a file.".into());
      }

      let mut bytes = Vec::new();
      stdin.read_to_end(&mut bytes)?;

      (
        utf8_html(bytes, "standard input")?,
        directory_url(&env::current_dir()?)?,
        None,
        false,
      )
    } else {
      let path = Path::new(&self.input);
      let (html, location) = read_html_file(path)?;
      let directory = location
        .to_file_path()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf));
      let is_svg = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"));

      (html, location, directory, is_svg)
    };
    let (html, svg_width) = if is_svg {
      prepare_svg_document(html)
    } else {
      (html, None)
    };
    let roots = self.options.root.clone().or(default_root).into_iter();
    let sandbox = Sandbox::new_local(
      roots.chain(self.options.allow_read.iter().cloned()),
      self.options.allow_net,
    )?;
    let extra_css = self.extra_css()?;

    Ok(Input {
      html,
      location,
      sandbox,
      svg_width,
      extra_css,
    })
  }

  /// The sheets of `--css`. A file is read because the command line names it, which opens nothing
  /// beside it, so a page cannot read the folder of the sheet laid over it.
  fn extra_css(&self) -> Result<Vec<ExtraCss>, Box<dyn Error>> {
    self
      .options
      .css
      .iter()
      .map(|argument| {
        if let Some(rules) = argument.to_str().filter(|text| text.contains('{')) {
          return Ok(ExtraCss {
            rules: rules.to_owned(),
            file: None,
          });
        }
        if argument == "-" {
          return Err(Box::new(UsageError(
            "`--css` does not accept `-`. Pass a CSS file path or inline rules containing `{`."
              .to_owned(),
          )) as Box<dyn Error>);
        }

        let path = Path::new(argument);
        let with_path = |error: io::Error| format!("`--css {}`: {error}", path.display());
        let absolute = absolute_path(path).map_err(with_path)?;
        let rules = fs::read_to_string(&absolute).map_err(with_path)?;

        Ok(ExtraCss {
          rules: rules.trim_start_matches('\u{FEFF}').to_owned(),
          file: Url::from_file_path(&absolute).ok(),
        })
      })
      .collect()
  }

  /// The default font and the fonts the command line names.
  pub(crate) fn fonts(&self) -> Result<Fonts, Box<dyn Error>> {
    let mut fonts = Fonts::default();

    fonts.register(FontResource::new(DEFAULT_FONT))?;

    for path in &self.options.fonts {
      let metadata =
        fs::metadata(path).map_err(|error| format!("`--font {}`: {error}", path.display()))?;
      if metadata.is_dir() {
        let mut files = Vec::new();
        for entry in
          fs::read_dir(path).map_err(|error| format!("`--font {}`: {error}", path.display()))?
        {
          let entry = entry.map_err(|error| format!("`--font {}`: {error}", path.display()))?;
          let entry_path = entry.path();
          if is_font_file(&entry_path) && fs::metadata(&entry_path).is_ok_and(|meta| meta.is_file())
          {
            files.push(entry_path);
          }
        }
        files.sort();
        if files.is_empty() {
          log::warn!(
            target: "takumi::font",
            "`--font {}`: no font files found in directory",
            path.display()
          );
        }
        for file in files {
          register_font_file(&mut fonts, &file)?;
        }
      } else {
        register_font_file(&mut fonts, path)?;
      }
    }

    Ok(fonts)
  }
}

fn register_font_file(fonts: &mut Fonts, path: &Path) -> Result<(), Box<dyn Error>> {
  let bytes = fs::read(path).map_err(|error| format!("`--font {}`: {error}", path.display()))?;

  fonts
    .register(FontResource::new(bytes))
    .map_err(|error| format!("`--font {}`: {error}", path.display()))?;
  Ok(())
}

fn is_font_file(path: &Path) -> bool {
  path.extension().and_then(OsStr::to_str).is_some_and(|ext| {
    matches!(
      ext.to_ascii_lowercase().as_str(),
      "ttf" | "otf" | "woff" | "woff2" | "ttc" | "otc"
    )
  })
}

pub(crate) fn is_http_url(value: &str) -> bool {
  value
    .get(..7)
    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"))
    || value
      .get(..8)
      .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
}

fn decode_http_html(
  bytes: Vec<u8>,
  charset: Option<&str>,
  name: &str,
) -> Result<String, Box<dyn Error>> {
  if let Some((encoding, bom_len)) = Encoding::for_bom(&bytes) {
    let (text, _) = encoding.decode_without_bom_handling(&bytes[bom_len..]);
    return Ok(text.into_owned());
  }

  if let Some(label) = charset
    && let Some(encoding) = Encoding::for_label(label.as_bytes())
  {
    let (text, _, _) = encoding.decode(&bytes);
    return Ok(text.into_owned());
  }

  if bytes.contains(&0) {
    return Err(format!("{name} holds binary data, not HTML text.").into());
  }

  let (text, _, _) = UTF_8.decode(&bytes);
  Ok(text.into_owned())
}

fn prepare_svg_document(mut svg: String) -> (String, Option<u32>) {
  let bom_len = svg.len() - svg.trim_start_matches('\u{FEFF}').len();
  if bom_len > 0 {
    svg.drain(..bom_len);
  }
  let Some((tag_start, tag_end)) = find_svg_open_tag(&svg) else {
    return (
      format!(
        "<style>html,body{{margin:0;padding:0}}body>svg{{display:block;width:100%;height:auto}}</style>{svg}"
      ),
      None,
    );
  };
  let tag = &svg[tag_start..tag_end];
  let width_attr = svg_attr(tag, "width").and_then(parse_svg_px);
  let height_attr = svg_attr(tag, "height").and_then(parse_svg_px);
  let viewbox_attr = svg_attr(tag, "viewBox").or_else(|| svg_attr(tag, "viewbox"));
  let viewbox_width = viewbox_attr.and_then(|vb| {
    vb.split(|c: char| c.is_ascii_whitespace() || c == ',')
      .filter(|s| !s.is_empty())
      .nth(2)?
      .parse::<f64>()
      .ok()
      .filter(|&w| w >= 1.0)
  });

  let intrinsic_width = width_attr.or(viewbox_width).map(|w| w.round() as u32);

  if viewbox_attr.is_none()
    && let (Some(w), Some(h)) = (width_attr, height_attr)
  {
    let insert_at = if svg[..tag_end].ends_with('/') {
      tag_end - 1
    } else {
      tag_end
    };
    svg.insert_str(insert_at, &format!(" viewBox=\"0 0 {w} {h}\""));
  }

  let html = format!(
    "<style>html,body{{margin:0;padding:0}}body>svg{{display:block;width:100%;height:auto}}</style>{svg}"
  );
  (html, intrinsic_width)
}

fn find_svg_open_tag(svg: &str) -> Option<(usize, usize)> {
  let bytes = svg.as_bytes();
  let mut i = 0;
  while i + 4 <= bytes.len() {
    if bytes[i..].starts_with(b"<!--") {
      i = svg[i + 4..].find("-->").map(|n| i + 4 + n + 3)?;
      continue;
    }
    if bytes[i] == b'<'
      && bytes[i + 1..i + 4].eq_ignore_ascii_case(b"svg")
      && bytes
        .get(i + 4)
        .is_some_and(|b| b.is_ascii_whitespace() || matches!(*b, b'>' | b'/'))
    {
      let mut quote = None;
      for (offset, &byte) in bytes[i..].iter().enumerate() {
        match (quote, byte) {
          (None, b'>') => return Some((i, i + offset)),
          (None, b'"' | b'\'') => quote = Some(byte),
          (Some(open), _) if open == byte => quote = None,
          _ => {}
        }
      }
      return None;
    }
    i += 1;
  }
  None
}

fn parse_svg_px(raw: &str) -> Option<f64> {
  let trimmed = raw.trim();
  let num = trimmed.strip_suffix("px").unwrap_or(trimmed).trim();
  num
    .parse::<f64>()
    .ok()
    .filter(|&v| v.is_finite() && v >= 1.0)
}

pub(crate) fn svg_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
  for quote in ['"', '\''] {
    let needle = format!("{name}={quote}");
    let value = tag
      .match_indices(&needle)
      .find(|(at, _)| tag[..*at].ends_with(|before: char| before.is_ascii_whitespace()))
      .map(|(at, _)| &tag[at + needle.len()..]);
    if let Some(value) = value {
      return Some(&value[..value.find(quote)?]);
    }
  }
  None
}

/// The HTML of a file named on the command line, and its `file:` URL as named, so its relative
/// references resolve beside the name even when it is a symlink.
pub(crate) fn read_html_file(path: &Path) -> Result<(String, Url), Box<dyn Error>> {
  reject_non_html_extension(path)?;

  let with_path = |error: io::Error| format!("{}: {error}", path.display());
  let absolute = absolute_path(path).map_err(with_path)?;
  let location = Url::from_file_path(&absolute)
    .map_err(|()| format!("{} is not a local file", path.display()))?;

  let bytes = fs::read(&absolute).map_err(with_path)?;

  Ok((utf8_html(bytes, &path.display().to_string())?, location))
}

fn reject_non_html_extension(path: &Path) -> Result<(), Box<dyn Error>> {
  let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
    return Ok(());
  };
  let lower = ext.to_ascii_lowercase();
  let message = match lower.as_str() {
    "tsx" | "jsx" | "ts" | "js" | "mjs" | "cjs" | "mts" | "cts" => format!(
      "{} is a `.{lower}` file, and takumi renders HTML files (`.html`, `.htm`), not JavaScript or TypeScript. Render it to HTML first, or use `takumi-js` in JavaScript.",
      path.display()
    ),
    "md" | "markdown" | "mdx" => format!(
      "{} is a Markdown file, and takumi renders HTML files (`.html`, `.htm`). Convert it to HTML first, for example with `pandoc`.",
      path.display()
    ),
    "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "ico" | "avif" | "tif" | "tiff" | "pdf"
    | "css" | "scss" | "sass" | "less" | "json" | "yaml" | "yml" | "toml" | "woff" | "woff2"
    | "ttf" | "otf" | "ttc" => format!(
      "{} is a `.{lower}` file, not HTML. takumi renders HTML files (`.html`, `.htm`).",
      path.display()
    ),
    _ => return Ok(()),
  };

  Err(Box::new(UsageError(message)))
}

fn utf8_html(bytes: Vec<u8>, name: &str) -> Result<String, Box<dyn Error>> {
  if bytes.starts_with(&[0xFF, 0xFE, 0, 0]) || bytes.starts_with(&[0, 0, 0xFE, 0xFF]) {
    return Err(format!("{name} is UTF-32, and takumi reads HTML in UTF-8 only. Convert it first, for example with `iconv -f utf-32 -t utf-8`.").into());
  }

  if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
    return Err(format!("{name} is UTF-16, and takumi reads HTML in UTF-8 only. Convert it first, for example with `iconv -f utf-16 -t utf-8`.").into());
  }

  if bytes.contains(&0) {
    return Err(format!("{name} holds binary data, not HTML text.").into());
  }

  String::from_utf8(bytes).map_err(|_| {
    format!("{name} is not UTF-8, the only encoding takumi reads HTML in. Convert it first, for example with `iconv -f windows-1252 -t utf-8`.").into()
  })
}

static TEMP_OUTPUT_SEQ: AtomicU64 = AtomicU64::new(0);

fn format_output_parent_error(output: &Path, error: io::Error) -> String {
  match output
    .parent()
    .filter(|parent| !parent.as_os_str().is_empty() && !parent.is_dir())
  {
    Some(parent) if parent.exists() => {
      format!(
        "{}: {} is not a directory.",
        output.display(),
        parent.display()
      )
    }
    Some(parent) => format!(
      "{}: the directory {} does not exist. Create it before writing there.",
      output.display(),
      parent.display()
    ),
    None => format!("{}: {error}", output.display()),
  }
}

/// Stages writes in a `create_new` temp file (beside new outputs for atomic rename, or `0600` in
/// `env::temp_dir()` for existing paths so links, permissions, ownership, and FIFOs stay intact).
pub(crate) struct StagedOutput {
  target: PathBuf,
  temp_path: PathBuf,
  file: Option<File>,
  in_place: bool,
  committed: bool,
}

impl StagedOutput {
  /// Creates a uniquely named temporary file for `output` using `create_new`.
  pub(crate) fn create(output: &Path) -> Result<Self, Box<dyn Error>> {
    let in_place = fs::symlink_metadata(output).is_ok();
    let dir = if in_place {
      env::temp_dir()
    } else {
      output
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf()
    };
    let pid = process::id();

    for _ in 0..64 {
      let seq = TEMP_OUTPUT_SEQ.fetch_add(1, Ordering::Relaxed);
      let temp_path = dir.join(format!(".takumi-tmp-{pid}-{seq}"));
      let mut options = OpenOptions::new();
      options.write(true).create_new(true);
      #[cfg(unix)]
      if in_place {
        options.mode(0o600);
      }

      match options.open(&temp_path) {
        Ok(file) => {
          return Ok(Self {
            target: output.to_path_buf(),
            temp_path,
            file: Some(file),
            in_place,
            committed: false,
          });
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
        Err(error) if in_place => return Err(format!("{}: {error}", temp_path.display()).into()),
        Err(error) => return Err(format_output_parent_error(output, error).into()),
      }
    }

    Err(
      format!(
        "{}: could not allocate a unique temporary file.",
        output.display()
      )
      .into(),
    )
  }

  /// Takes the open file handle for writing directly from Rust.
  pub(crate) fn take_file(&mut self) -> Result<File, Box<dyn Error>> {
    self
      .file
      .take()
      .ok_or_else(|| "staged output file handle was already taken".into())
  }

  /// Closes the open file handle and returns the staged path so an external tool (such as
  /// `ffmpeg`) can write into it while [`StagedOutput`] still owns cleanup.
  pub(crate) fn release_for_external_writer(&mut self) -> &Path {
    self.file = None;
    &self.temp_path
  }

  /// Creates a staged file for `output`, writes `bytes`, and returns it uncommitted.
  pub(crate) fn stage_bytes(output: &Path, bytes: &[u8]) -> Result<Self, Box<dyn Error>> {
    log::info!(target: "takumi::output", "writing {}", output.display());
    let mut staged = Self::create(output)?;
    let mut file = staged.take_file()?;
    file
      .write_all(bytes)
      .and_then(|()| file.flush())
      .map_err(|error| format!("{}: {error}", output.display()))?;
    Ok(staged)
  }

  /// Publishes the staged bytes to the destination and cleans up the temporary file.
  pub(crate) fn commit(mut self) -> Result<(), Box<dyn Error>> {
    self.file = None;
    if self.in_place {
      let mut src = File::open(&self.temp_path)
        .map_err(|error| format!("{}: {error}", self.temp_path.display()))?;
      let mut dst = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&self.target)
        .map_err(|error| format!("{}: {error}", self.target.display()))?;
      io::copy(&mut src, &mut dst)
        .and_then(|_| dst.flush())
        .map_err(|error| format!("{}: {error}", self.target.display()))?;
      drop(src);
      let _ = fs::remove_file(&self.temp_path);
    } else {
      fs::rename(&self.temp_path, &self.target)
        .map_err(|error| format!("{}: {error}", self.target.display()))?;
    }
    self.committed = true;
    Ok(())
  }
}

impl Drop for StagedOutput {
  fn drop(&mut self) {
    if !self.committed {
      self.file = None;
      let _ = fs::remove_file(&self.temp_path);
    }
  }
}

/// Where the rendered file goes, or a list of what it would load instead.
#[derive(clap::Args)]
pub(crate) struct OutputArgs {
  /// The file to write, or `-` for standard output.
  #[arg(short, long)]
  output: Option<PathBuf>,

  /// Lists the files the document would load and whether it may, without rendering.
  #[arg(long)]
  pub(crate) list_resources: bool,
}

#[derive(Debug)]
pub(crate) struct UsageError(pub(crate) String);

impl std::fmt::Display for UsageError {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str(&self.0)
  }
}

impl Error for UsageError {}

impl OutputArgs {
  pub(crate) fn renders(&self) -> bool {
    !self.list_resources
  }

  pub(crate) fn has_output(&self) -> bool {
    self.output.is_some()
  }

  pub(crate) fn is_stdout(&self) -> bool {
    self.output.as_deref() == Some(Path::new("-"))
  }

  /// The file path being written to, or `None` when writing to standard output.
  pub(crate) fn file_path(&self) -> Option<&Path> {
    self.output.as_deref().filter(|_| !self.is_stdout())
  }

  pub(crate) fn extension(&self) -> Option<String> {
    let output = self.output.as_deref().filter(|_| !self.is_stdout())?;
    output.extension()?.to_str().map(str::to_ascii_lowercase)
  }

  /// Parses a `%d` (or zero-padded `%0Nd`) page-number pattern from `-o`, if present.
  pub(crate) fn page_pattern(&self) -> Result<Option<PagePattern>, UsageError> {
    let Some(path) = self
      .output
      .as_deref()
      .filter(|path| *path != Path::new("-"))
    else {
      return Ok(None);
    };
    PagePattern::parse(path)
  }

  pub(crate) fn write(
    &self,
    bytes: &[u8],
    is_text: bool,
    default_stdout: bool,
  ) -> Result<(), Box<dyn Error>> {
    let output = match self.output.as_deref() {
      Some(output) => output,
      None if default_stdout => Path::new("-"),
      None => return Err(UsageError("the command needs `-o` to write its output.".into()).into()),
    };

    if output != Path::new("-") {
      return StagedOutput::stage_bytes(output, bytes)?.commit();
    }

    log::info!(target: "takumi::output", "writing {}", output.display());

    let mut stdout = io::stdout().lock();

    if !is_text && stdout.is_terminal() {
      return Err("the output is binary and standard output is a terminal. Redirect it or pass a file to `-o`.".into());
    }

    stdout.write_all(bytes)?;
    Ok(())
  }
}

/// A validated `-o` pattern with one `%d` or `%0Nd` page-number placeholder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PagePattern {
  dir: PathBuf,
  prefix: Vec<u8>,
  width: usize,
  suffix: Vec<u8>,
}

impl PagePattern {
  pub(crate) fn parse(path: &Path) -> Result<Option<Self>, UsageError> {
    let Some(file_name) = path.file_name() else {
      return Ok(None);
    };
    let mut rest = file_name.as_encoded_bytes();
    let mut current = Vec::new();
    let mut slot: Option<(Vec<u8>, usize)> = None;
    let mut invalid = false;
    let mut duplicate = false;

    while let Some(pos) = rest.iter().position(|&b| b == b'%') {
      current.extend_from_slice(&rest[..pos]);
      let after = &rest[pos + 1..];
      match parse_percent(after) {
        Some((None, tail)) => {
          current.push(b'%');
          rest = tail;
        }
        Some((Some(width), tail)) => {
          if slot.is_some() {
            duplicate = true;
          } else {
            slot = Some((std::mem::take(&mut current), width));
          }
          rest = tail;
        }
        None => {
          invalid = true;
          rest = after;
        }
      }
    }

    // Without a valid `%d` / `%0Nd`, every `%` belongs to an ordinary filename.
    let Some((prefix, width)) = slot else {
      return Ok(None);
    };
    if duplicate {
      return Err(UsageError(format!(
        "output pattern `{}` must contain only one `%d` placeholder.",
        file_name.to_string_lossy()
      )));
    }
    if invalid {
      return Err(UsageError(format!(
        "output pattern `{}` has an invalid placeholder. Use `%d` or zero-padded `%03d` (1 to 16 digits) for the page number.",
        file_name.to_string_lossy()
      )));
    }
    current.extend_from_slice(rest);
    Ok(Some(Self {
      dir: path.parent().map(Path::to_path_buf).unwrap_or_default(),
      prefix,
      width,
      suffix: current,
    }))
  }

  pub(crate) fn format_path(&self, page_number: usize) -> PathBuf {
    let number = if self.width > 0 {
      format!("{page_number:0width$}", width = self.width)
    } else {
      page_number.to_string()
    };
    let mut bytes = Vec::with_capacity(self.prefix.len() + number.len() + self.suffix.len());
    bytes.extend_from_slice(&self.prefix);
    bytes.extend_from_slice(number.as_bytes());
    bytes.extend_from_slice(&self.suffix);
    // SAFETY: `prefix` and `suffix` come from `OsStr::as_encoded_bytes()` split only at ASCII
    // bytes (`%`, `d`, `0`..=`9`), and `number` is non-empty ASCII, so rejoining them preserves a
    // valid `OsStr` encoding on every platform.
    let name = unsafe { OsString::from_encoded_bytes_unchecked(bytes) };
    if self.dir.as_os_str().is_empty() {
      PathBuf::from(name)
    } else {
      self.dir.join(name)
    }
  }
}

/// Parses what follows `%`: `%%` (`None`), `%d` (`Some(0)`), or `%0Nd` (`Some(N)` for `1..=16`).
fn parse_percent(after: &[u8]) -> Option<(Option<usize>, &[u8])> {
  if let Some(tail) = after.strip_prefix(b"%") {
    return Some((None, tail));
  }
  if let Some(tail) = after.strip_prefix(b"d") {
    return Some((Some(0), tail));
  }
  let digits = after.strip_prefix(b"0")?;
  let end = digits.iter().position(|b| !b.is_ascii_digit())?;
  let tail = digits[end..].strip_prefix(b"d")?;
  let width = std::str::from_utf8(&digits[..end])
    .ok()?
    .parse::<usize>()
    .ok()?;
  (1..=16).contains(&width).then_some((Some(width), tail))
}

#[cfg(test)]
mod tests {
  use std::{fs, io::Write};

  use super::{StagedOutput, prepare_svg_document};

  #[test]
  fn a_quoted_bracket_does_not_end_the_svg_tag() {
    let svg = r#"<svg width="120" height="80" aria-label="a > b" fill="red"></svg>"#;
    let (html, width) = prepare_svg_document(svg.to_owned());

    assert_eq!(width, Some(120));
    assert!(
      html.contains(r#"aria-label="a > b" fill="red" viewBox="0 0 120 80"></svg>"#),
      "{html}"
    );
  }

  #[test]
  fn staged_output_is_unique_cleans_up_on_drop_and_preserves_siblings() {
    let dir = std::env::temp_dir().join(format!("takumi-staged-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let target = dir.join("promo.mp4");
    let sibling = dir.join("promo.partial.mp4");
    fs::write(&target, b"original").unwrap();
    fs::write(&sibling, b"user-sibling").unwrap();

    let first = StagedOutput::create(&target).unwrap();
    let mut second = StagedOutput::create(&target).unwrap();
    let first_tmp = first.temp_path.clone();
    let second_tmp = second.temp_path.clone();

    assert_ne!(first_tmp, second_tmp);
    assert_ne!(first_tmp, sibling);
    assert_ne!(second_tmp, sibling);
    assert!(first_tmp.exists());

    drop(first);
    assert!(!first_tmp.exists());
    assert_eq!(fs::read(&target).unwrap(), b"original");
    assert_eq!(fs::read(&sibling).unwrap(), b"user-sibling");

    let mut file = second.take_file().unwrap();
    file.write_all(b"replacement").unwrap();
    drop(file);
    second.commit().unwrap();

    assert!(!second_tmp.exists());
    assert_eq!(fs::read(&target).unwrap(), b"replacement");
    assert_eq!(fs::read(&sibling).unwrap(), b"user-sibling");

    let _ = fs::remove_dir_all(&dir);
  }

  #[test]
  fn staged_output_handles_long_destination_basename() {
    let dir = std::env::temp_dir().join(format!("takumi-staged-long-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let long_name = format!("{}.png", "a".repeat(236));
    let target = dir.join(&long_name);
    let mut staged = StagedOutput::create(&target).unwrap();
    let temp_name = staged.temp_path.file_name().unwrap().to_str().unwrap();
    assert!(temp_name.len() < 40, "temp name too long: {temp_name}");
    assert!(!temp_name.contains(&long_name));

    let mut file = staged.take_file().unwrap();
    file.write_all(b"long-ok").unwrap();
    drop(file);
    staged.commit().unwrap();

    assert_eq!(fs::read(&target).unwrap(), b"long-ok");
    let _ = fs::remove_dir_all(&dir);
  }

  #[cfg(unix)]
  #[test]
  fn staged_output_preserves_symlinks_to_existing_and_missing_files() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

    let dir = std::env::temp_dir().join(format!("takumi-staged-link-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("b")).unwrap();

    // 1. Symlink to an existing file: link stays a symlink, target keeps inode and mode.
    let existing_target = dir.join("b").join("existing.pdf");
    fs::write(&existing_target, b"old-existing").unwrap();
    fs::set_permissions(&existing_target, fs::Permissions::from_mode(0o640)).unwrap();
    let old_ino = fs::metadata(&existing_target).unwrap().ino();
    let link_existing = dir.join("existing-link.pdf");
    symlink(std::path::Path::new("b/existing.pdf"), &link_existing).unwrap();

    let mut staged = StagedOutput::create(&link_existing).unwrap();
    let temp_path = staged.temp_path.clone();
    let mut file = staged.take_file().unwrap();
    file.write_all(b"new-existing").unwrap();
    drop(file);
    staged.commit().unwrap();
    assert!(!temp_path.exists());
    assert!(
      fs::symlink_metadata(&link_existing)
        .unwrap()
        .file_type()
        .is_symlink()
    );
    assert_eq!(fs::read(&existing_target).unwrap(), b"new-existing");
    let target_meta = fs::metadata(&existing_target).unwrap();
    assert_eq!(target_meta.ino(), old_ino);
    assert_eq!(target_meta.permissions().mode() & 0o777, 0o640);

    // 2. Symlink to a missing (dangling) file: link stays a symlink and target is created.
    let dangling = dir.join("missing-link.pdf");
    let dangling_target = dir.join("b").join("actual.pdf");
    symlink(std::path::Path::new("b/actual.pdf"), &dangling).unwrap();
    let mut staged = StagedOutput::create(&dangling).unwrap();
    let temp_path = staged.temp_path.clone();
    let mut file = staged.take_file().unwrap();
    file.write_all(b"dangling-data").unwrap();
    drop(file);
    staged.commit().unwrap();
    assert!(!temp_path.exists());
    assert!(
      fs::symlink_metadata(&dangling)
        .unwrap()
        .file_type()
        .is_symlink()
    );
    assert_eq!(fs::read(&dangling_target).unwrap(), b"dangling-data");

    // 3. Existing writable file inside a read-only parent directory succeeds because staging
    // happens in temp_dir() rather than beside the target.
    let ro_dir = dir.join("readonly");
    fs::create_dir_all(&ro_dir).unwrap();
    let ro_file = ro_dir.join("out.png");
    fs::write(&ro_file, b"old-ro").unwrap();
    fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();
    let mut staged = StagedOutput::create(&ro_file).unwrap();
    let mut file = staged.take_file().unwrap();
    file.write_all(b"new-ro").unwrap();
    drop(file);
    staged.commit().unwrap();
    assert_eq!(fs::read(&ro_file).unwrap(), b"new-ro");
    fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o755)).unwrap();

    let _ = fs::remove_dir_all(&dir);
  }

  #[cfg(unix)]
  #[test]
  fn staged_output_writes_into_fifo_without_replacing_it() {
    use std::{io::Read, os::unix::fs::FileTypeExt, process::Command, thread};

    let dir = std::env::temp_dir().join(format!("takumi-staged-fifo-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let fifo = dir.join("out.fifo");
    let status = Command::new("mkfifo").arg(&fifo).status().unwrap();
    assert!(status.success(), "mkfifo failed");

    let mut staged = StagedOutput::create(&fifo).unwrap();
    let temp_path = staged.temp_path.clone();
    let mut file = staged.take_file().unwrap();
    file.write_all(b"fifo-payload").unwrap();
    drop(file);

    let fifo_for_reader = fifo.clone();
    let reader = thread::spawn(move || {
      let mut bytes = Vec::new();
      fs::File::open(&fifo_for_reader)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
      bytes
    });

    staged.commit().unwrap();
    assert_eq!(reader.join().unwrap(), b"fifo-payload");
    assert!(!temp_path.exists());
    assert!(fs::symlink_metadata(&fifo).unwrap().file_type().is_fifo());

    let _ = fs::remove_dir_all(&dir);
  }

  #[cfg(unix)]
  #[test]
  fn staged_output_preserves_existing_file_mode_on_failure_and_commit_and_uses_umask_for_new() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let dir = std::env::temp_dir().join(format!("takumi-staged-mode-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // Existing 0640 file: staged temp is 0600 in temp_dir; failed render (drop) leaves mode and
    // content intact; commit keeps mode and inode.
    let secret = dir.join("secret.pdf");
    fs::write(&secret, b"old-secret").unwrap();
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o640)).unwrap();
    let old_ino = fs::metadata(&secret).unwrap().ino();

    let mut failed = StagedOutput::create(&secret).unwrap();
    let failed_tmp = failed.temp_path.clone();
    let temp_mode = fs::metadata(&failed_tmp).unwrap().permissions().mode() & 0o777;
    assert_eq!(temp_mode, 0o600);
    let mut file = failed.take_file().unwrap();
    file.write_all(b"partial-secret").unwrap();
    drop(file);
    drop(failed);
    assert!(!failed_tmp.exists());
    assert_eq!(fs::read(&secret).unwrap(), b"old-secret");
    assert_eq!(
      fs::metadata(&secret).unwrap().permissions().mode() & 0o777,
      0o640
    );

    let mut staged = StagedOutput::create(&secret).unwrap();
    let committed_tmp = staged.temp_path.clone();
    let mut file = staged.take_file().unwrap();
    file.write_all(b"new-secret").unwrap();
    drop(file);
    staged.commit().unwrap();
    assert!(!committed_tmp.exists());
    assert_eq!(fs::read(&secret).unwrap(), b"new-secret");
    let final_meta = fs::metadata(&secret).unwrap();
    assert_eq!(final_meta.ino(), old_ino);
    assert_eq!(final_meta.permissions().mode() & 0o777, 0o640);

    // Existing group-writable 0660 file keeps 0660 even under a stricter umask like 0022.
    let shared = dir.join("shared.pdf");
    fs::write(&shared, b"old-shared").unwrap();
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o660)).unwrap();
    let mut staged = StagedOutput::create(&shared).unwrap();
    let mut file = staged.take_file().unwrap();
    file.write_all(b"new-shared").unwrap();
    drop(file);
    staged.commit().unwrap();
    assert_eq!(
      fs::metadata(&shared).unwrap().permissions().mode() & 0o777,
      0o660
    );

    // Brand-new file stages beside target and matches the process umask default.
    let baseline = dir.join("baseline.pdf");
    fs::File::create(&baseline).unwrap();
    let expected_default_mode = fs::metadata(&baseline).unwrap().permissions().mode() & 0o777;

    let fresh = dir.join("fresh.pdf");
    let mut staged = StagedOutput::create(&fresh).unwrap();
    assert_eq!(staged.temp_path.parent(), Some(dir.as_path()));
    let mut file = staged.take_file().unwrap();
    file.write_all(b"fresh-data").unwrap();
    drop(file);
    staged.commit().unwrap();
    let fresh_mode = fs::metadata(&fresh).unwrap().permissions().mode() & 0o777;
    assert_eq!(fresh_mode, expected_default_mode);

    let _ = fs::remove_dir_all(&dir);
  }

  #[cfg(unix)]
  #[test]
  fn page_pattern_preserves_non_utf8_filename_bytes() {
    use std::os::unix::ffi::OsStrExt;

    use super::{OsStr, PagePattern, Path};

    let raw = Path::new(OsStr::from_bytes(b"out/page-\xff-%02d.png"));
    let pattern = PagePattern::parse(raw)
      .unwrap()
      .expect("expected %02d in non-UTF-8 filename to parse as page pattern");
    assert_eq!(
      pattern.format_path(3).as_os_str().as_bytes(),
      b"out/page-\xff-03.png"
    );

    let literal = Path::new(OsStr::from_bytes(b"100%-\xff.png"));
    assert_eq!(PagePattern::parse(literal).unwrap(), None);
  }
}
