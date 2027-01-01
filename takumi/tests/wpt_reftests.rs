//! Runs the web-platform-tests CSS and SVG reftests: renders each test and its reference, and compares the
//! pixels as the WPT harness does.
//! <https://web-platform-tests.org/writing-tests/reftests.html>
//!
//! The tests come from the WPT checkout `scripts/wpt-checkout.sh` makes in `target/wpt`, or the one
//! `WPT_ROOT` points at; without either the test does nothing. The checkout must match
//! `tests/wpt-checkout.txt`, or the test panics.
//! `tests/wpt-reftests.txt` lists the tests expected to pass as rules, where `dir/` covers every
//! test under it, a leading `!` expects failures, and the most specific rule decides; the test fails
//! when an expected pass stops passing. `WPT_UPDATE=1` rewrites it with the fewest rules for the
//! tests that pass now, `WPT_WRITE=path` writes those rules to `path` and still checks for
//! regressions, `WPT_VERBOSE=1` prints each
//! test that does not pass, `WPT_DUMP=dir` writes each failing test's rendering and its
//! reference's there, `WPT_REPORT=path` writes each test's outcome, time, and error as
//! tab-separated lines, and `WPT=fragment,...` runs only the tests whose paths contain one of the
//! fragments.

mod test_utils;

use std::{
  cell::{OnceCell, RefCell},
  collections::{BTreeMap, BTreeSet, HashMap, HashSet},
  env, fs,
  panic::{self, AssertUnwindSafe},
  path::{Path, PathBuf},
  process,
  rc::Rc,
  sync::{
    Arc, Mutex, MutexGuard, OnceLock, PoisonError,
    atomic::{AtomicBool, AtomicUsize, Ordering},
  },
  thread,
  time::{Duration, Instant},
};

use rayon::iter::{IntoParallelIterator, IntoParallelRefIterator, ParallelIterator};
use takumi::{
  prelude::{
    Bitmap, FontOverride, FontResource, Fonts, FromHtml, FromHtmlOptions, ImageCacheMode,
    ImageSource, Node, OutputFormat, RenderOptions, StyleSheet, Viewport,
  },
  render,
  unstable::raster::{render_pages, render_scene},
  write_image,
};
use takumi_core::{
  context::{BoxStyle, RenderResources},
  geometry::{Point, Rect, Size},
  layout::{
    page_container::{PageContainers, PageFragment},
    page_sizes::{PageBox, PageRules, PageSizer},
  },
  resources::cache::Cache,
  scene::Scene,
  style::{PageName, SizingContext, page_rule::PageContext},
  viewport::MediaTarget,
};
use test_utils::{CONTEXT, matches_fragments};
use xxhash_rust::xxh3::Xxh3Default;

/// The WPT harness's viewport.
const VIEWPORT: (u32, u32) = (800, 600);

/// WPT's 5 by 3 inch print reftest page, at 96 pixels an inch.
const PRINT_PAGE_SIZE: Size<f32> = Size {
  width: 480.0,
  height: 288.0,
};

/// The half-inch margin of a print reftest's page, on every side.
const PRINT_PAGE_MARGIN: f32 = 48.0;

/// The WPT directories the run discovers reftests in.
const ROOTS: [&str; 2] = ["css", "svg"];

/// The run reports progress every this many finished tests.
const PROGRESS_EVERY: usize = 500;

/// How long one test may run before the run names it. Most take milliseconds, so a test past this
/// is caught in a layout bug.
const SLOW: Duration = Duration::from_secs(15);

/// How long one test may run before the run gives up on it and fails, as a stuck thread cannot be
/// stopped.
const HUNG: Duration = Duration::from_secs(120);

const EXPECTATIONS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/wpt-reftests.txt");

const CHECKOUT: &str = include_str!("wpt-checkout.txt");

/// The revision and paths of `wpt-checkout.txt`, one entry a line, as `scripts/wpt-checkout.sh` stamps them.
fn checkout_stamp() -> String {
  CHECKOUT
    .lines()
    .flat_map(|line| {
      line
        .split('#')
        .next()
        .unwrap_or_default()
        .split_whitespace()
    })
    .collect::<Vec<_>>()
    .join("\n")
}

