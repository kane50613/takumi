//! `takumi`: renders HTML and CSS to images, animations, video, contact sheets, and PDFs.
//! See `DESIGN.md` for the conventions every command follows, and [`sandbox`] for what a
//! document may read.

mod animation;
mod completions;
mod css;
mod document;
mod image;
mod input;
mod logger;
mod net;
mod paint;
mod pdf;
mod product;
mod sandbox;
mod selector;
mod shell;
mod stylesheet;
mod upgrade;

use std::{env, error::Error, ffi::OsString, path::Path, process::ExitCode, thread};

use clap::{
  ArgMatches, Args as _, CommandFactory, FromArgMatches, Parser, Subcommand,
  error::{ContextKind, ContextValue, ErrorKind},
  parser::ValueSource,
};
use takumi::prelude::RENDER_STACK_SIZE;

use crate::{
  animation::{
    AnimationOptions, AnimationOutput, BuiltinAnimationFormat, parse_sheet_count,
    timeline::{parse_positive_time, parse_time},
  },
  completions::CompletionsArgs,
  css::CssArgs,
  image::{Format, ImageFormat, ViewportArgs, render_animation, render_image, render_sheet},
  input::{InputArgs, InputOptions, OutputArgs, UsageError, is_http_url},
  logger::{LogLevel, Logger},
  paint::PaintArgs,
  pdf::{PageImageOptions, PdfFlags},
  product::Files,
  selector::ElementSelector,
  shell::Shell,
  upgrade::UpgradeArgs,
};

const HELP_TEXT: &str = "\
takumi draws HTML and CSS as a picture, a video, or a PDF. No browser needed.

  takumi card.html -o card.png              1200 px wide, as tall as the content
  takumi card.html -o card.webp --width 1200 --height 630 --dpr 2
  takumi promo.html -o promo.mp4            CSS @keyframes video (needs ffmpeg)
  takumi promo.html -o sheet.png --sheet    9 frames in one labeled grid
  takumi report.html -o report.pdf          A4 pages, text stays selectable
  takumi report.html -o report.pdf --page \"A4 landscape\" --margin 2cm
  takumi report.html -o page-%d.png         One picture per page, like the PDF
  takumi https://example.com -o site.png    Draws the HTML the server sends
  echo \"<h1>Hi</h1>\" | takumi - -o hi.png

The name after -o decides the format (or --format): png jpg webp svg pdf
animated: gif apng, webp with --fps, video: mp4 webm mov

Pictures
  --width <px>          Width of the page [1200]
  --height <px>         Height [that of the content]
  --dpr <n>             Pixels for each CSS pixel, 2 for retina screens [1]
  --selector <css>      Only the first element that matches, such as .card
  --color-scheme dark   As on a screen in dark mode
  --quality <0-100>     Smaller files. JPEG 75, WebP lossless without it
  --at <time>           Render a still frame at a CSS time, such as 1.5s
Animation and video
  --fps <n>             Frames per second [30]
  --duration <time>     Length of the clip, such as 3s or 500ms [auto]
  --from, --to <time>   Slice the animation timeline [0s..auto]
  --sheet [n]           Grid of n frames with timestamps [9] (png, jpg, webp)
PDF
  --page <size>         A4, letter, \"A4 landscape\", \"100mm 150mm\" [A4]
  --margin <css>        Such as 2cm or \"1cm 2cm\" [1cm]
  --header, --footer <file>   HTML on each page, class pageNumber is the number
  --pages <list>        Only these pages, such as 1-3,8
  --standard <name>     PDF/A or PDF/UA for archives, such as 3b or ua1
Fonts and files
  --font <file or dir>  Adds a font or folder. Installed fonts are NOT read, the
                        built-in covers Latin only. @font-face works too
  --css <file or rules> Extra CSS after the page (rules when it contains `{`)
  --allow-read <dir>    Lets the page read files outside its own folder
  --allow-net           Lets a local file fetch public http/https resources
  --deny-warnings       Fails when a font, a picture or a style is missing

What a page may use: flex, grid, tables, gradients, filters, @media, @page,
@keyframes, data-start/data-duration, break-inside, CSS variables. Backgrounds stay transparent where
none is set. Tailwind: write tw=\"p-4 bg-red-500\" in place of class.
Not: JavaScript (URLs draw the HTML the server sends).

  takumi paint card.html    What is drawn and where, as text: finds cut text
  takumi css [name]         List supported CSS, or look up one property

More flags: --root --list-resources --log --quiet, and for PDF --title --author
--creation-date --outline --background --attach --no-tagged --uncovered-text
Docs: https://takumi.kane.tw/docs/cli/reference";

