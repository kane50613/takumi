//! The flags every product shares: the input and what it may read, and where the output goes.

use std::{
  env,
  error::Error,
  ffi::{OsStr, OsString},
  fs,
  io::{self, IsTerminal, Read, Write},
  path::{Path, PathBuf},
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

    log::info!(target: "takumi::output", "writing {}", output.display());

    if output != Path::new("-") {
      return fs::write(output, bytes).map_err(|error| {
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
        .into()
      });
    }

    let mut stdout = io::stdout().lock();

    if !is_text && stdout.is_terminal() {
      return Err("the output is binary and standard output is a terminal. Redirect it or pass a file to `-o`.".into());
    }

    stdout.write_all(bytes)?;
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use super::prepare_svg_document;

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
}