/// `value` as one single-quoted POSIX shell word.
fn shell_quote(value: &str) -> String {
  format!("'{}'", value.replace('\'', r"'\''"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Outcome {
  Pass,
  Fail,
  /// The test or its reference could not be read or rendered.
  Error,
  /// Rendering panicked.
  Crash,
}

#[test]
fn wpt_reftests() {
  let root = env::var_os("WPT_ROOT").map_or_else(
    || Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/wpt"),
    PathBuf::from,
  );

  let stamp = root.join(".takumi-paths");
  if !stamp.exists() && !ROOTS.iter().any(|suite| root.join(suite).is_dir()) {
    eprintln!(
      "no WPT checkout at {}; run scripts/wpt-checkout.sh",
      root.display()
    );

    return;
  }

  let stamped = fs::read_to_string(stamp).unwrap_or_default();
  assert!(
    stamped.trim_end() == checkout_stamp() && ROOTS.iter().all(|suite| root.join(suite).is_dir()),
    "WPT checkout at {} does not match tests/wpt-checkout.txt; run `WPT_ROOT={} sh scripts/wpt-checkout.sh`",
    root.display(),
    shell_quote(&root.to_string_lossy())
  );

  let only = env::var("WPT").ok();
  let runner = Runner::new(&root);
  let discovered: Vec<PathBuf> = ROOTS
    .iter()
    .flat_map(|suite| reftests(&root.join(suite)))
    .collect();
  let all: Vec<String> = discovered
    .iter()
    .map(|path| runner.relative(path))
    .collect();
  let tests: Vec<&PathBuf> = discovered
    .iter()
    .filter(|path| matches_fragments(only.as_deref(), &path.to_string_lossy()))
    .collect();

  assert!(
    only.is_none() || !tests.is_empty(),
    "WPT={only:?} selects no reftests"
  );
  let started = Instant::now();
  let runner = runner.sharing_references(&tests);
  let finished = AtomicUsize::new(0);
  let watchdog = Watchdog::default();
  let runs: BTreeMap<String, TestRun> = thread::scope(|scope| {
    scope.spawn(|| watchdog.watch());

    let runs = tests
      .par_iter()
      .map(|path| {
        let name = runner.relative(path);

        watchdog.start(&name);

        let run = runner.run(path);

        watchdog.finish(&name);

        let finished = finished.fetch_add(1, Ordering::Relaxed) + 1;

        if finished.is_multiple_of(PROGRESS_EVERY) {
          eprintln!(
            "WPT reftests: {finished}/{} after {:.0?}",
            tests.len(),
            started.elapsed()
          );
        }

        (name, run)
      })
      .collect();

    watchdog.stop();
    runs
  });

  if let Some(path) = env::var_os("WPT_REPORT") {
    let report: String = runs
      .iter()
      .map(|(name, run)| {
        format!(
          "{name}\t{:?}\t{}\t{}\n",
          run.outcome,
          run.elapsed.as_millis(),
          run.reason.as_deref().unwrap_or_default()
        )
      })
      .collect();

    fs::write(&path, report).unwrap();
  }

  let outcomes: BTreeMap<String, Outcome> = runs
    .into_iter()
    .map(|(name, run)| (name, run.outcome))
    .collect();
  let mut counts = BTreeMap::new();

  for outcome in outcomes.values() {
    *counts.entry(*outcome).or_insert(0) += 1;
  }

  eprintln!("WPT reftests: {counts:?}");

  let passing = |name: &String| outcomes.get(name) == Some(&Outcome::Pass);

  if let Some(path) = env::var_os("WPT_WRITE") {
    let passed: BTreeSet<&String> = outcomes.keys().filter(|name| passing(name)).collect();

    Expectations::compress(&passed, &all).write(Path::new(&path));
  }

  let expectations = Expectations::read(Path::new(EXPECTATIONS));
  let mut expected = expectations.names(&all);

  if env::var_os("WPT_UPDATE").is_some() {
    // A run keeps what it did not run, and the tests it ran that pass.
    expected.retain(|name| !outcomes.contains_key(*name));
    expected.extend(outcomes.keys().filter(|name| passing(name)));
    Expectations::compress(&expected, &all).write(Path::new(EXPECTATIONS));

    return;
  }

  // A pattern that matches no test regressed too, unless `WPT` left its tests out.
  let mut regressed: Vec<String> = expectations
    .unmatched(&all)
    .filter(|pattern| matches_fragments(only.as_deref(), pattern))
    .map(|pattern| format!("{pattern}: not found"))
    .collect();

  regressed.extend(
    expected
      .iter()
      .filter_map(|name| match outcomes.get(*name) {
        Some(Outcome::Pass) | None => None,
        Some(outcome) => Some(format!("{name}: {outcome:?}")),
      }),
  );

  assert!(regressed.is_empty(), "{regressed:#?}");
}

/// What a browser's default style sheet sets that takumi's does not: CSS's initial `box-sizing`,
/// for elements and for the boxes of the page context,
/// which takumi changes to `border-box`, apart from tables and the `<select>` `html.css` makes
/// `border-box` too.
const UA_SHEET: &str = "* { box-sizing: content-box } ::before, ::after { box-sizing: content-box } table, select { box-sizing: border-box } \
  @page { box-sizing: content-box; @top-left-corner { box-sizing: content-box } @top-left { box-sizing: content-box } @top-center { box-sizing: content-box } @top-right { box-sizing: content-box } @top-right-corner { box-sizing: content-box } @right-top { box-sizing: content-box } @right-middle { box-sizing: content-box } @right-bottom { box-sizing: content-box } @bottom-right-corner { box-sizing: content-box } @bottom-right { box-sizing: content-box } @bottom-center { box-sizing: content-box } @bottom-left { box-sizing: content-box } @bottom-left-corner { box-sizing: content-box } @left-bottom { box-sizing: content-box } @left-middle { box-sizing: content-box } @left-top { box-sizing: content-box } }";

/// What a standalone SVG document's viewport sets: no margin, and a root that fills it.
const STANDALONE_SVG_SHEET: &str =
  "html, body { margin: 0; height: 100% } body > svg { display: block }";

/// `source` with the width and height a standalone root `<svg>` lacks set to 100% of the viewport.
/// <https://svgwg.org/svg2-draft/geometry.html#Sizing>
fn with_standalone_size(source: &str) -> String {
  let Some((start, attributes)) = positioned_tags(source, "svg").into_iter().next() else {
    return source.to_owned();
  };
  let insert_at = start + "<svg".len();
  let missing: String = ["width", "height"]
    .into_iter()
    .filter(|name| !attributes.contains_key(*name))
    .map(|name| format!(" {name}=\"100%\""))
    .collect();

  format!("{}{missing}{}", &source[..insert_at], &source[insert_at..])
}

/// The `<style>` blocks of a document with their offsets. HTML reads a block as raw text; XHTML
/// reads it as XML, which unwraps CDATA sections and decodes character references, so each block
/// goes through an XML parser alone, apart from the entities of the document's DTD.
fn style_blocks(source: &str, is_xhtml: bool) -> Vec<(usize, String)> {
  source
    .match_indices("<style")
    .filter_map(|(start, _)| {
      let (_, inner) = source[start..].split_once('>')?;
      let (sheet, _) = inner.split_once("</style>")?;
      let sheet = is_xhtml
        .then(|| xml_text(sheet))
        .flatten()
        .unwrap_or_else(|| sheet.to_owned());

      Some((start, sheet))
    })
    .collect()
}

/// The text an XML parser reads in `markup`, which holds no elements; none when it is not
/// well-formed.
fn xml_text(markup: &str) -> Option<String> {
  let mut text = String::new();
  let mut rest = markup;

  while let Some(at) = rest.find(['<', '&']) {
    text.push_str(&rest[..at]);
    rest = &rest[at..];

    if let Some(section) = rest.strip_prefix("<![CDATA[") {
      let (inner, after) = section.split_once("]]>")?;

      text.push_str(inner);
      rest = after;
    } else if let Some(comment) = rest.strip_prefix("<!--") {
      rest = comment.split_once("-->")?.1;
    } else if let Some(instruction) = rest.strip_prefix("<?") {
      rest = instruction.split_once("?>")?.1;
    } else {
      let (entity, after) = rest.strip_prefix('&')?.split_once(';')?;

      text.push(match entity {
        "lt" => '<',
        "gt" => '>',
        "amp" => '&',
        "quot" => '"',
        "apos" => '\'',
        _ => {
          let number = entity.strip_prefix('#')?;
          let code = match number.strip_prefix('x') {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => number.parse(),
          };

          char::from_u32(code.ok()?)?
        }
      });
      rest = after;
    }
  }
  text.push_str(rest);

  Some(text)
}

/// The rules `tests/wpt-reftests.txt` lists: `path` expects one test to pass and `dir/` every test
/// under it, and a leading `!` expects them to fail instead. The most specific rule for a test
/// decides, so a directory that mostly passes is one rule and its few failures.
struct Expectations {
  /// Whether each rule expects a pass, by the path or `dir/` it covers.
  rules: BTreeMap<String, bool>,
}

impl Expectations {
  const HEADER: &str = "# The WPT reftests expected to pass: `path` is one test and `dir/` every test under it, and\n# a leading `!` expects a failure. The most specific rule decides. `WPT_UPDATE=1 cargo test\n# --profile wpt --test wpt_reftests` rewrites it.\n";

  fn read(path: &Path) -> Self {
    let rules = fs::read_to_string(path)
      .unwrap_or_default()
      .lines()
      .map(str::trim)
      .filter(|line| !line.is_empty() && !line.starts_with('#'))
      .map(|line| match line.strip_prefix('!') {
        Some(rule) => (rule.to_owned(), false),
        None => (line.to_owned(), true),
      })
      .collect();

    Self { rules }
  }

  fn write(&self, path: &Path) {
    let mut text = Self::HEADER.to_owned();

    for (rule, passes) in &self.rules {
      if !passes {
        text.push('!');
      }

      text.push_str(rule);
      text.push('\n');
    }

    fs::write(path, text).unwrap();
  }

  /// Whether the most specific rule for `name` expects it to pass; no rule expects a failure.
  fn passes(&self, name: &str) -> bool {
    if let Some(&passes) = self.rules.get(name) {
      return passes;
    }

    name
      .rmatch_indices('/')
      .find_map(|(index, _)| self.rules.get(&name[..=index]).copied())
      .unwrap_or(false)
  }

  /// The fewest rules that expect exactly `passing` among `all` to pass: each directory states
  /// whichever of pass and fail most of what it holds does, below the state of its parent.
  fn compress(passing: &BTreeSet<&String>, all: &[String]) -> Self {
    let mut tree = Directory::default();

    for name in all {
      tree.insert(name, passing.contains(name));
    }

    let mut rules = BTreeMap::new();

    tree.encode("", false, &mut rules);

    Self { rules }
  }

  /// The tests among `all` the rules expect to pass.
  fn names<'a>(&self, all: &'a [String]) -> BTreeSet<&'a String> {
    all.iter().filter(|name| self.passes(name)).collect()
  }

  /// The rules that cover none of `all`.
  fn unmatched<'s>(&'s self, all: &'s [String]) -> impl Iterator<Item = &'s String> + 's {
    let covered: HashSet<&str> = all
      .iter()
      .flat_map(|name| {
        name
          .match_indices('/')
          .map(|(index, _)| &name[..=index])
          .chain([name.as_str()])
      })
      .collect();

    self
      .rules
      .keys()
      .filter(move |rule| !covered.contains(rule.as_str()))
  }
}

