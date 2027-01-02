//! What `--log` prints: a line to standard error for each step of a render, with the time since
//! the command began.

use std::{
  collections::HashSet,
  error::Error,
  fmt,
  sync::{
    Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
  },
  time::Instant,
};

use log::{Level, LevelFilter, Log, Metadata, Record, SetLoggerError};
use takumi_core::{
  RenderOptions,
  diagnostics::{WarningKind, Warnings},
};

/// The prefix of every target takumi logs under, which the stage name follows.
const TARGET_PREFIX: &str = "takumi::";

/// How much of a render `--log` prints.
#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum LogLevel {
  /// One line per stage: the input, its resources, the render, the output.
  Info,
  /// Each resource loaded, each page, and each font family or image the render found missing.
  Debug,
}

/// Whether `--list-resources` runs, which marks every font file failed to reach its fallbacks, so
/// every family it names looks missing.
static LISTING: AtomicBool = AtomicBool::new(false);

/// The distinct warnings the command has raised, which `-q` hides and still counts.
static WARNINGS: AtomicUsize = AtomicUsize::new(0);

/// Whether `-q` was passed, hiding warnings and the completion summary line.
static QUIET: AtomicBool = AtomicBool::new(false);

/// The failure `--deny-warnings` turns a command's warnings into.
#[derive(Debug)]
pub(crate) struct DeniedWarnings(usize);

impl fmt::Display for DeniedWarnings {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    write!(
      formatter,
      "`--deny-warnings` is set and the command raised {} {}, so it wrote nothing. Fix each one, or drop the flag to write the output anyway.",
      self.0,
      if self.0 == 1 { "warning" } else { "warnings" }
    )
  }
}

impl Error for DeniedWarnings {}

/// Writes takumi's own log records to standard error.
pub(crate) struct Logger {
  started: Instant,
  /// Whether `-q` hides warnings, which `--log` leaves on.
  quiet: bool,
  /// The warnings and `debug` lines already printed, since a render reaches the same one many times.
  printed: Mutex<HashSet<String>>,
}

impl Logger {
  /// Starts logging at `level`, or warnings alone without one, which `quiet` hides.
  pub(crate) fn install(level: Option<LogLevel>, quiet: bool) -> Result<(), SetLoggerError> {
    let filter = match level {
      Some(LogLevel::Debug) => LevelFilter::Debug,
      Some(LogLevel::Info) => LevelFilter::Info,
      None => LevelFilter::Warn,
    };

    QUIET.store(quiet, Ordering::Relaxed);
    log::set_logger(Box::leak(Box::new(Self {
      started: Instant::now(),
      quiet,
      printed: Mutex::default(),
    })))?;
    log::set_max_level(filter);

    Ok(())
  }

  /// Fails when `deny` is set and the command has raised a warning.
  pub(crate) fn deny_warnings(deny: bool) -> Result<(), DeniedWarnings> {
    match WARNINGS.load(Ordering::Relaxed) {
      count if deny && count > 0 => Err(DeniedWarnings(count)),
      _ => Ok(()),
    }
  }

  /// Whether `-q` / `--quiet` was passed.
  pub(crate) fn is_quiet() -> bool {
    QUIET.load(Ordering::Relaxed)
  }

  /// The number of distinct warnings raised so far.
  pub(crate) fn warnings() -> usize {
    WARNINGS.load(Ordering::Relaxed)
  }

  /// Stops warning of missing font families, which listing resources makes up.
  pub(crate) fn listing() {
    LISTING.store(true, Ordering::Relaxed);
  }

  /// Whether `line` has not been printed before.
  fn is_new(&self, line: &str) -> bool {
    self
      .printed
      .lock()
      .is_ok_and(|mut printed| printed.insert(line.to_owned()))
  }
}

/// Runs one backend call and reports what it warned of.
pub(crate) fn report<'g, T>(
  options: RenderOptions<'g>,
  call: impl FnOnce(RenderOptions<'g>) -> T,
) -> T {
  let warnings = options.warnings.clone();
  let result = call(options);

  print(&warnings);
  result
}

/// Reports `warnings`. The loader handles missing files, and listing resources probes fonts that
/// have yet to load.
pub(crate) fn print(warnings: &Warnings) {
  for warning in warnings.take() {
    match warning.kind() {
      WarningKind::MissingImage { .. } => continue,
      WarningKind::UnresolvedFontFamily { .. } if LISTING.load(Ordering::Relaxed) => continue,
      _ => log::warn!(target: "takumi::render", "{warning}"),
    }
  }
}

impl Log for Logger {
  fn enabled(&self, metadata: &Metadata<'_>) -> bool {
    metadata.target().starts_with(TARGET_PREFIX)
  }

  fn log(&self, record: &Record<'_>) {
    if !self.enabled(record.metadata()) {
      return;
    }

    let Some(stage) = record.target().strip_prefix(TARGET_PREFIX) else {
      return;
    };

    if record.level() <= Level::Warn {
      let mut warning = record.args().to_string();
      if let Some(rest) = warning.strip_prefix("ignored the property `")
        && let Some((property, _)) = rest.split_once('`')
      {
        let hint = crate::css::unsupported_warning_hint(property);
        warning.push(' ');
        warning.push_str(&hint);
      }

      if self.is_new(&warning) {
        WARNINGS.fetch_add(1, Ordering::Relaxed);

        if !self.quiet {
          eprintln!("warning: {warning}");
        }
      }

      return;
    }

    let line = format!("{stage}: {}", record.args());

    if record.level() == Level::Debug && !self.is_new(&line) {
      return;
    }

    eprintln!(
      "[{:>8.1}ms] {line}",
      self.started.elapsed().as_secs_f64() * 1000.0
    );
  }

  fn flush(&self) {}
}
