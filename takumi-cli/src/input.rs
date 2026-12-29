//! The flags every product shares: the input and what it may read, and where the output goes.

use std::{
  env,
  error::Error,
  fs,
  io::{self, BufWriter, IsTerminal, Read, Write},
  path::{Path, PathBuf},
  process,
};

use clap::ValueHint;
use takumi::prelude::{FontResource, Fonts};
use url::Url;

use crate::sandbox::{Sandbox, absolute_path, directory_url};

/// The font text falls back to when the document loads none of its own.
const DEFAULT_FONT: &[u8] = include_bytes!("../assets/Geist[wght].woff2");

/// The input document, the fonts the command line names, and the directories it may read.
#[derive(clap::Args)]
pub(crate) struct InputArgs {
  /// The HTML file to render, or `-` to read it from standard input.
  input: PathBuf,

  /// A font file to register, such as a `.ttf`, `.ttc`, or `.woff2`, which CSS names by the
  /// family name inside the file. Fonts installed on the system are not read. Without this
  /// flag or an `@font-face` rule, text draws in the built-in Geist, which covers Latin. Repeat
  /// it for more fonts.
  #[arg(long = "font", value_name = "FILE")]
  fonts: Vec<PathBuf>,

  /// The directory the document may read files from. Defaults to the input file's directory,
  /// and to none when the input is standard input.
  #[arg(long, value_name = "DIR", value_hint = ValueHint::DirPath)]
  root: Option<PathBuf>,

  /// Another directory the document may read files from. Repeat it for more.
  #[arg(long = "allow-read", value_name = "DIR", value_hint = ValueHint::DirPath)]
  allow_read: Vec<PathBuf>,
}

/// The HTML an [`InputArgs`] names and the URL its relative references start from.
pub(crate) struct Input {
  pub(crate) html: String,
  pub(crate) location: Url,
  pub(crate) sandbox: Sandbox,
}

impl InputArgs {
  /// Whether the input is `-`, standard input.
  pub(crate) fn is_stdin(&self) -> bool {
    self.input == Path::new("-")
  }

  /// Reads the input and sets up the sandbox its document reads through.
  pub(crate) fn read(&self) -> Result<Input, Box<dyn Error>> {
    let (html, location, default_root) = if self.is_stdin() {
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
      )
    } else {
      let (html, location) = read_html_file(&self.input)?;
      let directory = location
        .to_file_path()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf));

      (html, location, directory)
    };
    let roots = self.root.clone().or(default_root).into_iter();
    let sandbox = Sandbox::new(roots.chain(self.allow_read.iter().cloned()))?;

    Ok(Input {
      html,
      location,
      sandbox,
    })
  }

  /// The default font and the fonts the command line names.
  pub(crate) fn fonts(&self) -> Result<Fonts, Box<dyn Error>> {
    let mut fonts = Fonts::default();

    fonts.register(FontResource::new(DEFAULT_FONT))?;

    for path in &self.fonts {
      let bytes =
        fs::read(path).map_err(|error| format!("`--font {}`: {error}", path.display()))?;

      fonts
        .register(FontResource::new(bytes))
        .map_err(|error| format!("`--font {}`: {error}", path.display()))?;
    }

    Ok(fonts)
  }
}

/// The HTML of a file named on the command line, and its `file:` URL as named, so its relative
/// references resolve beside the name even when it is a symlink.
pub(crate) fn read_html_file(path: &Path) -> Result<(String, Url), Box<dyn Error>> {
  let with_path = |error: io::Error| format!("{}: {error}", path.display());
  let absolute = absolute_path(path).map_err(with_path)?;
  let location = Url::from_file_path(&absolute)
    .map_err(|()| format!("{} is not a local file", path.display()))?;

  let bytes = fs::read(&absolute).map_err(with_path)?;

  Ok((utf8_html(bytes, &path.display().to_string())?, location))
}

/// The HTML in `bytes`, read from `name`.
///
/// Approximate: a browser decodes HTML in the encoding a `<meta charset>` declares, where this
/// takes UTF-8 alone.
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
  #[arg(short, long, required_unless_present = "list_resources")]
  output: Option<PathBuf>,

  /// Lists the files the document would load and whether it may, without rendering. Each line
  /// holds its kind, status, and URL, then why when it may not load, separated by tabs. An
  /// `invalid` line holds the reference as written in place of a URL, and no reason.
  #[arg(long)]
  pub(crate) list_resources: bool,
}

/// A command line that names something takumi cannot do, such as an output format it does not
/// write, as clap reports a malformed one.
#[derive(Debug)]
pub(crate) struct UsageError(pub(crate) String);

impl std::fmt::Display for UsageError {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str(&self.0)
  }
}

impl Error for UsageError {}

impl OutputArgs {
  /// Whether the command writes a file rather than listing resources.
  pub(crate) fn renders(&self) -> bool {
    !self.list_resources
  }

  /// Whether the output goes to standard output.
  pub(crate) fn is_stdout(&self) -> bool {
    self.output.as_deref() == Some(Path::new("-"))
  }

  /// The lowercase extension of the output file, none for standard output or no output.
  pub(crate) fn extension(&self) -> Option<String> {
    let output = self.output.as_deref().filter(|_| !self.is_stdout())?;

    output.extension()?.to_str().map(str::to_ascii_lowercase)
  }

  /// Publishes the output only after rendering and the warning check succeed.
  pub(crate) fn write(
    &self,
    is_text: bool,
    render: impl FnOnce(&mut dyn Write) -> Result<(), Box<dyn Error>>,
  ) -> Result<(), Box<dyn Error>> {
    let Some(output) = self.output.as_deref() else {
      return Err(UsageError("the command needs `-o` to write its output.".into()).into());
    };

    if !self.is_stdout() {
      let pid = process::id();
      let mut temporary = output.as_os_str().to_owned();
      temporary.push(format!(".{pid}.tmp"));
      let file = fs::File::create_new(&temporary).map_err(|error| {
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
      })?;
      let result = (|| -> Result<(), Box<dyn Error>> {
        let mut writer = BufWriter::new(file);
        render(&mut writer)?;
        writer.flush()?;
        let bytes = writer.get_ref().metadata()?.len();
        drop(writer);
        log::info!(target: "takumi::render", "rendered {bytes} bytes");
        log::info!(target: "takumi::output", "writing {}", output.display());
        if fs::symlink_metadata(output).is_ok() {
          // Keep the existing file's permissions, links and ownership.
          let mut source = fs::File::open(&temporary)?;
          let mut dest = fs::File::create(output)?;
          io::copy(&mut source, &mut dest)?;
          drop(source);
          fs::remove_file(&temporary)?;
        } else {
          fs::rename(&temporary, output)?;
        }
        Ok(())
      })();
      if result.is_err() {
        let _ = fs::remove_file(temporary);
      }
      return result;
    }

    let mut stdout = io::stdout().lock();

    if !is_text && stdout.is_terminal() {
      return Err("the output is binary and standard output is a terminal. Redirect it or pass a file to `-o`.".into());
    }

    let mut bytes = Vec::new();
    render(&mut bytes)?;
    log::info!(target: "takumi::render", "rendered {} bytes", bytes.len());
    log::info!(target: "takumi::output", "writing {}", output.display());
    stdout.write_all(&bytes)?;

    Ok(())
  }
}