/// The tests under one directory, by whether each passes, for [`Expectations::compress`].
#[derive(Default)]
struct Directory {
  tests: BTreeMap<String, bool>,
  directories: BTreeMap<String, Directory>,
}

impl Directory {
  fn insert(&mut self, path: &str, passes: bool) {
    match path.split_once('/') {
      Some((directory, rest)) => self
        .directories
        .entry(format!("{directory}/"))
        .or_default()
        .insert(rest, passes),
      None => {
        self.tests.insert(path.to_owned(), passes);
      }
    }
  }

  /// The fewest rules for this directory under a parent that states `inherited`, and the state
  /// it states itself.
  fn cost(&self, inherited: bool) -> (usize, bool) {
    [inherited, !inherited]
      .into_iter()
      .map(|state| {
        let own = usize::from(state != inherited);
        let tests = self
          .tests
          .values()
          .filter(|&&passes| passes != state)
          .count();
        let directories: usize = self
          .directories
          .values()
          .map(|directory| directory.cost(state).0)
          .sum();

        (own + tests + directories, state)
      })
      .min_by_key(|&(cost, _)| cost)
      .unwrap_or((0, inherited))
  }

  /// Writes the rules [`Self::cost`] counts for this directory at `path`, under `inherited`.
  fn encode(&self, path: &str, inherited: bool, rules: &mut BTreeMap<String, bool>) {
    let (_, state) = self.cost(inherited);

    if state != inherited {
      rules.insert(path.to_owned(), state);
    }

    for (name, &passes) in &self.tests {
      if passes != state {
        rules.insert(format!("{path}{name}"), passes);
      }
    }

    for (name, directory) in &self.directories {
      directory.encode(&format!("{path}{name}"), state, rules);
    }
  }
}

/// Every reftest under `dir`: an HTML, XHTML, or SVG file that links a reference, and is not one.
fn reftests(dir: &Path) -> Vec<PathBuf> {
  let mut documents = Vec::new();
  let mut pending = vec![dir.to_path_buf()];

  while let Some(dir) = pending.pop() {
    let Ok(entries) = fs::read_dir(&dir) else {
      continue;
    };

    for entry in entries.flatten() {
      let path = entry.path();
      let name = entry.file_name().to_string_lossy().into_owned();

      if path.is_dir() {
        if !matches!(
          name.as_str(),
          "reference" | "support" | "resources" | "tools"
        ) {
          pending.push(path);
        }

        continue;
      }

      let is_document = ["html", "htm", "xht", "xhtml", "svg"]
        .iter()
        .any(|extension| path.extension().is_some_and(|ext| ext == *extension));
      let stem = path.file_stem().unwrap_or_default().to_string_lossy();
      let is_reference =
        stem.ends_with("-ref") || stem.ends_with("-notref") || stem.contains("-ref-");
      // WPT's manifest takes a `-manual` or `-visual` name for its own test type before a reftest.
      let is_other_type = stem
        .rsplit_once('-')
        .is_some_and(|(_, flag)| flag == "manual" || flag == "visual");

      if is_document && !is_reference && !is_other_type {
        documents.push(path);
      }
    }
  }

  let mut found: Vec<PathBuf> = documents
    .into_par_iter()
    .filter(|path| {
      fs::read_to_string(path)
        .is_ok_and(|source| !references(&source).is_empty() && !changes_itself(&source))
    })
    .collect();

  found.sort();

  found
}

/// Whether an inline script in `source` changes the document after it loads. takumi runs no
/// scripts, so such a test cannot show what it tests. Approximate: it looks for the DOM and style
/// APIs these tests use, not for every way a script can change a document.
fn changes_itself(source: &str) -> bool {
  const MUTATIONS: [&str; 12] = [
    ".style",
    "classList",
    "className",
    "setAttribute",
    "removeAttribute",
    "textContent",
    "innerHTML",
    "appendChild",
    "removeChild",
    "insertBefore",
    ".remove(",
    ".value",
  ];

  source.match_indices("<script").any(|(start, _)| {
    let Some((tag, rest)) = source[start..].split_once('>') else {
      return false;
    };
    let body = rest.split_once("</script>").map_or(rest, |(body, _)| body);

    !tag.contains("src=") && MUTATIONS.iter().any(|mutation| body.contains(mutation))
  })
}