const MISTAKES: &[(&str, &str)] = &[
  ("--landscape", "Use `--page \"A4 landscape\"` instead."),
  ("--page-size", "Use `--page <size>` instead."),
  ("--size", "Use `--page <size>` instead."),
  ("--scale", "Use `--dpr <n>` instead."),
  (
    "--fonts",
    "Use `--font <file or dir>` (repeatable) instead.",
  ),
  ("--font-dir", "Use `--font <file or dir>` instead."),
  ("--strict", "Use `--deny-warnings` instead."),
  (
    "--transparent",
    "Backgrounds stay transparent in PNG/WebP when unset in CSS.",
  ),
  ("-w", "Use `--width <px>` instead."),
];

#[derive(Clone, Copy)]
enum FlagScope {
  Screen,
  Raster,
  StillRaster,
  Quality,
  Still,
  Animation,
  Sheet,
  PagedLayout,
  PdfOnly,
}

const FLAG_SCOPES: &[(&str, &str, FlagScope)] = &[
  ("width", "--width", FlagScope::Screen),
  ("height", "--height", FlagScope::Screen),
  ("dpr", "--dpr", FlagScope::Raster),
  ("color_scheme", "--color-scheme", FlagScope::Screen),
  ("quality", "--quality", FlagScope::Quality),
  ("selector", "--selector", FlagScope::StillRaster),
  ("at", "--at", FlagScope::Still),
  ("fps", "--fps", FlagScope::Animation),
  ("duration", "--duration", FlagScope::Animation),
  ("from", "--from", FlagScope::Animation),
  ("to", "--to", FlagScope::Animation),
  ("sheet", "--sheet", FlagScope::Sheet),
  ("page", "--page", FlagScope::PagedLayout),
  ("margin", "--margin", FlagScope::PagedLayout),
  ("pages", "--pages", FlagScope::PagedLayout),
  ("background", "--background", FlagScope::PagedLayout),
  ("title", "--title", FlagScope::PdfOnly),
  ("authors", "--author", FlagScope::PdfOnly),
  ("outline", "--outline", FlagScope::PdfOnly),
  ("uncovered_text", "--uncovered-text", FlagScope::PdfOnly),
  ("header", "--header", FlagScope::PagedLayout),
  ("footer", "--footer", FlagScope::PagedLayout),
  ("standards", "--standard", FlagScope::PdfOnly),
  ("no_tagged", "--no-tagged", FlagScope::PdfOnly),
  ("attachments", "--attach", FlagScope::PdfOnly),
  ("creation_date", "--creation-date", FlagScope::PdfOnly),
];

#[derive(Parser)]
#[command(name = "takumi", version, infer_subcommands = false, override_help = HELP_TEXT)]
struct Cli {
  #[command(subcommand)]
  command: Option<Command>,

  #[command(flatten)]
  render: RenderArgs,

  #[arg(short, long, global = true)]
  quiet: bool,

  #[arg(long, global = true, value_name = "LEVEL")]
  log: Option<LogLevel>,

  #[arg(long, global = true)]
  deny_warnings: bool,
}

#[derive(Subcommand)]
enum Command {
  Css(CssArgs),
  Paint(PaintArgs),
  Upgrade(UpgradeArgs),
  Completions(CompletionsArgs),
}

#[derive(clap::Args)]
struct RenderArgs {
  input: Option<OsString>,

  #[command(flatten)]
  options: InputOptions,

  #[command(flatten)]
  output: OutputArgs,

  #[arg(long, value_parser = Format::parse)]
  format: Option<Format>,

  #[command(flatten)]
  viewport: ViewportArgs,

  #[arg(long, value_parser = clap::value_parser!(u8).range(0..=100))]
  quality: Option<u8>,

  #[arg(long, value_name = "SELECTOR", value_parser = ElementSelector::parse)]
  selector: Option<ElementSelector>,

  #[arg(long, value_name = "TIME", value_parser = parse_time)]
  at: Option<u64>,

  #[arg(long, value_parser = clap::value_parser!(u32).range(1..=240))]
  fps: Option<u32>,

  #[arg(long, value_name = "TIME", value_parser = parse_positive_time)]
  duration: Option<u64>,

  #[arg(long, value_name = "TIME", value_parser = parse_time)]
  from: Option<u64>,

  #[arg(long, value_name = "TIME", value_parser = parse_time)]
  to: Option<u64>,

  #[arg(
    long,
    value_name = "COUNT",
    num_args = 0..=1,
    default_missing_value = "9",
    require_equals = false,
    value_parser = parse_sheet_count
  )]
  sheet: Option<u32>,

  #[command(flatten)]
  pdf: PdfFlags,
}

impl RenderArgs {
  fn animation_options(&self) -> AnimationOptions {
    AnimationOptions {
      fps: self.fps,
      duration_ms: self.duration,
      from_ms: self.from,
      to_ms: self.to,
      quality: self.quality,
    }
  }

  fn run(mut self, matches: &ArgMatches, deny_warnings: bool) -> Result<(), Box<dyn Error>> {
    let Some(input_path) = self.input.take() else {
      eprintln!("{HELP_TEXT}");
      return Err(Box::new(SilentExit(2)));
    };

    let input_text = input_path.to_string_lossy();
    if !is_input_token(&input_text) {
      return Err(Box::new(UsageError(format!(
        "unknown command `{input_text}`. Commands: css, paint, upgrade, completions. To render a file named `{input_text}`, pass `./{input_text}`."
      ))));
    }

    let animation = self.animation_options();
    let page_pattern = self.output.page_pattern()?;
    let parsed_format = self.choose_format(matches)?;
    if self.at.is_some() && animation.has_timeline_flags() {
      return Err(Box::new(UsageError(
        "`--at` cannot be combined with `--fps`, `--duration`, `--from`, or `--to`.".into(),
      )));
    }
    if page_pattern.is_some() {
      match parsed_format {
        Format::Pdf => {
          return Err(Box::new(UsageError(
            "`%d` page numbering is for image output (png, jpg, webp, svg), not PDF. Write a single `.pdf` file instead."
              .to_owned(),
          )));
        }
        Format::Animated(_) => {
          return Err(Box::new(UsageError(
            "`%d` page numbering is for still image formats (png, jpg, webp, svg), not animated or video output. Write a single file instead."
              .to_owned(),
          )));
        }
        Format::Image(_) => {}
      }
    }

    let is_sheet = self.sheet.is_some();
    let format = match parsed_format {
      Format::Image(ImageFormat::Webp)
        if !is_sheet && page_pattern.is_none() && animation.has_timeline_flags() =>
      {
        Format::Animated(AnimationOutput::Builtin(BuiltinAnimationFormat::Webp))
      }
      other => other,
    };
    check_flags_for(matches, format, is_sheet, page_pattern.is_some())?;

    let files = Files {
      input: InputArgs::new(input_path, self.options),
      output: self.output,
    };

    if let Some(count) = self.sheet {
      let Format::Image(image_format) = format else {
        unreachable!("validated by check_flags_for")
      };
      return render_sheet(
        files,
        &self.viewport,
        animation,
        count,
        image_format,
        deny_warnings,
      );
    }

    match (format, page_pattern) {
      (Format::Pdf, _) => self.pdf.run(files, self.at, deny_warnings),
      (Format::Image(image_format), Some(pattern)) => self.pdf.run_page_images(
        files,
        PageImageOptions {
          pattern,
          format: image_format,
          dpr: self.viewport.dpr,
          quality: self.quality,
          at_ms: self.at,
        },
        deny_warnings,
      ),
      (Format::Image(image_format), None) => render_image(
        files,
        &self.viewport,
        self.quality,
        self.selector,
        self.at,
        image_format,
        deny_warnings,
      ),
      (Format::Animated(animated_format), _) => render_animation(
        files,
        &self.viewport,
        animation,
        animated_format,
        deny_warnings,
      ),
    }
  }

  fn choose_format(&self, matches: &ArgMatches) -> Result<Format, Box<dyn Error>> {
    let usage = |message: String| -> Box<dyn Error> { Box::new(UsageError(message)) };

    match (self.format, self.output.extension().as_deref()) {
      (Some(format), _) => Ok(format),
      (None, Some(extension)) => Format::parse(extension).map_err(|_| {
        usage(format!(
          "`.{extension}` is not a format takumi writes. Use png, jpg, webp, svg, gif, apng, mp4, webm, mov, or pdf, or pass `--format`."
        ))
      }),
      (None, None) if !self.output.renders() => {
        let has_pdf = FLAG_SCOPES.iter().any(|&(id, _, scope)| {
          matches!(scope, FlagScope::PagedLayout | FlagScope::PdfOnly)
            && matches.value_source(id) == Some(ValueSource::CommandLine)
        });
        Ok(if has_pdf { Format::Pdf } else { Format::PNG })
      }
      (None, None) if self.output.is_stdout() => {
        Err(usage("writing to standard output needs `--format`.".into()))
      }
      (None, None) if self.output.has_output() => Err(usage(
        "the output has no extension. Add png, jpg, webp, svg, gif, apng, mp4, webm, mov, or pdf, or pass `--format`."
          .into(),
      )),
      (None, None) => Err(usage("the command needs `-o` to write its output.".into())),
    }
  }
}