/// The references `source` links, each with whether the test must match it.
fn references(source: &str) -> Vec<(String, bool)> {
  html_tags(source, "link")
    .into_iter()
    .filter_map(|attributes| {
      let matches = match attributes.get("rel")?.as_str() {
        "match" => true,
        "mismatch" => false,
        _ => return None,
      };

      let href = attributes
        .get("href")
        .or_else(|| attributes.get("xlink:href"))?;

      Some((href.clone(), matches))
    })
    .collect()
}

/// Whether the test at `path` is a print reftest, which compares page by page: `-print` ends its
/// name, or it sits under a `print` directory.
fn is_print_reftest(path: &Path) -> bool {
  path
    .file_stem()
    .is_some_and(|stem| stem.to_string_lossy().ends_with("-print"))
    || path
      .parent()
      .is_some_and(|parent| parent.components().any(|part| part.as_os_str() == "print"))
}

/// The 1-based page ranges each `<meta name=reftest-pages>` in a test's `source` compares, keyed by
/// the reference `href` its content names before a `:`, else none for the test, as wptrunner's
/// `SourceFile.page_ranges` reads them.
fn reftest_pages(source: &str) -> HashMap<Option<String>, Vec<(usize, usize)>> {
  html_tags(source, "meta")
    .into_iter()
    .filter(|attributes| {
      attributes
        .get("name")
        .is_some_and(|name| name == "reftest-pages")
    })
    .filter_map(|mut attributes| {
      let content = attributes.remove("content")?;
      let (href, ranges) = match content.rsplit_once(':') {
        Some((href, ranges)) => (Some(href.to_owned()), ranges),
        None => (None, content.as_str()),
      };

      Some((href, page_ranges(ranges)?))
    })
    .collect()
}

/// The 1-based page ranges in a `reftest-pages` value such as `1, 3-4, -2, 5-`.
fn page_ranges(content: &str) -> Option<Vec<(usize, usize)>> {
  let bound = |text: &str, open: usize| {
    let text = text.trim();

    if text.is_empty() {
      Some(open)
    } else {
      text.parse().ok()
    }
  };

  content
    .split(',')
    .map(|item| match item.split_once('-') {
      Some((first, last)) => Some((bound(first, 1)?, bound(last, usize::MAX)?)),
      None => item.trim().parse().ok().map(|page| (page, page)),
    })
    .collect()
}

/// The HTML elements named `name` in `source`, under the `h:` and `html:` prefixes SVG tests
/// give the XHTML namespace too.
fn html_tags(source: &str, name: &str) -> Vec<HashMap<String, String>> {
  ["", "h:", "html:"]
    .into_iter()
    .flat_map(|prefix| tags(source, &format!("{prefix}{name}")))
    .collect()
}

/// The attributes of each `<name ...>` tag in `source`, by lowercase name.
fn tags(source: &str, name: &str) -> Vec<HashMap<String, String>> {
  positioned_tags(source, name)
    .into_iter()
    .map(|(_, attributes)| attributes)
    .collect()
}

/// [`tags`], each with where it starts in `source`.
fn positioned_tags(source: &str, name: &str) -> Vec<(usize, HashMap<String, String>)> {
  let lower = source.to_ascii_lowercase();
  let opening = format!("<{name}");
  let mut found = Vec::new();
  let mut from = 0;

  while let Some(start) = lower[from..].find(&opening).map(|index| from + index) {
    let after = start + opening.len();
    let Some(end) = source[after..].find('>').map(|index| after + index) else {
      break;
    };

    from = end;

    if lower[..start]
      .rfind("<!--")
      .is_some_and(|comment| !lower[comment..start].contains("-->"))
    {
      continue;
    }

    if !source[after..]
      .chars()
      .next()
      .is_some_and(|next| next.is_whitespace() || next == '/' || next == '>')
    {
      continue;
    }

    found.push((start, attributes(&source[after..end])));
  }

  found
}

/// The attributes of a tag's inside, `rel="match" href=a.html`.
fn attributes(inside: &str) -> HashMap<String, String> {
  let mut found = HashMap::new();
  let mut rest = inside.trim_start_matches('/').trim();

  while !rest.is_empty() {
    let name_end = rest
      .find(|c: char| c == '=' || c.is_whitespace() || c == '/')
      .unwrap_or(rest.len());
    let name = rest[..name_end].to_ascii_lowercase();

    rest = rest[name_end..].trim_start();

    let value = if let Some(after) = rest.strip_prefix('=') {
      let after = after.trim_start();
      let (value, remainder) = match after.chars().next() {
        Some(quote @ ('"' | '\'')) => {
          let inner = &after[1..];
          let close = inner.find(quote).unwrap_or(inner.len());

          (&inner[..close], inner.get(close + 1..).unwrap_or(""))
        }
        _ => {
          let end = after.find(char::is_whitespace).unwrap_or(after.len());

          (&after[..end], &after[end..])
        }
      };

      rest = remainder;

      value.to_owned()
    } else {
      String::new()
    };

    if !name.is_empty() {
      found.insert(name, value);
    }

    rest = rest.trim_start_matches('/').trim_start();
  }

  found
}

/// How far a rendering may stray from its reference: the largest difference in any channel, and
/// how many pixels differ, each as an inclusive range.
/// <https://web-platform-tests.org/writing-tests/reftests.html#fuzzy-matching>
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fuzzy {
  max_difference: (u8, u8),
  total_pixels: (u32, u32),
}

impl Fuzzy {
  const EXACT: Self = Self {
    max_difference: (0, 0),
    total_pixels: (0, 0),
  };

  /// The allowance `source`'s `<meta name=fuzzy>` gives the reference at `reference`: one naming
  /// that reference wins over one naming none.
  fn of(source: &str, reference: &str) -> Self {
    let allowances: Vec<(Option<String>, String)> = html_tags(source, "meta")
      .into_iter()
      .filter(|attributes| attributes.get("name").is_some_and(|name| name == "fuzzy"))
      .filter_map(|attributes| attributes.get("content").cloned())
      .map(|content| match content.split_once(':') {
        Some((target, ranges)) if !target.contains('=') => {
          (Some(target.trim().to_owned()), ranges.to_owned())
        }
        _ => (None, content),
      })
      .collect();
    let for_reference = allowances.iter().find(|(target, _)| {
      target
        .as_deref()
        .is_some_and(|target| reference.ends_with(target))
    });
    let generic = allowances.iter().find(|(target, _)| target.is_none());

    for_reference
      .or(generic)
      .and_then(|(_, ranges)| Self::parse(ranges))
      .unwrap_or(Self::EXACT)
  }

  /// The allowance in a `<meta name=fuzzy>` content's ranges, `maxDifference=1;totalPixels=0-2`.
  fn parse(ranges: &str) -> Option<Self> {
    let mut parts = ranges.split(';').map(|part| {
      part
        .split_once('=')
        .map_or(part, |(_, range)| range)
        .trim()
        .to_owned()
    });
    let range = |text: Option<String>| -> Option<(u32, u32)> {
      let text = text?;
      let (low, high) = text.split_once('-').unwrap_or((&text, &text));

      Some((low.trim().parse().ok()?, high.trim().parse().ok()?))
    };
    let (low, high) = range(parts.next())?;

    Some(Self {
      max_difference: (low.min(255) as u8, high.min(255) as u8),
      total_pixels: range(parts.next())?,
    })
  }

  /// Whether `test` and `reference`, both opaque RGBA, are within this allowance of each other.
  fn allows(self, test: &[u8], reference: &[u8]) -> bool {
    let mut max_difference = 0;
    let mut total_pixels = 0;

    for (test, reference) in test
      .as_chunks::<4>()
      .0
      .iter()
      .zip(reference.as_chunks::<4>().0)
    {
      let difference = test
        .iter()
        .zip(reference)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);

      if difference > 0 {
        max_difference = max_difference.max(difference);
        total_pixels += 1;
      }
    }

    (max_difference == 0 && total_pixels == 0)
      || (self.max_difference.0..=self.max_difference.1).contains(&max_difference)
        && (self.total_pixels.0..=self.total_pixels.1).contains(&total_pixels)
  }
}

/// What every test renders with: the test fonts plus WPT's Ahem, and the images the suites use.
/// Names the tests that run past [`SLOW`] while they still run, and fails the run once one passes
/// [`HUNG`].
#[derive(Default)]
struct Watchdog {
  running: Mutex<HashMap<String, (Instant, bool)>>,
  stopped: AtomicBool,
}

impl Watchdog {
  fn start(&self, name: &str) {
    self.lock().insert(name.to_owned(), (Instant::now(), false));
  }

  fn finish(&self, name: &str) {
    self.lock().remove(name);
  }

  fn stop(&self) {
    self.stopped.store(true, Ordering::Relaxed);
  }

  fn lock(&self) -> MutexGuard<'_, HashMap<String, (Instant, bool)>> {
    self.running.lock().unwrap_or_else(PoisonError::into_inner)
  }

  fn watch(&self) {
    while !self.stopped.load(Ordering::Relaxed) {
      thread::sleep(Duration::from_secs(1));

      for (name, (started, reported)) in self.lock().iter_mut() {
        let elapsed = started.elapsed();

        if elapsed > HUNG {
          eprintln!("{name}: still running after {elapsed:.0?}, giving up");
          process::exit(1);
        }

        if elapsed > SLOW && !*reported {
          eprintln!("{name}: still running after {elapsed:.0?}");
          *reported = true;
        }
      }
    }
  }
}

/// How one test ran.
struct TestRun {
  outcome: Outcome,
  /// Why the test or its reference could not render, for [`Outcome::Error`].
  reason: Option<String>,
  elapsed: Duration,
}

struct Runner {
  root: PathBuf,
  verbose: bool,
  /// Where a failing test's rendering and its reference's go, as PNG.
  dump: Option<PathBuf>,
  fonts: Fonts,
  images: Cache,
  /// The digest of each reference document, filled by the first exact comparison against it.
  references: HashMap<ReferenceDocument, OnceLock<Result<u128, String>>>,
}

/// A reference document as a test renders it.
#[derive(PartialEq, Eq, Hash)]
struct ReferenceDocument {
  path: PathBuf,
  print: bool,
  page_ranges: Option<Vec<(usize, usize)>>,
}

impl Runner {
  fn new(root: &Path) -> Self {
    let mut fonts = CONTEXT.clone();

    for (family, path) in [
      ("Ahem", "fonts/Ahem.ttf"),
      (
        "BaselineDiagnostic",
        "fonts/baseline-diagnostic/BaselineDiagnostic.ttf",
      ),
      (
        "BaselineDiagnosticAlphabeticZero",
        "fonts/baseline-diagnostic/BaselineDiagnosticAlphabeticZero.ttf",
      ),
    ] {
      let Ok(data) = fs::read(root.join(path)) else {
        continue;
      };
      fonts
        .register(FontResource::new(data).override_info(FontOverride {
          family_name: Some(family.into()),
          ..Default::default()
        }))
        .unwrap();
    }

    Self {
      root: root.to_path_buf(),
      verbose: env::var_os("WPT_VERBOSE").is_some(),
      dump: env::var_os("WPT_DUMP").map(PathBuf::from),
      fonts,
      images: Cache::default(),
      references: HashMap::new(),
    }
  }

  /// Each reference `source` links, whether it must match, and its document unless `about:blank`.
  fn references_of(
    &self,
    path: &Path,
    source: &str,
  ) -> Vec<(String, bool, Option<ReferenceDocument>)> {
    let print = is_print_reftest(path.strip_prefix(&self.root).unwrap_or(path));
    let page_ranges = reftest_pages(source);

    references(source)
      .into_iter()
      .map(|(href, matches)| {
        let document = (href != "about:blank").then(|| ReferenceDocument {
          path: self.resolve(path, &href),
          print,
          page_ranges: page_ranges.get(&Some(href.clone())).cloned(),
        });

        (href, matches, document)
      })
      .collect()
  }

  /// Gives each reference document `tests` link an empty digest slot.
  fn sharing_references(mut self, tests: &[&PathBuf]) -> Self {
    self.references = tests
      .par_iter()
      .flat_map_iter(|path| {
        let source = fs::read_to_string(path).unwrap_or_default();

        self
          .references_of(path, &source)
          .into_iter()
          .filter_map(|(_, _, document)| Some((document?, OnceLock::new())))
      })
      .collect();
    self
  }

  fn relative(&self, path: &Path) -> String {
    path
      .strip_prefix(&self.root)
      .unwrap_or(path)
      .to_string_lossy()
      .replace('\\', "/")
  }

  /// Where `href`, as written in the document at `from`, points.
  fn resolve(&self, from: &Path, href: &str) -> PathBuf {
    let href = href.trim_ascii();
    let href = href.split(['?', '#']).next().unwrap_or(href);

    match href.strip_prefix('/') {
      Some(absolute) => self.root.join(absolute),
      None => from.parent().unwrap_or(&self.root).join(href),
    }
  }