fn check_flags_for(
  matches: &ArgMatches,
  format: Format,
  is_sheet: bool,
  paged_images: bool,
) -> Result<(), Box<dyn Error>> {
  for &(id, flag, scope) in FLAG_SCOPES {
    if matches.value_source(id) != Some(ValueSource::CommandLine) {
      continue;
    }
    let message = match (format, paged_images, scope) {
      (
        Format::Pdf,
        _,
        FlagScope::Screen
        | FlagScope::Raster
        | FlagScope::StillRaster
        | FlagScope::Quality
        | FlagScope::Sheet,
      ) => {
        format!("`{flag}` belongs to image output, not PDF. Write to an image file such as `.png`.")
      }
      (Format::Image(_), true, FlagScope::Sheet) => {
        format!(
          "`{flag}` writes a single contact sheet image and cannot be combined with `%d` page numbering."
        )
      }
      (Format::Image(_), true, FlagScope::Animation) => {
        format!(
          "`{flag}` belongs to animated or video output, not `%d` paged images. Write to a single animated or video file instead."
        )
      }
      (Format::Pdf | Format::Image(_), false, FlagScope::Animation) if !is_sheet => format!(
        "`{flag}` belongs to animated or video output. Write to `.gif`, `.apng`, `.mp4`, `.webm`, `.mov`, or `.webp` with `--fps`, or pass `--sheet`."
      ),
      (Format::Image(ImageFormat::Svg) | Format::Animated(_), _, FlagScope::Sheet) => {
        format!("`{flag}` writes a contact sheet image. Use a `.png`, `.jpg`, or `.webp` output.")
      }
      (Format::Image(ImageFormat::Svg), _, FlagScope::Raster | FlagScope::StillRaster) => format!(
        "`{flag}` applies to raster images, not SVG. Drop `{flag}`, or write png, jpg, or webp."
      ),
      (Format::Image(_), true, FlagScope::Screen | FlagScope::StillRaster) => {
        format!(
          "`{flag}` belongs to single-page image output, not paged images. Use `--page <size>` for page dimensions."
        )
      }
      (_, _, FlagScope::StillRaster) if is_sheet => {
        format!("`{flag}` cannot be combined with `--sheet`.")
      }
      (_, _, FlagScope::Still) if is_sheet => {
        format!("`{flag}` cannot be combined with `--sheet`.")
      }
      (Format::Animated(_), _, FlagScope::StillRaster) => format!(
        "`{flag}` applies to still raster images, not animations. Drop `{flag}`, or write a still png, jpg, or webp."
      ),
      (Format::Animated(_), _, FlagScope::Still) => format!(
        "`{flag}` writes one still frame, not an animation. Write to `.png`, `.jpg`, `.webp`, `.svg`, or `.pdf`."
      ),
      (
        Format::Animated(AnimationOutput::Builtin(BuiltinAnimationFormat::Webp)),
        _,
        FlagScope::Quality,
      ) => continue,
      (Format::Animated(_), _, FlagScope::Quality) => {
        format!("`{flag}` applies to JPEG and WebP, not this animated or video format.")
      }
      (Format::Image(_), true, FlagScope::PdfOnly) => {
        format!("`{flag}` belongs to PDF output, not paged images. Write to a `.pdf` file.")
      }
      (Format::Image(_), false, FlagScope::PagedLayout | FlagScope::PdfOnly)
      | (Format::Animated(_), _, FlagScope::PagedLayout | FlagScope::PdfOnly) => {
        format!("`{flag}` belongs to PDF output, not image. Write to a `.pdf` file.")
      }
      _ => continue,
    };
    return Err(Box::new(UsageError(message)));
  }
  Ok(())
}

#[derive(Debug)]
struct SilentExit(u8);

impl std::fmt::Display for SilentExit {
  fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    Ok(())
  }
}

impl Error for SilentExit {}

enum ParseOutcome {
  Clap(clap::Error),
  Usage(UsageError),
}

/// Runs the command on a thread with the stack a render needs. The main thread has 1 MiB on Windows.
fn main() -> ExitCode {
  match thread::Builder::new()
    .stack_size(RENDER_STACK_SIZE)
    .spawn(run)
  {
    Ok(command) => command.join().unwrap_or(ExitCode::FAILURE),
    Err(error) => {
      eprintln!("error: could not start the render thread: {error}");
      ExitCode::FAILURE
    }
  }
}