  fn run(&self, path: &Path) -> TestRun {
    let started = Instant::now();
    let (outcome, reason) = match panic::catch_unwind(AssertUnwindSafe(|| self.compare(path))) {
      Ok(Ok(true)) => (Outcome::Pass, None),
      Ok(Ok(false)) => (Outcome::Fail, None),
      Ok(Err(reason)) => (Outcome::Error, Some(reason)),
      Err(_) => (Outcome::Crash, None),
    };

    let elapsed = started.elapsed();

    if elapsed > SLOW {
      eprintln!("{}: slow, took {elapsed:.1?}", self.relative(path));
    }

    if self.verbose && outcome != Outcome::Pass {
      eprintln!(
        "{}: {outcome:?}{}",
        self.relative(path),
        reason
          .as_deref()
          .map(|reason| format!(", {reason}"))
          .unwrap_or_default(),
      );
    }

    TestRun {
      outcome,
      reason,
      elapsed,
    }
  }

  /// Whether the test at `path` renders as its references say it should: like at least one
  /// `match` reference, and unlike every `mismatch` one.
  fn compare(&self, path: &Path) -> Result<bool, String> {
    let source = fs::read_to_string(path).map_err(|error| error.to_string())?;
    // variant-class.js adds each query's classes to the root of both documents.
    if source.contains("support/variant-class.js") {
      let mut tested = false;
      for meta in tags(&source, "meta") {
        let Some(class) = meta
          .get("content")
          .and_then(|value| value.strip_prefix("?class="))
        else {
          continue;
        };
        tested = true;
        if !self.compare_variant(path, &source, Some(class))? {
          return Ok(false);
        }
      }
      if tested {
        return Ok(true);
      }
    }
    self.compare_variant(path, &source, None)
  }

  fn compare_variant(
    &self,
    path: &Path,
    source: &str,
    class: Option<&str>,
  ) -> Result<bool, String> {
    // After the doctype, which only counts as the first tag.
    let with_class = |html: &str| {
      let doctype = html
        .to_ascii_lowercase()
        .find("<!doctype")
        .and_then(|start| Some(start + html[start..].find('>')? + 1))
        .unwrap_or_default();
      let (head, body) = html.split_at(doctype);

      format!(
        "{head}<html class=\"{}\">{body}",
        class.unwrap_or_default().replace(',', " ")
      )
    };
    let variant = class.map(|_| with_class(source));
    let source = variant.as_deref().unwrap_or(source);
    let print = is_print_reftest(path.strip_prefix(&self.root).unwrap_or(path));
    let page_ranges = reftest_pages(source);
    let test = self.render(path, source, print, page_ranges.get(&None))?;
    let test_digest = OnceCell::new();
    let mut has_match_reference = false;
    let mut matched = false;

    for (href, matches, document) in self.references_of(path, source) {
      let fuzzy = Fuzzy::of(source, &href);
      let render_reference = || match &document {
        None => self.render(path, "", print, page_ranges.get(&Some(href.clone()))),
        Some(document) => fs::read_to_string(&document.path)
          .map_err(|error| format!("{href}: {error}"))
          .and_then(|reference| {
            let reference = if class.is_some() {
              with_class(&reference)
            } else {
              reference
            };
            self.render(
              &document.path,
              &reference,
              document.print,
              document.page_ranges.as_ref(),
            )
          }),
      };
      // An exact comparison without a dump needs only the digest, which renders once per run.
      let shared_digest = document
        .as_ref()
        .and_then(|document| self.references.get(document))
        .filter(|_| class.is_none() && fuzzy == Fuzzy::EXACT && self.dump.is_none());
      let (is_alike, reference) = match shared_digest {
        Some(digest) => {
          let digest = digest
            .get_or_init(|| render_reference().map(|reference| reference.digest()))
            .clone()?;

          (*test_digest.get_or_init(|| test.digest()) == digest, None)
        }
        None => {
          let reference = render_reference()?;

          (test.is_alike(&reference, fuzzy), Some(reference))
        }
      };

      has_match_reference |= matches;
      matched |= matches && is_alike;

      if is_alike != matches {
        if let (Some(dump), Some(reference)) = (&self.dump, &reference) {
          let name = self.relative(path).replace('/', "__");

          for (suffix, rendering) in [("test", &test), ("ref", reference)] {
            for (index, rendered) in rendering.pages.iter().enumerate() {
              let (width, height) = rendered.size;
              let page = if print {
                format!("-page{}", index + 1)
              } else {
                String::new()
              };
              let bitmap =
                Bitmap::from_raw(width, height, rendered.pixels.clone()).ok_or("render size")?;
              let mut file = fs::File::create(dump.join(format!("{name}-{suffix}{page}.png")))
                .map_err(|error| error.to_string())?;

              write_image(&bitmap, &mut file, OutputFormat::Png)
                .map_err(|error| error.to_string())?;
            }
          }
        }

        if !matches {
          return Ok(false);
        }
      }
    }

    Ok(!has_match_reference || matched)
  }

  /// The document at `path` rendered onto white, as RGBA, across the print pages `page_ranges`
  /// selects when `print`, every page without them.
  fn render(
    &self,
    path: &Path,
    source: &str,
    print: bool,
    page_ranges: Option<&Vec<(usize, usize)>>,
  ) -> Result<Rendering, String> {
    let is_svg = path.extension().is_some_and(|extension| extension == "svg");
    let sized;
    let source = if is_svg {
      sized = with_standalone_size(source);
      &sized
    } else {
      source
    };
    let linked: Vec<(usize, PathBuf, String)> = positioned_tags(source, "link")
      .into_iter()
      .filter_map(|(start, attributes)| {
        let is_stylesheet = attributes
          .get("rel")
          .is_some_and(|rel| rel.eq_ignore_ascii_case("stylesheet"));

        if !is_stylesheet {
          return None;
        }

        let sheet_path = self.resolve(path, attributes.get("href")?);
        let sheet = fs::read_to_string(&sheet_path).ok()?;

        Some((start, sheet_path, sheet))
      })
      .collect();
    let is_xhtml = path
      .extension()
      .is_some_and(|extension| extension == "xht" || extension == "xhtml");
    let inline = style_blocks(source, is_xhtml);
    let node = Node::from_html(source, FromHtmlOptions::default())
      .map_err(|error| format!("parse: {error}"))?;
    // Each sheet with the file its `url()`s resolve against, in document order, as later sheets
    // win ties.
    let mut sheets: Vec<(usize, PathBuf, String)> = linked
      .into_iter()
      .chain(
        inline
          .into_iter()
          .map(|(start, sheet)| (start, path.to_path_buf(), sheet)),
      )
      .collect();

    sheets.sort_by_key(|(start, ..)| *start);

    let parsed: Vec<(PathBuf, StyleSheet)> = sheets
      .iter()
      .map(|(_, base, sheet)| (base.clone(), StyleSheet::parse_loosy(sheet)))
      .collect();
    // Image URLs as takumi looks them up, with the file each resolves against: `<img>` sources as
    // written, since `Node::image_urls` keeps only remote ones, then style attributes and sheets.
    let img_sources: Vec<String> = tags(source, "img")
      .into_iter()
      .filter_map(|mut attributes| attributes.remove("src"))
      .collect();
    let sources = img_sources
      .iter()
      .map(String::as_str)
      .chain(node.image_urls())
      .map(|url| (url, path))
      .chain(
        parsed
          .iter()
          .flat_map(|(base, sheet)| sheet.image_urls().map(move |url| (url, base.as_path()))),
      );
    let images: HashMap<Arc<str>, ImageSource> = sources
      .filter_map(|(url, base)| {
        let data = fs::read(self.resolve(base, url)).ok()?;
        let image = self.images.decode_image(&data, ImageCacheMode::Auto).ok()?;

        Some((Arc::from(url), image))
      })
      .collect();
    let stylesheet = Arc::new(StyleSheet::parse_list_loosy(
      [UA_SHEET, if is_svg { STANDALONE_SVG_SHEET } else { "" }]
        .map(str::to_owned)
        .into_iter()
        .chain(sheets.into_iter().map(|(.., sheet)| sheet)),
    ));
    let options = |viewport: Viewport| {
      RenderOptions::builder()
        .viewport(viewport)
        .node(node.clone())
        .fonts(&self.fonts)
        .images(images.clone())
        .stylesheet(Arc::clone(&stylesheet))
        .build()
    };
    let (bitmaps, page_boxes) = if print {
      let context = BoxStyle::root(
        RenderResources::builder()
          .fonts(self.fonts.snapshot())
          .images(Arc::new(images.clone()))
          .stylesheet(Arc::clone(&stylesheet))
          .build(),
        SizingContext::builder()
          .viewport(Viewport::print_page(PRINT_PAGE_SIZE))
          .build(),
      );
      let root = PageContext::from_root(&context, &node);
      let rules = Rc::new(PageRules::new(
        Arc::clone(&stylesheet),
        PageBox {
          size: PRINT_PAGE_SIZE,
          margin: Rect {
            top: PRINT_PAGE_MARGIN,
            right: PRINT_PAGE_MARGIN,
            bottom: PRINT_PAGE_MARGIN,
            left: PRINT_PAGE_MARGIN,
          },
          ..PageBox::default()
        },
        root,
        &context,
      ));
      // The pages, and each page's box and name, with the content's viewport the first page's
      // area as a page `first_name`.
      let print_pages = |first_name: &PageName| -> Result<_, String> {
        let viewport = Viewport::print_page(rules.page_box(0, first_name).area());
        let laid = Rc::new(RefCell::new(Vec::new()));
        let sizer = PageSizer::new({
          let rules = Rc::clone(&rules);
          let laid = Rc::clone(&laid);

          move |page, name| {
            let page_box = rules.page_box(page, name);
            let mut laid = laid.borrow_mut();

            laid.truncate(page);
            laid.push((page_box, name.clone()));
            page_box.area()
          }
        });
        let mut pages = Vec::new();

        render_pages(options(viewport), sizer, usize::MAX, |page| {
          pages.push(page);
          Ok(())
        })
        .map_err(|error| format!("render: {error}"))?;

        Ok((pages, laid.take()))
      };
      let unnamed = PageName::default();
      let (mut pages, mut laid) = print_pages(&unnamed)?;

      // Blink sizes the content's viewport from the first page's area under the name its content
      // gives it, which only a layout finds.
      if let Some(first_name) = laid.first().map(|(_, name)| name.clone())
        && rules.page_box(0, &first_name).area() != rules.page_box(0, &unnamed).area()
      {
        (pages, laid) = print_pages(&first_name)?;
      }

      let page_count = laid.len();
      let mut containers = PageContainers::new(rules.root().clone());
      // A box paints onto a canvas of the page's size, so what overflows it towards the page's
      // end shows, as it does in print.
      let paint =
        |fragment: PageFragment, page: Size<f32>| -> Result<Option<(Point<f32>, Bitmap)>, String> {
          let size = fragment.size.map(|length| length.ceil() as u32);

          if size.width == 0 || size.height == 0 {
            return Ok(None);
          }

          let viewport =
            Viewport::new((size.width, size.height)).with_media_target(MediaTarget::Print);
          let mut scene = Scene::lay_out(fragment.boxes, viewport, true)
            .map_err(|error| format!("lay out a page box: {error}"))?;

          scene.size = page;
          render_scene(&scene)
            .map(|bitmap| Some((fragment.offset, bitmap)))
            .map_err(|error| format!("render a page box: {error}"))
        };
      let sheets = laid
        .into_iter()
        .enumerate()
        .map(|(index, (_, name))| {
          let container = containers.lay_out_next(
            &rules.page_styles(index, &name),
            rules.base_box(index, &name),
            Some(page_count),
          );

          Ok(Sheet {
            page_box: container.page_box,
            under: container
              .background
              .into_iter()
              .chain(container.below)
              .chain(container.border_box)
              .filter_map(|fragment| paint(fragment, container.page_box.size).transpose())
              .collect::<Result<_, String>>()?,
            over: container
              .above
              .into_iter()
              .filter_map(|fragment| paint(fragment, container.page_box.size).transpose())
              .collect::<Result<_, String>>()?,
          })
        })
        .collect::<Result<Vec<_>, String>>()?;

      (pages, sheets)
    } else {
      let bitmap =
        render(options(Viewport::new(VIEWPORT))).map_err(|error| format!("render: {error}"))?;

      (vec![bitmap], Vec::new())
    };

    let selected = |index: usize| {
      page_ranges.is_none_or(|ranges| {
        ranges
          .iter()
          .any(|&(first, last)| (first..=last).contains(&(index + 1)))
      })
    };

    Ok(Rendering {
      pages: bitmaps
        .iter()
        .enumerate()
        .filter(|&(index, _)| selected(index))
        .map(|(index, bitmap)| match page_boxes.get(index) {
          Some(sheet) => Page::on_sheet(bitmap, sheet),
          None => Page {
            size: (bitmap.width(), bitmap.height()),
            pixels: over_white(bitmap),
          },
        })
        .collect(),
    })
  }
}

/// A document rendered onto white: one page, or each print page its test's `reftest-pages` selects.
struct Rendering {
  pages: Vec<Page>,
}