fn run() -> ExitCode {
  let (cli, matches) = match parse_cli(env::args_os()) {
    Ok(parsed) => parsed,
    Err(ParseOutcome::Clap(error)) => {
      let _ = error.print();
      return ExitCode::from(u8::try_from(error.exit_code()).unwrap_or(2));
    }
    Err(ParseOutcome::Usage(error)) => {
      eprintln!("error: {error}");
      return ExitCode::from(2);
    }
  };

  if let Err(error) = Logger::install(cli.log, cli.quiet) {
    eprintln!("error: {error}");
    return ExitCode::FAILURE;
  }

  let result = match cli.command {
    Some(Command::Css(args)) => args.run(),
    Some(Command::Paint(args)) => args.run(cli.deny_warnings),
    Some(Command::Upgrade(args)) => args.run(),
    Some(Command::Completions(args)) => args.run(Cli::command()),
    None => cli.render.run(&matches, cli.deny_warnings),
  };

  match result {
    Ok(()) => ExitCode::SUCCESS,
    Err(error) => {
      if let Some(silent) = error.downcast_ref::<SilentExit>() {
        return ExitCode::from(silent.0);
      }
      eprintln!("error: {error}");
      exit_code(error.as_ref())
    }
  }
}

fn parse_cli(args: impl IntoIterator<Item = OsString>) -> Result<(Cli, ArgMatches), ParseOutcome> {
  let raw: Vec<OsString> = args.into_iter().collect();

  if let Some(message) = check_removed_subcommand(&raw) {
    return Err(ParseOutcome::Usage(UsageError(message)));
  }

  let matches = Cli::command()
    .try_get_matches_from(&raw)
    .map_err(explain_mistake)?;
  if let Some((command, _)) = matches.subcommand()
    && let Some(flag) = render_flag(&matches)
  {
    return Err(ParseOutcome::Usage(UsageError(format!(
      "`--{flag}` goes after `{command}`: `takumi {command} <input> --{flag} …`."
    ))));
  }
  let cli = Cli::from_arg_matches(&matches).map_err(ParseOutcome::Clap)?;
  Ok((cli, matches))
}

/// A flag of a render on the command line, before any subcommand.
fn render_flag(matches: &ArgMatches) -> Option<String> {
  RenderArgs::augment_args(clap::Command::new("render"))
    .get_arguments()
    .find(|argument| {
      matches.value_source(argument.get_id().as_str()) == Some(ValueSource::CommandLine)
    })
    .and_then(|argument| argument.get_long().map(str::to_owned))
}

fn check_removed_subcommand(raw: &[OsString]) -> Option<String> {
  let removed = raw.get(1)?.to_str()?;
  if !matches!(removed, "image" | "pdf" | "render") {
    return None;
  }
  let mut arguments = raw[2..]
    .iter()
    .map(|argument| Shell::NATIVE.quote(&argument.to_string_lossy()))
    .collect::<Vec<_>>();
  let names_pdf = |argument: &OsString| {
    Path::new(argument)
      .extension()
      .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
  };
  if removed == "pdf" && !raw[2..].iter().any(names_pdf) {
    arguments.push("--format pdf".to_owned());
  }
  let suggested = if arguments.is_empty() {
    "takumi <input> -o <output>".to_owned()
  } else {
    format!("takumi {}", arguments.join(" "))
  };
  if removed == "render" {
    return Some(format!(
      "there is no `takumi render` subcommand. Run `{suggested}`."
    ));
  }
  Some(format!(
    "`takumi {removed}` was removed. Run `{suggested}`."
  ))
}

fn explain_mistake(error: clap::Error) -> ParseOutcome {
  if error.kind() == ErrorKind::UnknownArgument
    && let Some(ContextValue::String(raw_flag)) = error.get(ContextKind::InvalidArg)
  {
    let flag = raw_flag
      .split_once('=')
      .map_or(raw_flag.as_str(), |(k, _)| k);
    if let Some((_, hint)) = MISTAKES.iter().find(|(wrong, _)| *wrong == flag) {
      return ParseOutcome::Usage(UsageError(format!("unknown flag `{flag}`. {hint}")));
    }
  }
  ParseOutcome::Clap(error)
}

fn is_input_token(token: &str) -> bool {
  token == "-"
    || is_http_url(token)
    || token.contains('.')
    || token.contains('/')
    || (cfg!(windows) && token.contains('\\'))
}

fn exit_code(error: &(dyn Error + 'static)) -> ExitCode {
  if error.is::<UsageError>() {
    return ExitCode::from(2);
  }

  ExitCode::FAILURE
}