/// One rendered page's size and RGBA.
struct Page {
  size: (u32, u32),
  pixels: Vec<u8>,
}

/// What a page container puts around a page's area: its box model, and the boxes under the area
/// and over it, each painted and placed on the sheet.
struct Sheet {
  page_box: PageBox,
  under: Vec<(Point<f32>, Bitmap)>,
  over: Vec<(Point<f32>, Bitmap)>,
}

impl Page {
  /// The printed sheet of `area`: white, with the page border box, then `area` at its place, then
  /// the page-margin boxes, as a print screenshot shows the page.
  fn on_sheet(area: &Bitmap, sheet: &Sheet) -> Self {
    let size = sheet.page_box.size;
    let (width, height) = (size.width.round() as usize, size.height.round() as usize);
    let mut pixels = vec![u8::MAX; width * height * 4];
    let mut blend = |origin: Point<f32>, bitmap: &Bitmap| {
      let (left, top) = (origin.x.round() as i64, origin.y.round() as i64);
      let bitmap_width = bitmap.width() as usize;

      for (row, line) in bitmap.as_raw().chunks_exact(bitmap_width * 4).enumerate() {
        let y = top + row as i64;

        if !(0..height as i64).contains(&y) {
          continue;
        }

        for (column, source) in line.as_chunks::<4>().0.iter().enumerate() {
          let x = left + column as i64;

          if !(0..width as i64).contains(&x) {
            continue;
          }

          let alpha = u32::from(source[3]);
          let target = &mut pixels[(y as usize * width + x as usize) * 4..][..3];

          for (channel, &value) in target.iter_mut().zip(source) {
            *channel =
              ((u32::from(value) * alpha + u32::from(*channel) * (255 - alpha)) / 255) as u8;
          }
        }
      }
    };

    for (origin, bitmap) in &sheet.under {
      blend(*origin, bitmap);
    }

    blend(sheet.page_box.area_origin(), area);
    for (origin, bitmap) in &sheet.over {
      blend(*origin, bitmap);
    }

    Self {
      size: (width as u32, height as u32),
      pixels,
    }
  }
}

impl Rendering {
  /// A digest of its page sizes and pixels, equal for renderings exactly alike.
  fn digest(&self) -> u128 {
    let mut hasher = Xxh3Default::new();

    hasher.update(&self.pages.len().to_le_bytes());

    for page in &self.pages {
      hasher.update(&page.size.0.to_le_bytes());
      hasher.update(&page.size.1.to_le_bytes());
      hasher.update(&page.pixels);
    }

    hasher.digest128()
  }

  /// Whether it renders like `reference` within `fuzzy`, page for page.
  fn is_alike(&self, reference: &Self, fuzzy: Fuzzy) -> bool {
    self.pages.len() == reference.pages.len()
      && self
        .pages
        .iter()
        .zip(&reference.pages)
        .all(|(test, reference)| {
          test.size == reference.size
            && (test.pixels == reference.pixels || fuzzy.allows(&test.pixels, &reference.pixels))
        })
  }
}

/// `bitmap`'s RGBA over white.
fn over_white(bitmap: &Bitmap) -> Vec<u8> {
  let mut pixels = bitmap.as_raw().to_vec();

  for pixel in pixels.as_chunks_mut::<4>().0 {
    let alpha = u32::from(pixel[3]);

    for channel in &mut pixel[..3] {
      *channel = ((u32::from(*channel) * alpha + 255 * (255 - alpha)) / 255) as u8;
    }

    pixel[3] = 255;
  }

  pixels
}

#[test]
fn the_most_specific_rule_decides() {
  let expectations = Expectations {
    rules: [
      ("css/a/", true),
      ("css/a/b/", false),
      ("css/a/b/c.html", true),
      ("css/a/d.html", false),
    ]
    .map(|(rule, passes)| (rule.to_owned(), passes))
    .into(),
  };

  assert!(expectations.passes("css/a/x.html"));
  assert!(!expectations.passes("css/a/d.html"));
  assert!(!expectations.passes("css/a/b/x.html"));
  assert!(expectations.passes("css/a/b/c.html"));
  assert!(!expectations.passes("css/z.html"));
}

#[test]
fn compress_folds_a_fully_passing_directory() {
  let all: Vec<String> = [
    "css/a/x.html",
    "css/a/y.html",
    "css/b/x.html",
    "css/b/y.html",
  ]
  .map(String::from)
  .to_vec();
  let passing: BTreeSet<&String> = [&all[0], &all[1], &all[2]].into_iter().collect();
  let expectations = Expectations::compress(&passing, &all);

  assert_eq!(
    expectations.rules,
    [
      ("css/a/".to_owned(), true),
      ("css/b/x.html".to_owned(), true)
    ]
    .into()
  );
  assert_eq!(expectations.names(&all), passing);
}

/// A directory that mostly passes is one rule and its failures.
#[test]
fn compress_lists_the_failures_of_a_mostly_passing_directory() {
  let all: Vec<String> = ["w", "x", "y", "z"]
    .map(|name| format!("css/a/{name}.html"))
    .to_vec();
  let passing: BTreeSet<&String> = all[..3].iter().collect();
  let expectations = Expectations::compress(&passing, &all);

  assert_eq!(
    expectations.rules,
    [
      ("css/a/".to_owned(), true),
      ("css/a/z.html".to_owned(), false)
    ]
    .into()
  );
  assert_eq!(expectations.names(&all), passing);
}

#[test]
fn xhtml_style_blocks_read_as_xml() {
  let source = "<style><![CDATA[a > b {}]]></style><p>&nbsp;</p><style>c &gt; d {}</style>";
  let sheets: Vec<String> = style_blocks(source, true)
    .into_iter()
    .map(|(_, sheet)| sheet)
    .collect();

  assert_eq!(sheets, ["a > b {}", "c > d {}"]);
  assert_eq!(
    style_blocks("<style>e &gt; f {}</style>", false)[0].1,
    "e &gt; f {}"
  );
}

#[test]
fn reftest_pages_reads_open_and_single_ranges() {
  assert_eq!(
    reftest_pages(
      r#"<meta name="reftest-pages" content="1, 3-4, -2, 5-">
         <meta name="reftest-pages" content="ref.html:2">"#
    ),
    HashMap::from([
      (None, vec![(1, 1), (3, 4), (1, 2), (5, usize::MAX)]),
      (Some("ref.html".to_owned()), vec![(2, 2)]),
    ])
  );
  assert!(reftest_pages(r#"<meta name="reftest-pages" content="x">"#).is_empty());
  assert!(reftest_pages("<p>").is_empty());
}
