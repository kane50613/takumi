//! A render job: the loop that reads what a source needs, asks its host for the bytes, and settles
//! the fonts, `@font-face` files, and images the render draws with.
//!
//! The host answers each [`Needs`] with an [`Answer`] and the blobs it names, and owns fetching
//! alone: `fetch`, `allowUrl`, retries, and the user's font loaders and `loadFallbacks`. The job owns
//! the order of the reads, which fonts load, the leases on their files, and the warnings.
//!
//! A file that fails moves its `@font-face` rule on to its next `src`, and a listed subset without a
//! glyph its `unicodeRange` claims moves the character on to the next family, as a browser does. The
//! next read reports either. Each URL and listed font loads at most once, so a font the renderer
//! evicts to fit another cannot loop the reads.
//!
//! A build without the `brotli` feature asks its host to decompress the brotli stream of each WOFF2
//! font it is handed, and rebuilds the font from what the host returns. A build without the `zlib`
//! feature asks its host to deflate the PNG data of a render's output, and holds the render's
//! warnings until it has.

use std::{
  collections::HashSet,
  fmt,
  mem::{replace, take},
  sync::Arc,
};

use serde::{Deserialize, Serialize};
use takumi_core::{
  Fonts,
  diagnostics::{self, Warning},
  layout::{
    inline::GraphemeImages,
    needs::{Fallback, RenderNeeds},
  },
  resources::{
    cache::CacheMode,
    deflate::Deflate,
    font::{
      FontError,
      woff2::{Woff2, Woff2Error},
    },
  },
};

use crate::{
  DEFAULT_FONT_FAMILY, FontScope, FontStore,
  input::{Font, FontOptions, ImageSource, ListedFont},
  registrations::Retention,
};

/// The characters a missing-glyph warning names before it counts the rest.
const SHOWN_CHARACTERS: usize = 20;

/// The magic number a WOFF2 file starts with.
const WOFF2_SIGNATURE: &[u8] = b"wOF2";

/// Whether a render that read as `needs` draws with the default font once registered fonts are
/// all it lacks: some character no registered font draws, or a text naming the font's family.
pub fn falls_back_to_default_font(needs: &RenderNeeds) -> bool {
  !needs.missing_characters.is_empty()
    || needs
      .unresolved_families
      .iter()
      .any(|family| family.eq_ignore_ascii_case(DEFAULT_FONT_FAMILY))
}

/// A font of a render's `fonts` list, or one its `loadFallbacks` returned, described before its
/// bytes arrive.
#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct JobFont {
  /// The key the renderer keeps it under.
  key: String,
  #[serde(default)]
  options: FontOptions,
  /// Loaded with `cache: "none"`, so it is forgotten once the renders that loaded it settle.
  #[serde(default)]
  transient: bool,
  /// The render goes on without it when it fails, as `@font-face` moves on past a failed `src`.
  #[serde(default)]
  optional: bool,
}

impl JobFont {
  /// The key the renderer keeps it under.
  pub fn key(&self) -> &str {
    &self.key
  }
}

/// What a job reads its source with besides the source and its layout.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct JobPlan {
  /// The render's `fonts` list.
  fonts: Option<Vec<JobFont>>,
  /// The families the render falls back through, or by default the ones its fonts register.
  font_families: Option<Vec<String>>,
  /// The image `src` each grapheme cluster draws as.
  grapheme_images: Option<Vec<GraphemeImage>>,
  /// Asks for the images and `@font-face` files the source reaches.
  #[serde(default)]
  fetch: bool,
  /// Asks for the graphemes no font draws, once, for the host's `loadFallbacks`.
  #[serde(default)]
  fallbacks: bool,
  /// How the images the job asks for are kept once decoded.
  image_cache: Option<CacheMode>,
}

/// What a job still lacks, which its host fetches and hands to the next [`Job::step`].
#[derive(Serialize, Default, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Needs {
  /// The URLs of the images the source draws.
  #[serde(skip_serializing_if = "Vec::is_empty")]
  pub images: Vec<String>,
  /// The URLs of the `@font-face` files the text loads.
  #[serde(skip_serializing_if = "Vec::is_empty")]
  pub font_files: Vec<String>,
  /// The indices of the plan's fonts the text loads.
  #[serde(skip_serializing_if = "Vec::is_empty")]
  pub fonts: Vec<usize>,
  /// The graphemes no font draws, for the host's `loadFallbacks`.
  #[serde(skip_serializing_if = "Vec::is_empty")]
  pub fallbacks: Vec<Fallback>,
  /// The default font's bytes, which text no registered font draws falls back to.
  #[serde(skip_serializing_if = "std::ops::Not::not")]
  pub default_font: bool,
  /// The data the host decompresses, in the order the next answer's `decompressed` follows.
  #[serde(skip_serializing_if = "Vec::is_empty")]
  pub decompress: Vec<Compressed>,
  /// The data the host compresses, in the order the next answer's `compressed` follows.
  #[serde(skip_serializing_if = "Vec::is_empty")]
  pub compress: Vec<Uncompressed>,
}

impl Needs {
  fn is_empty(&self) -> bool {
    self.images.is_empty()
      && self.font_files.is_empty()
      && self.fonts.is_empty()
      && self.fallbacks.is_empty()
      && !self.default_font
      && self.decompress.is_empty()
      && self.compress.is_empty()
  }
}

/// Data the host decompresses, as a `DecompressionStream` of `format` would.
#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct Compressed {
  /// The `DecompressionStream` format, `"brotli"` for the stream of a WOFF2 font.
  pub format: &'static str,
  #[serde(with = "serde_bytes")]
  pub data: Vec<u8>,
  /// The exact length the data decompresses to, past which the host stops.
  pub length: usize,
}

/// Data the host compresses, as a `CompressionStream` of `format` would.
#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct Uncompressed {
  /// The `CompressionStream` format, `"deflate"` for a zlib stream.
  pub format: &'static str,
  #[serde(with = "serde_bytes")]
  pub data: Vec<u8>,
  /// The zlib level, from 0 to 9, for a host that can choose one.
  pub level: u8,
}

impl From<Deflate> for Uncompressed {
  fn from(deflate: Deflate) -> Self {
    Self {
      format: "deflate",
      data: deflate.data,
      level: deflate.level,
    }
  }
}

/// What the host fetched for the last [`Needs`], each entry naming a blob by its index or the
/// reason it failed.
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Answer {
  pub images: Vec<FetchedUrl>,
  pub font_files: Vec<FetchedUrl>,
  pub fonts: Vec<FetchedFont>,
  /// What `loadFallbacks` returned, when the job asked.
  pub fallbacks: Option<FallbackAssets>,
  /// The default font, when the job asked.
  pub default_font: Option<Processed>,
  /// What the host decompressed, in the order the job asked.
  pub decompressed: Vec<Processed>,
  /// What the host compressed, in the order the job asked.
  pub compressed: Vec<Processed>,
}

impl Answer {
  /// The indices of the blobs that hold fonts.
  fn font_blobs(&self) -> Vec<usize> {
    let fallbacks = self.fallbacks.iter().flat_map(|assets| &assets.fonts);

    self
      .font_files
      .iter()
      .filter_map(|fetched| fetched.blob)
      .chain(self.fonts.iter().filter_map(|fetched| fetched.blob))
      .chain(self.default_font.iter().filter_map(|fetched| fetched.blob))
      .chain(fallbacks.filter_map(|fetched| fetched.blob))
      .collect()
  }
}

/// The blob holding what the host made of data the job handed it, or why it failed.
#[derive(Deserialize)]
pub struct Processed {
  pub blob: Option<usize>,
  pub error: Option<String>,
}

/// A resource fetched by URL: the blob holding its bytes, why it failed, or neither when it was
/// left out quietly.
#[derive(Deserialize)]
pub struct FetchedUrl {
  pub url: String,
  pub blob: Option<usize>,
  pub error: Option<String>,
}

/// A font of the plan, by its index: the blob holding its bytes, or why it failed.
#[derive(Deserialize)]
pub struct FetchedFont {
  pub index: usize,
  pub blob: Option<usize>,
  pub error: Option<String>,
}

/// The fonts and grapheme images `loadFallbacks` returned.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct FallbackAssets {
  pub fonts: Vec<FallbackFont>,
  /// The image `src` each grapheme draws as.
  pub images: Vec<GraphemeImage>,
}

/// The image a grapheme cluster draws as, in place of its glyphs.
#[derive(Deserialize)]
pub struct GraphemeImage {
  pub grapheme: String,
  pub src: String,
}

/// A font `loadFallbacks` returned: the blob holding its bytes, or why it failed.
#[derive(Deserialize)]
pub struct FallbackFont {
  pub font: JobFont,
  pub blob: Option<usize>,
  pub error: Option<String>,
}

/// A warning a job gives, by its code and the text takumi prints for it.
#[derive(Serialize, Clone, Debug, PartialEq, Eq, Hash)]
pub struct JobWarning {
  pub code: String,
  pub message: String,
}

impl From<Warning> for JobWarning {
  fn from(warning: Warning) -> Self {
    Self {
      code: warning.code().as_str().to_owned(),
      message: warning.to_string(),
    }
  }
}

impl JobWarning {
  fn new(code: &str, message: String) -> Self {
    Self {
      code: code.to_owned(),
      message,
    }
  }

  /// The font `source`, the URL of an `@font-face` file or the key of a listed font, failed to load
  /// with `reason`.
  fn font_load_failed(source: &str, reason: &str) -> Self {
    Self::new(
      "font-load-failed",
      format!("Failed to load the font {source}: {reason}"),
    )
  }
}

/// Why a job failed.
#[derive(Debug)]
pub enum JobError {
  /// A font of the render that is not optional does not decode.
  Font(FontError),
  /// A font of the render that is not optional failed to load in the host.
  Load { source: String, reason: String },
}

impl fmt::Display for JobError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Self::Font(error) => error.fmt(f),
      Self::Load { source, reason } => write!(f, "Failed to load the font {source}: {reason}"),
    }
  }
}

impl std::error::Error for JobError {}

/// What the next step of a job is.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
  /// The resources the job lacks.
  Needs(Needs),
  /// Every resource is settled, and [`Job::inputs`] draws the render.
  Ready,
}

/// What a read or the render draws with besides its source and layout.
pub struct Inputs<'a> {
  pub fonts: Arc<Fonts>,
  pub font_families: Option<Vec<String>>,
  pub grapheme_images: GraphemeImages,
  /// Every image the job holds. A read decodes only the SVG ones.
  pub images: &'a [ImageSource],
}

#[derive(Clone, PartialEq, Eq)]
enum Load {
  Pending,
  /// The family names it registered.
  Loaded(Vec<String>),
  Failed,
}

struct Listed {
  font: JobFont,
  load: Load,
}

#[derive(PartialEq, Eq)]
enum Fallbacks {
  Off,
  Waiting,
  Asked,
}

/// A blob the host sent, or why the WOFF2 font it held failed to rebuild.
type Blob = Result<Vec<u8>, FontError>;

/// An answer held while the host decompresses the WOFF2 fonts among its blobs.
struct Held {
  answer: Answer,
  blobs: Vec<Blob>,
  /// The index of each blob the host decompresses the stream of, in the order the job asked.
  fonts: Vec<usize>,
}

/// A render in progress. It holds a lease on every font file it uses until [`Job::close`].
pub struct Job {
  lease: u32,
  /// Registers its fonts for good, as `registerFont` does.
  pins: bool,
  /// Asks the host to decompress the stream of each WOFF2 font, which this build cannot.
  decompresses: bool,
  held: Option<Held>,
  /// The warnings of a render whose output waits on the host to compress its data.
  compressing: Option<Vec<JobWarning>>,
  fonts: Vec<Listed>,
  /// The render listed fonts, so it falls back through the families they register.
  listed: bool,
  /// Some listed font serves a `unicodeRange`, so only the subsets a read reaches load.
  subsets: bool,
  /// The fonts `loadFallbacks` returned join the renderer's fallback chain instead of naming
  /// families, as the render listed no font and named no family.
  implicit_families: bool,
  font_families: Option<Vec<String>>,
  fetch: bool,
  fallbacks: Fallbacks,
  /// The default font was asked for, which the job does once.
  asked_default_font: bool,
  images: Vec<ImageSource>,
  image_cache: Option<CacheMode>,
  /// The image URLs asked for, each at most once.
  asked_images: HashSet<String>,
  failed_images: Vec<(String, String)>,
  grapheme_images: Vec<GraphemeImage>,
  /// The `@font-face` files handled, each at most once.
  tried_files: HashSet<String>,
  /// The `@font-face` files and optional fonts that failed, which each read moves on from.
  failed: Vec<String>,
  /// The warnings loading gave.
  warnings: Vec<JobWarning>,
  /// The warnings the reads gave, each with the most copies any read gave, since reads repeat them.
  read_warnings: Vec<JobWarning>,
  /// The last read, which tells what no font draws.
  coverage: Option<RenderNeeds>,
}

impl Job {
  /// A job for `plan` with the `images` the render provides, leasing its files from `store`.
  pub fn new(store: &FontStore, plan: JobPlan, images: Vec<ImageSource>) -> Self {
    let listed = plan.fonts.is_some();
    let fonts: Vec<Listed> = plan
      .fonts
      .unwrap_or_default()
      .into_iter()
      .map(|font| Listed {
        font,
        load: Load::Pending,
      })
      .collect();

    Self {
      lease: store.lease_fonts(),
      pins: false,
      decompresses: !cfg!(feature = "brotli"),
      held: None,
      compressing: None,
      subsets: fonts.iter().any(|listed| listed.font.options.is_subset()),
      fonts,
      listed,
      implicit_families: false,
      font_families: plan.font_families,
      fetch: plan.fetch,
      fallbacks: if plan.fallbacks {
        Fallbacks::Waiting
      } else {
        Fallbacks::Off
      },
      asked_default_font: false,
      asked_images: images.iter().map(|image| image.src().to_owned()).collect(),
      images,
      image_cache: plan.image_cache,
      failed_images: Vec::new(),
      grapheme_images: plan.grapheme_images.unwrap_or_default(),
      tried_files: HashSet::new(),
      failed: Vec::new(),
      warnings: Vec::new(),
      read_warnings: Vec::new(),
      coverage: None,
    }
  }

  /// A job registering `font` for good, as `registerFont` does, whose first step takes its bytes
  /// as the font of index 0.
  pub fn registration(store: &FontStore, font: JobFont) -> Self {
    let mut job = Self::new(
      store,
      JobPlan {
        fonts: Some(vec![JobFont {
          transient: false,
          optional: false,
          ..font
        }]),
        ..JobPlan::default()
      },
      Vec::new(),
    );

    job.pins = true;
    job
  }

  /// Takes what the host fetched, then reads with `read` until the job needs more or is ready.
  pub fn step<E: From<JobError>>(
    &mut self,
    store: &FontStore,
    answer: Answer,
    blobs: Vec<Vec<u8>>,
    read: &mut dyn FnMut(Inputs<'_>) -> Result<RenderNeeds, E>,
  ) -> Result<Step, E> {
    let (answer, blobs) = match self.unpack(answer, blobs) {
      Ok(unpacked) => unpacked,
      Err(needs) => return Ok(Step::Needs(*needs)),
    };

    self.take(store, answer, blobs)?;

    loop {
      self.forget_released(store);

      // A held font loads for free, and a held subset never shows up as a pending face to a read.
      let (pending, _) = self.uncached(store, |_| true);

      // A list without subsets loads every font before the first read.
      if !self.subsets && !pending.is_empty() {
        return Ok(Step::Needs(Needs {
          fonts: pending,
          ..Needs::default()
        }));
      }

      if !self.reads(store) {
        return Ok(Step::Ready);
      }

      let needs = self.read(store, read)?;
      let reached = self.reached(&needs);
      let (fonts, held) = self.uncached(store, |id| reached.contains(&id));
      let mut asked = Needs {
        fonts,
        ..Needs::default()
      };

      if self.fetch {
        for url in needs.font_files.iter().chain(&needs.loaded_font_files) {
          if self.tried_files.insert(url.clone()) && !store.cached_font_file(url, self.lease) {
            asked.font_files.push(url.clone());
          }
        }

        for url in &needs.images {
          if self.asked_images.insert(url.clone()) {
            asked.images.push(url.clone());
          }
        }
      }

      if !asked.is_empty() {
        return Ok(Step::Needs(asked));
      }

      // The read saw the fonts the store held as loading.
      if held {
        continue;
      }

      if self.draws_default_font(store, &needs) {
        self.asked_default_font = true;

        return Ok(Step::Needs(Needs {
          default_font: true,
          ..Needs::default()
        }));
      }

      if self.fallbacks == Fallbacks::Waiting && !needs.fallbacks.is_empty() {
        self.fallbacks = Fallbacks::Asked;

        return Ok(Step::Needs(Needs {
          fallbacks: needs.fallbacks,
          ..Needs::default()
        }));
      }

      self.touch(store, &needs);
      self.coverage = Some(needs);

      return Ok(Step::Ready);
    }
  }

  /// Asks the host to deflate `data` for a render that gave `warnings`, which the job holds until
  /// [`Self::compressed`].
  pub fn compress(&mut self, data: Vec<Deflate>, warnings: Vec<JobWarning>) -> Needs {
    self.compressing = Some(warnings);

    Needs {
      compress: data.into_iter().map(Uncompressed::from).collect(),
      ..Needs::default()
    }
  }

  /// Whether the job waits on the host to compress the data of a render.
  pub fn is_compressing(&self) -> bool {
    self.compressing.is_some()
  }

  /// The warnings of the render whose data the job asked the host to compress, with the streams in
  /// `answer` and `blobs`, or why the host failed to compress one.
  pub fn compressed(
    &mut self,
    answer: Answer,
    mut blobs: Vec<Vec<u8>>,
  ) -> (Vec<JobWarning>, Result<Vec<Vec<u8>>, String>) {
    let warnings = self.compressing.take().unwrap_or_default();
    let streams = answer
      .compressed
      .into_iter()
      .map(|compressed| match (compressed.blob, compressed.error) {
        (_, Some(error)) => Err(error),
        (Some(blob), None) => blobs
          .get_mut(blob)
          .map(take)
          .ok_or_else(|| format!("the answer has no blob {blob}")),
        (None, None) => Err("the answer names no blob".to_owned()),
      })
      .collect();

    (warnings, streams)
  }

  /// Leases again the `@font-face` files the render draws with, so the cache counts them used as
  /// the render runs rather than when the first read found them.
  fn touch(&self, store: &FontStore, needs: &RenderNeeds) {
    for url in &needs.loaded_font_files {
      store.cached_font_file(url, self.lease);
    }
  }

  /// What the render draws with once the job is ready.
  pub fn inputs(&self, store: &FontStore) -> Inputs<'_> {
    let scope = FontScope {
      listed: self
        .fonts
        .iter()
        .filter(|listed| matches!(listed.load, Load::Loaded(_)))
        .map(|listed| listed.font.key.clone())
        .collect(),
      failed: self.failed.clone(),
    };

    Inputs {
      fonts: store.for_render(&scope),
      font_families: self.render_families(),
      grapheme_images: self.graphemes(),
      images: &self.images,
    }
  }

  /// Every warning of the job, followed by the ones `rendered` gave that the reads did not.
  pub fn warnings(&self, rendered: Vec<Warning>) -> Vec<JobWarning> {
    let mut given: Vec<JobWarning> = self
      .read_warnings
      .iter()
      .chain(&self.warnings)
      .cloned()
      .chain(self.undrawn())
      .collect();
    let rendered = reported(rendered);
    let fresh = without_repeats(rendered, &given);

    given.extend(fresh);
    given
  }

  /// Releases the job's leases and forgets the fonts it loaded with `cache: "none"` that no render
  /// asked to keep.
  pub fn close(self, store: &FontStore) {
    store.release_fonts(self.lease);
    store.settle(
      &self
        .fonts
        .iter()
        .filter(|listed| listed.font.transient)
        .map(|listed| listed.font.key.clone())
        .collect::<Vec<_>>(),
    );
  }

  /// Whether the job reads its source at all, which only fetching, subsets, `loadFallbacks`, and a
  /// default font the host has yet to give need.
  fn reads(&self, store: &FontStore) -> bool {
    self.fetch
      || self.subsets
      || self.fallbacks != Fallbacks::Off
      || (!self.pins && store.awaits_default_font())
  }

  /// Whether the render falls back to the default font, which the job then asks the host for.
  fn draws_default_font(&self, store: &FontStore, needs: &RenderNeeds) -> bool {
    !self.asked_default_font
      && !self.pins
      && store.awaits_default_font()
      && falls_back_to_default_font(needs)
  }

  /// The pending fonts `wanted` keeps that the store does not hold, and whether it held any, which
  /// it marks loaded.
  fn uncached(&mut self, store: &FontStore, wanted: impl Fn(usize) -> bool) -> (Vec<usize>, bool) {
    let mut pending = Vec::new();
    let mut held = false;

    for (id, listed) in self.fonts.iter_mut().enumerate() {
      if listed.load != Load::Pending || !wanted(id) {
        continue;
      }

      match store.cached(&listed.font.key, self.pins, Some(self.lease)) {
        Some(families) => {
          // A font the store held before stays, whatever this render's `cache` says.
          if !listed.font.transient {
            store.keep(&listed.font.key, true);
          }

          listed.load = Load::Loaded(families.into_iter().map(|family| family.name).collect());
          held = true;
        }
        None => pending.push(id),
      }
    }

    (pending, held)
  }

  /// Marks the loaded fonts no registration holds any more, as after `clearFonts`, as pending, so
  /// the job loads them again.
  fn forget_released(&mut self, store: &FontStore) {
    for listed in &mut self.fonts {
      if matches!(listed.load, Load::Loaded(_)) && !store.knows(&listed.font.key) {
        listed.load = Load::Pending;
      }
    }
  }

  /// The ids of the listed fonts `needs` loads, without the subsets it does not reach.
  fn reached(&self, needs: &RenderNeeds) -> Vec<usize> {
    (0..self.fonts.len())
      .filter(|&id| {
        !self.fonts[id].font.options.is_subset() || needs.faces.binary_search(&id).is_ok()
      })
      .collect()
  }

  /// Reads the source with `read` under the fonts as they are now.
  fn read<E>(
    &mut self,
    store: &FontStore,
    read: &mut dyn FnMut(Inputs<'_>) -> Result<RenderNeeds, E>,
  ) -> Result<RenderNeeds, E> {
    let listed: Vec<ListedFont> = self
      .fonts
      .iter()
      .map(|listed| match listed.load {
        Load::Failed => ListedFont::bare(listed.font.key.clone()),
        _ => ListedFont {
          key: listed.font.key.clone(),
          options: listed.font.options.clone(),
        },
      })
      .collect();
    let scope = FontScope {
      listed: listed.iter().map(|font| font.key.clone()).collect(),
      failed: self.failed.clone(),
    };
    let pending = self.listed.then(|| store.read_listed(listed));
    let mut families = self.font_families.clone();
    let fonts = if self.implicit_families {
      store.for_needs(&mut None, pending.as_ref(), &scope)
    } else {
      store.for_needs(&mut families, pending.as_ref(), &scope)
    };
    let inputs = Inputs {
      fonts,
      font_families: families,
      grapheme_images: self.graphemes(),
      images: &self.images,
    };
    let (needs, warnings) = diagnostics::collect(|| read(inputs));
    let warnings = reported(warnings);
    let fresh = without_repeats(warnings, &self.read_warnings);

    self.read_warnings.extend(fresh);

    needs
  }

  /// `answer` and its blobs, each WOFF2 font among them rebuilt from the stream the host
  /// decompressed, or what the host decompresses first, holding the answer until it has.
  fn unpack(
    &mut self,
    answer: Answer,
    blobs: Vec<Vec<u8>>,
  ) -> Result<(Answer, Vec<Blob>), Box<Needs>> {
    if let Some(mut held) = self.held.take() {
      for (&index, decompressed) in held.fonts.iter().zip(answer.decompressed) {
        let stream = decompressed.blob.and_then(|blob| blobs.get(blob));

        if let Some(Ok(file)) = held.blobs.get(index) {
          let rebuilt = match stream {
            Some(stream) => Woff2::parse(file).and_then(|woff2| woff2.into_sfnt_from(stream)),
            None => Err(Woff2Error::Brotli),
          };

          held.blobs[index] = rebuilt.map_err(|error| FontError::Woff(Box::new(error)));
        }
      }

      return Ok((held.answer, held.blobs));
    }

    let mut blobs: Vec<Blob> = blobs.into_iter().map(Ok).collect();

    if !self.decompresses {
      return Ok((answer, blobs));
    }

    let mut fonts = Vec::new();
    let mut decompress = Vec::new();

    for index in answer.font_blobs() {
      let Some(Ok(file)) = blobs.get(index) else {
        continue;
      };

      if !file.starts_with(WOFF2_SIGNATURE) || fonts.contains(&index) {
        continue;
      }

      let stream = Woff2::parse(file).map(|woff2| Compressed {
        format: "brotli",
        data: woff2.compressed().to_vec(),
        length: woff2.decompressed_len(),
      });

      match stream {
        Ok(stream) => {
          decompress.push(stream);
          fonts.push(index);
        }
        Err(error) => blobs[index] = Err(FontError::Woff(Box::new(error))),
      }
    }

    if fonts.is_empty() {
      return Ok((answer, blobs));
    }

    self.held = Some(Held {
      answer,
      blobs,
      fonts,
    });

    Err(Box::new(Needs {
      decompress,
      ..Needs::default()
    }))
  }

  /// Registers what the host fetched.
  fn take<E: From<JobError>>(
    &mut self,
    store: &FontStore,
    answer: Answer,
    mut blobs: Vec<Blob>,
  ) -> Result<(), E> {
    let mut blob = |index: Option<usize>| {
      index
        .and_then(|index| blobs.get_mut(index))
        .map(|blob| replace(blob, Ok(Vec::new())))
    };

    for fetched in answer.images {
      match blob(fetched.blob) {
        Some(Ok(data)) => {
          self
            .images
            .push(ImageSource::fetched(&fetched.url, data, self.image_cache));
        }
        _ => {
          let reason = fetched.error.unwrap_or_default();

          // A grapheme whose image failed falls back to the fonts.
          self
            .grapheme_images
            .retain(|image| image.src != fetched.url);
          self.failed_images.push((fetched.url, reason));
        }
      }
    }

    for fetched in answer.font_files {
      let url = fetched.url;
      let loaded = match blob(fetched.blob) {
        Some(Ok(data)) => store
          .cache_font_file(&url, data, Some(self.lease))
          .map_err(|error| error.to_string()),
        Some(Err(error)) => Err(error.to_string()),
        None => Err(fetched.error.unwrap_or_default()),
      };

      if let Err(reason) = loaded {
        self
          .warnings
          .push(JobWarning::font_load_failed(&url, &reason));
        self.failed.push(url);
      }
    }

    // Every font loads first, so an optional font that fails after a required one still warns.
    let mut failure = None;

    for fetched in answer.fonts {
      let data = blob(fetched.blob);

      if let Err(error) = self.load(store, fetched.index, data, fetched.error) {
        failure.get_or_insert(error);
      }
    }

    if let Some(fetched) = answer.default_font {
      match blob(fetched.blob) {
        Some(Ok(data)) => store.install_default_font(data).map_err(JobError::Font)?,
        _ => {
          return Err(
            JobError::Load {
              source: DEFAULT_FONT_FAMILY.to_owned(),
              reason: fetched.error.unwrap_or_default(),
            }
            .into(),
          );
        }
      }
    }

    if let Some(assets) = answer.fallbacks {
      let added = self.fonts.len();

      for image in assets.images {
        self
          .grapheme_images
          .retain(|held| held.grapheme != image.grapheme);
        self.grapheme_images.push(image);
      }

      for fetched in assets.fonts {
        let font = fetched.font;

        // An earlier failure under a key the hook returns again does not keep its font out.
        self.failed.retain(|failed| *failed != font.key);
        self.fonts.push(Listed {
          font,
          load: Load::Pending,
        });

        let data = blob(fetched.blob);

        if let Err(error) = self.load(store, self.fonts.len() - 1, data, fetched.error) {
          failure.get_or_insert(error);
        }
      }

      self.add_fallback_families(added);
    }

    failure.map_or(Ok(()), |error| Err(error.into()))
  }

  /// Registers the font `id` from `data`, or records why it failed. A font that is not optional
  /// fails the job.
  fn load(
    &mut self,
    store: &FontStore,
    id: usize,
    data: Option<Blob>,
    error: Option<String>,
  ) -> Result<(), JobError> {
    let Some(listed) = self.fonts.get_mut(id) else {
      return Ok(());
    };
    let font = &listed.font;

    // Another render registered it since this one asked, so its bytes are not needed, and a
    // render that keeps it is not undone.
    if let Some(families) = data
      .as_ref()
      .and_then(|_| store.cached(&font.key, self.pins, Some(self.lease)))
    {
      if !font.transient {
        store.keep(&font.key, true);
      }

      listed.load = Load::Loaded(families.into_iter().map(|family| family.name).collect());

      return Ok(());
    }

    let retention = if self.pins {
      Retention::Pinned
    } else if font.transient {
      Retention::Transient
    } else {
      Retention::Evictable
    };
    let registered = match data {
      Some(Ok(data)) => store
        .register(
          Font::new(data, font.options.clone()),
          Some(&font.key),
          retention,
          Some(self.lease),
        )
        .map_err(JobError::Font),
      Some(Err(error)) => Err(JobError::Font(error)),
      None => Err(JobError::Load {
        source: font.key.clone(),
        reason: error.unwrap_or_default(),
      }),
    };

    match registered {
      Ok(families) => {
        listed.load = Load::Loaded(families.into_iter().map(|family| family.name).collect());
      }
      Err(error) => {
        if !font.optional {
          return Err(error);
        }

        let reason = match error {
          JobError::Font(error) => error.to_string(),
          JobError::Load { reason, .. } => reason,
        };

        self
          .warnings
          .push(JobWarning::font_load_failed(&font.key, &reason));
        self.failed.push(font.key.clone());
        listed.load = Load::Failed;
      }
    }

    Ok(())
  }

  /// Names the families the fonts `loadFallbacks` returned, from `added` on, register after the
  /// render's own, or lets them join the renderer's fallback chain when the render named none.
  fn add_fallback_families(&mut self, added: usize) {
    match &mut self.font_families {
      Some(families) => {
        for listed in &self.fonts[added..] {
          if let Load::Loaded(names) = &listed.load {
            for name in names {
              if !families.contains(name) {
                families.push(name.clone());
              }
            }
          }
        }
      }
      None => self.implicit_families = !self.listed,
    }

    self.listed = true;
  }

  /// The families the render falls back through: the ones it names, or the ones its loaded fonts
  /// register.
  fn render_families(&self) -> Option<Vec<String>> {
    if self.font_families.is_some() || !self.listed || self.implicit_families {
      return self.font_families.clone();
    }

    let mut families: Vec<String> = Vec::new();

    for listed in &self.fonts {
      if let Load::Loaded(names) = &listed.load {
        for name in names {
          if !families.contains(name) {
            families.push(name.clone());
          }
        }
      }
    }

    Some(families)
  }

  fn graphemes(&self) -> GraphemeImages {
    self
      .grapheme_images
      .iter()
      .map(|image| (image.grapheme.as_str(), image.src.as_str()))
      .collect()
  }

  /// The warnings about what the last read found no font for, and the images that failed to load.
  /// Only a job that fetches or calls `loadFallbacks` checks what no font draws.
  fn undrawn(&self) -> Vec<JobWarning> {
    let mut warnings = Vec::new();
    let coverage = self
      .coverage
      .as_ref()
      .filter(|_| self.fetch || self.fallbacks != Fallbacks::Off);

    if let Some(coverage) = coverage {
      let missing = &coverage.missing_characters;

      if !missing.is_empty() {
        let shown: String = missing.iter().take(SHOWN_CHARACTERS).collect();
        let rest = match missing.len().saturating_sub(SHOWN_CHARACTERS) {
          0 => String::new(),
          more => format!(" or {more} more characters"),
        };
        let them = if missing.len() > 1 { "them" } else { "it" };

        warnings.push(JobWarning::new(
          "missing-glyph",
          format!(
            "No font draws \"{shown}\"{rest}. Add a font that covers {them} to `fonts`, or return one from `loadFallbacks`."
          ),
        ));
      }

      for family in &coverage.unresolved_families {
        warnings.push(JobWarning::new(
          "unresolved-font-family",
          format!(
            "No font provides the family \"{family}\". Add a font named \"{family}\" to `fonts`, or correct the name."
          ),
        ));
      }
    }

    for (src, reason) in &self.failed_images {
      warnings.push(JobWarning::new(
        "image-load-failed",
        format!("Failed to load the image {src}: {reason}"),
      ));
    }

    warnings
  }
}

/// The warnings a binding call gave that a job reports. An unresolved family is left out, since
/// [`Job::undrawn`] names it from what the render needs.
fn reported(warnings: Vec<Warning>) -> Vec<JobWarning> {
  warnings
    .into_iter()
    .map(JobWarning::from)
    .filter(|warning| warning.code != "unresolved-font-family")
    .collect()
}

/// `warnings` without one copy of each warning in `seen`, so a warning `seen` holds twice drops
/// twice and two elements with the same problem still give two.
fn without_repeats(warnings: Vec<JobWarning>, seen: &[JobWarning]) -> Vec<JobWarning> {
  let mut pending: Vec<&JobWarning> = seen.iter().collect();

  warnings
    .into_iter()
    .filter(
      |warning| match pending.iter().position(|seen| *seen == warning) {
        Some(index) => {
          pending.swap_remove(index);
          false
        }
        None => true,
      },
    )
    .collect()
}

#[cfg(test)]
mod tests {
  use std::{collections::VecDeque, fs};

  use brotli_decompressor::BrotliDecompress;
  use takumi_core::{Cache, layout::needs::Fallback};

  use super::*;

  const FONT: &str = "../assets/fonts/plus-jakarta-sans/PlusJakartaSans-VariableFont_wght.woff2";

  fn font_bytes() -> Vec<u8> {
    fs::read(FONT).unwrap()
  }

  fn store() -> FontStore {
    FontStore::with_default_font(Cache::default(), false).unwrap()
  }

  fn plan(json: &str) -> JobPlan {
    serde_json::from_str(json).unwrap()
  }

  fn answer(json: &str) -> Answer {
    serde_json::from_str(json).unwrap()
  }

  fn needs(json: &str) -> Needs {
    let value: serde_json::Value = serde_json::from_str(json).unwrap();
    let list = |key: &str| -> Vec<String> {
      value[key]
        .as_array()
        .map(|items| {
          items
            .iter()
            .map(|item| item.as_str().unwrap().to_owned())
            .collect()
        })
        .unwrap_or_default()
    };

    Needs {
      images: list("images"),
      font_files: list("fontFiles"),
      fonts: value["fonts"]
        .as_array()
        .map(|items| {
          items
            .iter()
            .map(|item| item.as_u64().unwrap() as usize)
            .collect()
        })
        .unwrap_or_default(),
      fallbacks: Vec::new(),
      default_font: false,
      decompress: Vec::new(),
      compress: Vec::new(),
    }
  }

  const DEFAULT_FONT_FILE: &str = "../assets/fonts/geist/geist-latin-wght-300-800.ttf";

  fn lazy_store() -> FontStore {
    FontStore::lazy(Cache::default()).unwrap()
  }

  fn default_font_needs() -> Needs {
    Needs {
      default_font: true,
      ..Needs::default()
    }
  }

  /// A reader answering each read with the next of `reads`, then the last one again, recording
  /// the families and SVG count each read saw.
  struct Script {
    reads: VecDeque<RenderNeeds>,
    last: RenderNeeds,
    seen: Vec<Option<Vec<String>>>,
  }

  impl Script {
    fn new(reads: Vec<RenderNeeds>) -> Self {
      Self {
        reads: reads.into(),
        last: RenderNeeds::default(),
        seen: Vec::new(),
      }
    }

    fn step(
      &mut self,
      job: &mut Job,
      store: &FontStore,
      answer: Answer,
      blobs: Vec<Vec<u8>>,
    ) -> Result<Step, JobError> {
      job.step(store, answer, blobs, &mut |inputs: Inputs<'_>| {
        self.seen.push(inputs.font_families);

        if let Some(next) = self.reads.pop_front() {
          self.last = next;
        }

        Ok(self.last.clone())
      })
    }
  }

  fn read(build: impl FnOnce(&mut RenderNeeds)) -> RenderNeeds {
    let mut needs = RenderNeeds::default();

    build(&mut needs);
    needs
  }

  #[test]
  fn asks_for_the_default_font_once_text_falls_back_to_it() {
    let store = lazy_store();
    let mut job = Job::new(&store, plan(r#"{ "fetch": true }"#), Vec::new());
    let mut script = Script::new(vec![
      read(|needs| needs.missing_characters = vec!['a']),
      RenderNeeds::default(),
    ]);

    assert_eq!(
      script
        .step(&mut job, &store, Answer::default(), Vec::new())
        .unwrap(),
      Step::Needs(default_font_needs())
    );
    assert!(store.awaits_default_font());
    assert_eq!(
      script
        .step(
          &mut job,
          &store,
          answer(r#"{ "defaultFont": { "blob": 0 } }"#),
          vec![fs::read(DEFAULT_FONT_FILE).unwrap()]
        )
        .unwrap(),
      Step::Ready
    );
    assert!(!store.awaits_default_font());
    job.close(&store);

    let mut next = Job::new(&store, plan(r#"{ "fetch": true }"#), Vec::new());
    let mut script = Script::new(vec![read(|needs| needs.missing_characters = vec!['a'])]);

    assert_eq!(
      script
        .step(&mut next, &store, Answer::default(), Vec::new())
        .unwrap(),
      Step::Ready
    );
    next.close(&store);
  }

  #[test]
  fn asks_for_the_default_font_by_its_family_name() {
    let store = lazy_store();
    let mut job = Job::new(&store, plan(r#"{ "fetch": true }"#), Vec::new());
    let mut script = Script::new(vec![read(|needs| {
      needs.unresolved_families = vec!["geist".into()]
    })]);

    assert_eq!(
      script
        .step(&mut job, &store, Answer::default(), Vec::new())
        .unwrap(),
      Step::Needs(default_font_needs())
    );
    job.close(&store);
  }

  #[test]
  fn leaves_the_default_font_when_registered_fonts_draw_the_text() {
    let store = lazy_store();
    let mut job = Job::new(&store, plan(r#"{ "fetch": true }"#), Vec::new());
    let mut script = Script::new(vec![read(|needs| {
      needs.unresolved_families = vec!["Inter".into()]
    })]);

    assert_eq!(
      script
        .step(&mut job, &store, Answer::default(), Vec::new())
        .unwrap(),
      Step::Ready
    );
    assert!(store.awaits_default_font());
    job.close(&store);
  }

  #[test]
  fn an_embedded_default_font_is_never_asked_for() {
    let store = FontStore::new(Cache::default()).unwrap();
    let mut job = Job::new(&store, plan(r#"{ "fetch": true }"#), Vec::new());
    let mut script = Script::new(vec![read(|needs| needs.missing_characters = vec!['a'])]);

    assert_eq!(store.awaits_default_font(), !cfg!(feature = "default-font"));

    if cfg!(feature = "default-font") {
      assert_eq!(
        script
          .step(&mut job, &store, Answer::default(), Vec::new())
          .unwrap(),
        Step::Ready
      );
    }

    job.close(&store);
  }

  #[test]
  fn a_default_font_the_host_fails_to_give_fails_the_job() {
    let store = lazy_store();
    let mut job = Job::new(&store, plan(r#"{ "fetch": true }"#), Vec::new());
    let mut script = Script::new(vec![read(|needs| needs.missing_characters = vec!['a'])]);

    script
      .step(&mut job, &store, Answer::default(), Vec::new())
      .unwrap();

    let error = script
      .step(
        &mut job,
        &store,
        answer(r#"{ "defaultFont": { "error": "no chunk" } }"#),
        Vec::new(),
      )
      .unwrap_err();

    assert_eq!(
      error.to_string(),
      "Failed to load the font Geist: no chunk"
    );
    job.close(&store);
  }

  #[test]
  fn a_registration_never_asks_for_the_default_font() {
    let store = lazy_store();
    let mut job = Job::registration(
      &store,
      JobFont {
        key: "k".into(),
        options: FontOptions::default(),
        transient: false,
        optional: false,
      },
    );
    let mut script = Script::new(vec![read(|needs| needs.missing_characters = vec!['a'])]);

    script
      .step(
        &mut job,
        &store,
        answer(r#"{ "fonts": [{ "index": 0, "blob": 0 }] }"#),
        vec![font_bytes()],
      )
      .unwrap();
    assert!(store.awaits_default_font());
    job.close(&store);
  }

  #[test]
  fn a_job_with_nothing_to_load_never_reads() {
    let store = store();
    let mut job = Job::new(&store, JobPlan::default(), Vec::new());
    let mut script = Script::new(Vec::new());

    assert_eq!(
      script
        .step(&mut job, &store, Answer::default(), Vec::new())
        .unwrap(),
      Step::Ready
    );
    assert!(script.seen.is_empty());
    job.close(&store);
  }

  #[test]
  fn asks_for_every_listed_font_before_reading_when_none_is_a_subset() {
    let store = store();
    let mut job = Job::new(
      &store,
      plan(
        r#"{ "fonts": [{ "key": "jakarta", "options": { "name": "Jakarta" } }], "fetch": true }"#,
      ),
      Vec::new(),
    );
    let mut script = Script::new(Vec::new());

    assert_eq!(
      script
        .step(&mut job, &store, Answer::default(), Vec::new())
        .unwrap(),
      Step::Needs(needs(r#"{ "fonts": [0] }"#))
    );
    assert!(script.seen.is_empty());
    assert_eq!(
      script
        .step(
          &mut job,
          &store,
          answer(r#"{ "fonts": [{ "index": 0, "blob": 0 }] }"#),
          vec![font_bytes()]
        )
        .unwrap(),
      Step::Ready
    );
    assert_eq!(
      job.inputs(&store).font_families,
      Some(vec!["Jakarta".to_owned()])
    );
    job.close(&store);

    // A later job finds the font the store still holds.
    let mut again = Job::new(
      &store,
      plan(r#"{ "fonts": [{ "key": "jakarta", "options": { "name": "Jakarta" } }] }"#),
      Vec::new(),
    );

    assert_eq!(
      script
        .step(&mut again, &store, Answer::default(), Vec::new())
        .unwrap(),
      Step::Ready
    );
    again.close(&store);
  }

  #[test]
  fn loads_only_the_subsets_a_read_reaches() {
    let store = store();
    let mut job = Job::new(
      &store,
      plan(
        r#"{ "fonts": [
          { "key": "latin", "options": { "name": "Jakarta", "unicodeRange": [[0, 255]] } },
          { "key": "greek", "options": { "name": "Jakarta", "unicodeRange": [[880, 1023]] } }
        ] }"#,
      ),
      Vec::new(),
    );
    let mut script = Script::new(vec![read(|needs| needs.faces = vec![0])]);

    assert_eq!(
      script
        .step(&mut job, &store, Answer::default(), Vec::new())
        .unwrap(),
      Step::Needs(needs(r#"{ "fonts": [0] }"#))
    );
    assert_eq!(
      script
        .step(
          &mut job,
          &store,
          answer(r#"{ "fonts": [{ "index": 0, "blob": 0 }] }"#),
          vec![font_bytes()]
        )
        .unwrap(),
      Step::Ready
    );
    assert_eq!(
      job.inputs(&store).font_families,
      Some(vec!["Jakarta".to_owned()])
    );
    job.close(&store);
  }

  #[test]
  fn a_later_render_draws_with_a_subset_the_store_holds() {
    let store = store();
    let subsets = r#"{ "fonts": [{ "key": "latin", "options": { "name": "Jakarta", "unicodeRange": [[0, 255]] } }] }"#;
    let mut first = Job::new(&store, plan(subsets), Vec::new());
    let mut script = Script::new(vec![read(|needs| needs.faces = vec![0])]);

    script
      .step(&mut first, &store, Answer::default(), Vec::new())
      .unwrap();
    script
      .step(
        &mut first,
        &store,
        answer(r#"{ "fonts": [{ "index": 0, "blob": 0 }] }"#),
        vec![font_bytes()],
      )
      .unwrap();
    first.close(&store);

    // The held subset is no pending face, so no read reaches it.
    let mut later = Job::new(&store, plan(subsets), Vec::new());
    let mut script = Script::new(vec![RenderNeeds::default()]);

    assert_eq!(
      script
        .step(&mut later, &store, Answer::default(), Vec::new())
        .unwrap(),
      Step::Ready
    );
    assert_eq!(
      later.inputs(&store).font_families,
      Some(vec!["Jakarta".to_owned()])
    );
    later.close(&store);
  }

  #[test]
  fn a_ranged_font_named_only_by_its_file_loads_before_any_read() {
    let store = store();
    let mut job = Job::new(
      &store,
      plan(r#"{ "fonts": [{ "key": "file", "options": { "unicodeRange": [[65, 65]] } }] }"#),
      Vec::new(),
    );
    let mut script = Script::new(Vec::new());

    assert_eq!(
      script
        .step(&mut job, &store, Answer::default(), Vec::new())
        .unwrap(),
      Step::Needs(needs(r#"{ "fonts": [0] }"#))
    );
    job.close(&store);
  }

  #[test]
  fn a_font_cleared_while_the_job_waits_loads_again() {
    let store = store();
    let mut job = Job::new(
      &store,
      plan(
        r#"{ "fonts": [{ "key": "jakarta", "options": { "name": "Jakarta" } }], "fetch": true }"#,
      ),
      Vec::new(),
    );
    let mut script = Script::new(vec![read(|needs| {
      needs.images = vec!["https://a/b.png".into()]
    })]);

    script
      .step(&mut job, &store, Answer::default(), Vec::new())
      .unwrap();
    assert_eq!(
      script
        .step(
          &mut job,
          &store,
          answer(r#"{ "fonts": [{ "index": 0, "blob": 0 }] }"#),
          vec![font_bytes()]
        )
        .unwrap(),
      Step::Needs(needs(r#"{ "images": ["https://a/b.png"] }"#))
    );

    store.reset().unwrap();

    assert_eq!(
      script
        .step(
          &mut job,
          &store,
          answer(r#"{ "images": [{ "url": "https://a/b.png", "error": "404" }] }"#),
          Vec::new()
        )
        .unwrap(),
      Step::Needs(needs(r#"{ "fonts": [0] }"#))
    );
    job.close(&store);
  }

  /// The brotli stream of the WOFF2 file `woff2`, decompressed.
  fn decompressed(woff2: &[u8]) -> Vec<u8> {
    let mut stream = Vec::new();

    BrotliDecompress(&mut Woff2::parse(woff2).unwrap().compressed(), &mut stream).unwrap();
    stream
  }

  #[test]
  fn asks_the_host_to_decompress_a_woff2_font_and_registers_what_it_rebuilds() {
    let store = store();
    let mut job = Job::new(
      &store,
      plan(r#"{ "fonts": [{ "key": "jakarta", "options": { "name": "Jakarta" } }] }"#),
      Vec::new(),
    );
    let mut script = Script::new(Vec::new());
    let bytes = font_bytes();
    let woff2 = Woff2::parse(&bytes).unwrap();

    job.decompresses = true;
    script
      .step(&mut job, &store, Answer::default(), Vec::new())
      .unwrap();

    assert_eq!(
      script
        .step(
          &mut job,
          &store,
          answer(r#"{ "fonts": [{ "index": 0, "blob": 0 }] }"#),
          vec![font_bytes()]
        )
        .unwrap(),
      Step::Needs(Needs {
        decompress: vec![Compressed {
          format: "brotli",
          data: woff2.compressed().to_vec(),
          length: woff2.decompressed_len(),
        }],
        ..Needs::default()
      })
    );
    assert_eq!(
      script
        .step(
          &mut job,
          &store,
          answer(r#"{ "decompressed": [{ "blob": 0 }] }"#),
          vec![decompressed(&bytes)]
        )
        .unwrap(),
      Step::Ready
    );
    assert_eq!(
      job.inputs(&store).font_families,
      Some(vec!["Jakarta".to_owned()])
    );
    job.close(&store);
  }

  #[test]
  fn a_woff2_font_the_host_fails_to_decompress_fails_as_a_bad_stream() {
    let store = store();
    let mut job = Job::new(
      &store,
      plan(r#"{ "fonts": [{ "key": "jakarta", "options": { "name": "Jakarta" } }] }"#),
      Vec::new(),
    );
    let mut script = Script::new(Vec::new());

    job.decompresses = true;
    script
      .step(&mut job, &store, Answer::default(), Vec::new())
      .unwrap();
    script
      .step(
        &mut job,
        &store,
        answer(r#"{ "fonts": [{ "index": 0, "blob": 0 }] }"#),
        vec![font_bytes()],
      )
      .unwrap();

    let failed = script.step(
      &mut job,
      &store,
      answer(r#"{ "decompressed": [{ "error": "corrupt" }] }"#),
      Vec::new(),
    );

    assert_eq!(
      failed.unwrap_err().to_string(),
      JobError::Font(FontError::Woff(Box::new(Woff2Error::Brotli))).to_string()
    );
    job.close(&store);
  }

  #[test]
  fn a_registration_pins_its_font_and_ignores_its_cache_policy() {
    let store = store();
    let font: JobFont = serde_json::from_str(
      r#"{ "key": "jakarta", "options": { "name": "Jakarta" }, "transient": true, "optional": true }"#,
    )
    .unwrap();
    let mut job = Job::registration(&store, font);
    let mut script = Script::new(Vec::new());

    assert!(matches!(
      script.step(
        &mut job,
        &store,
        answer(r#"{ "fonts": [{ "index": 0, "error": "404" }] }"#),
        Vec::new()
      ),
      Err(JobError::Load { .. })
    ));
    job.close(&store);

    let font: JobFont = serde_json::from_str(
      r#"{ "key": "jakarta", "options": { "name": "Jakarta" }, "transient": true }"#,
    )
    .unwrap();
    let mut job = Job::registration(&store, font);

    assert_eq!(
      script
        .step(
          &mut job,
          &store,
          answer(r#"{ "fonts": [{ "index": 0, "blob": 0 }] }"#),
          vec![font_bytes()]
        )
        .unwrap(),
      Step::Ready
    );
    job.close(&store);
    store.settle(&["jakarta".to_owned()]);

    assert!(store.knows("jakarta"));
  }

  #[test]
  fn a_required_font_that_failed_rejects_though_another_render_cached_it() {
    let store = store();
    let listed = r#"{ "fonts": [{ "key": "jakarta", "options": { "name": "Jakarta" } }] }"#;
    let mut other = Job::new(&store, plan(listed), Vec::new());
    let mut job = Job::new(&store, plan(listed), Vec::new());
    let mut script = Script::new(Vec::new());

    script
      .step(&mut job, &store, Answer::default(), Vec::new())
      .unwrap();
    script
      .step(&mut other, &store, Answer::default(), Vec::new())
      .unwrap();
    script
      .step(
        &mut other,
        &store,
        answer(r#"{ "fonts": [{ "index": 0, "blob": 0 }] }"#),
        vec![font_bytes()],
      )
      .unwrap();

    assert!(matches!(
      script.step(
        &mut job,
        &store,
        answer(r#"{ "fonts": [{ "index": 0, "error": "404" }] }"#),
        Vec::new()
      ),
      Err(JobError::Load { .. })
    ));
    other.close(&store);
    job.close(&store);
  }

  #[test]
  fn a_transient_render_that_reuses_a_kept_font_leaves_it_kept() {
    let store = store();
    let kept = r#"{ "fonts": [{ "key": "jakarta", "options": { "name": "Jakarta" } }] }"#;
    let once =
      r#"{ "fonts": [{ "key": "jakarta", "transient": true, "options": { "name": "Jakarta" } }] }"#;
    let mut keeping = Job::new(&store, plan(kept), Vec::new());
    let mut passing = Job::new(&store, plan(once), Vec::new());
    let mut script = Script::new(Vec::new());
    let loaded = || answer(r#"{ "fonts": [{ "index": 0, "blob": 0 }] }"#);

    // Both ask before either registers, so the transient one reuses what the kept one loaded.
    script
      .step(&mut keeping, &store, Answer::default(), Vec::new())
      .unwrap();
    script
      .step(&mut passing, &store, Answer::default(), Vec::new())
      .unwrap();
    script
      .step(&mut keeping, &store, loaded(), vec![font_bytes()])
      .unwrap();
    script
      .step(&mut passing, &store, loaded(), vec![font_bytes()])
      .unwrap();
    keeping.close(&store);
    passing.close(&store);

    assert!(store.cached("jakarta", false, None).is_some());
  }

  #[test]
  fn a_transient_registration_that_reuses_a_kept_font_leaves_it_kept() {
    let store = store();
    let options = || serde_json::from_str::<FontOptions>(r#"{ "name": "Jakarta" }"#).unwrap();

    store
      .register(
        Font::new(font_bytes(), options()),
        Some("jakarta"),
        Retention::Evictable,
        None,
      )
      .unwrap();
    store
      .register(
        Font::new(font_bytes(), options()),
        Some("jakarta"),
        Retention::Transient,
        None,
      )
      .unwrap();
    store.settle(&["jakarta".to_owned()]);

    assert!(store.cached("jakarta", false, None).is_some());
  }

  #[test]
  fn fetches_images_and_files_once_and_warns_of_failures() {
    let store = store();
    let mut job = Job::new(
      &store,
      plan(
        r#"{ "fetch": true, "graphemeImages": [{ "grapheme": "😀", "src": "https://e/1.svg" }] }"#,
      ),
      Vec::new(),
    );
    let mut script = Script::new(vec![read(|needs| {
      needs.images = vec!["https://a/b.png".into(), "https://e/1.svg".into()];
      needs.font_files = vec!["https://f/x.woff2".into()];
    })]);

    assert_eq!(
      script
        .step(&mut job, &store, Answer::default(), Vec::new())
        .unwrap(),
      Step::Needs(needs(
        r#"{ "images": ["https://a/b.png", "https://e/1.svg"], "fontFiles": ["https://f/x.woff2"] }"#
      ))
    );
    assert_eq!(
      script
        .step(
          &mut job,
          &store,
          answer(
            r#"{
              "images": [{ "url": "https://a/b.png", "blob": 0 }, { "url": "https://e/1.svg", "error": "404" }],
              "fontFiles": [{ "url": "https://f/x.woff2", "error": "offline" }]
            }"#
          ),
          vec![b"png".to_vec()],
        )
        .unwrap(),
      Step::Ready
    );

    assert_eq!(job.inputs(&store).images.len(), 1);
    assert!(job.grapheme_images.is_empty());

    let codes: Vec<String> = job
      .warnings(Vec::new())
      .into_iter()
      .map(|warning| warning.message)
      .collect();

    assert_eq!(
      codes,
      [
        "Failed to load the font https://f/x.woff2: offline",
        "Failed to load the image https://e/1.svg: 404"
      ]
    );
    job.close(&store);
  }

  #[test]
  fn an_optional_font_that_fails_warns_and_a_required_one_fails_the_job() {
    let store = store();
    let listed =
      r#"{ "fonts": [{ "key": "broken", "optional": true, "options": { "name": "Broken" } }] }"#;
    let mut job = Job::new(&store, plan(listed), Vec::new());
    let mut script = Script::new(Vec::new());

    script
      .step(&mut job, &store, Answer::default(), Vec::new())
      .unwrap();
    assert_eq!(
      script
        .step(
          &mut job,
          &store,
          answer(r#"{ "fonts": [{ "index": 0, "blob": 0 }] }"#),
          vec![b"nope".to_vec()]
        )
        .unwrap(),
      Step::Ready
    );
    assert_eq!(job.warnings(Vec::new())[0].code, "font-load-failed");
    assert_eq!(job.inputs(&store).font_families, Some(Vec::new()));
    job.close(&store);

    let mut job = Job::new(
      &store,
      plan(r#"{ "fonts": [{ "key": "broken", "options": { "name": "Broken" } }] }"#),
      Vec::new(),
    );

    script
      .step(&mut job, &store, Answer::default(), Vec::new())
      .unwrap();
    assert!(matches!(
      script.step(
        &mut job,
        &store,
        answer(r#"{ "fonts": [{ "index": 0, "error": "404" }] }"#),
        Vec::new()
      ),
      Err(JobError::Load { .. })
    ));
    job.close(&store);
  }

  #[test]
  fn asks_load_fallbacks_once_and_fetches_the_images_it_returns() {
    let store = store();
    let mut job = Job::new(
      &store,
      plan(r#"{ "fetch": true, "fallbacks": true }"#),
      Vec::new(),
    );
    let mut script = Script::new(vec![
      read(|needs| {
        needs.fallbacks = vec![Fallback::Emoji {
          grapheme: "😀".into(),
        }]
      }),
      read(|needs| {
        needs.images = vec!["https://e/1.svg".into()];
        needs.fallbacks = vec![Fallback::Emoji {
          grapheme: "😀".into(),
        }];
      }),
      read(|needs| needs.images = vec!["https://e/1.svg".into()]),
    ]);

    assert!(matches!(
      script.step(&mut job, &store, Answer::default(), Vec::new()).unwrap(),
      Step::Needs(Needs { fallbacks, .. }) if fallbacks.len() == 1
    ));
    assert_eq!(
      script
        .step(
          &mut job,
          &store,
          answer(
            r#"{ "fallbacks": { "images": [{ "grapheme": "😀", "src": "https://e/1.svg" }] } }"#
          ),
          Vec::new()
        )
        .unwrap(),
      Step::Needs(needs(r#"{ "images": ["https://e/1.svg"] }"#))
    );
    assert_eq!(
      script
        .step(
          &mut job,
          &store,
          answer(r#"{ "images": [{ "url": "https://e/1.svg", "blob": 0 }] }"#),
          vec![b"<svg/>".to_vec()]
        )
        .unwrap(),
      Step::Ready
    );
    assert_eq!(job.grapheme_images[0].src, "https://e/1.svg");
    job.close(&store);
  }

  #[test]
  fn fallback_fonts_follow_the_named_families() {
    let store = store();
    let mut job = Job::new(
      &store,
      plan(r#"{ "fontFamilies": ["Inter"], "fallbacks": true }"#),
      Vec::new(),
    );
    let mut script = Script::new(vec![
      read(|needs| {
        needs.fallbacks = vec![Fallback::Text {
          grapheme: "ā".into(),
        }]
      }),
      RenderNeeds::default(),
    ]);

    script
      .step(&mut job, &store, Answer::default(), Vec::new())
      .unwrap();
    assert_eq!(
      script
        .step(
          &mut job,
          &store,
          answer(
            r#"{ "fallbacks": { "fonts": [{ "font": { "key": "jakarta", "options": { "name": "Jakarta" } }, "blob": 0 }] } }"#
          ),
          vec![font_bytes()],
        )
        .unwrap(),
      Step::Ready
    );
    assert_eq!(
      job.inputs(&store).font_families,
      Some(vec!["Inter".to_owned(), "Jakarta".to_owned()])
    );
    job.close(&store);
  }

  #[test]
  fn a_render_repeats_no_warning_a_read_gave() {
    let store = store();
    let mut job = Job::new(&store, plan(r#"{ "fetch": true }"#), Vec::new());
    let invalid = || Warning::InvalidCss {
      message: "bad".into(),
    };

    job
      .step(&store, Answer::default(), Vec::new(), &mut |_| -> Result<
        RenderNeeds,
        JobError,
      > {
        diagnostics::warn(invalid());
        diagnostics::warn(invalid());

        Ok(RenderNeeds::default())
      })
      .unwrap();

    assert_eq!(job.warnings(vec![invalid(), invalid(), invalid()]).len(), 3);
    job.close(&store);
  }

  #[test]
  fn closing_forgets_the_fonts_loaded_with_no_cache() {
    let store = store();
    let mut job = Job::new(
      &store,
      plan(r#"{ "fonts": [{ "key": "once", "transient": true, "options": { "name": "Once" } }] }"#),
      Vec::new(),
    );
    let mut script = Script::new(Vec::new());

    script
      .step(&mut job, &store, Answer::default(), Vec::new())
      .unwrap();
    script
      .step(
        &mut job,
        &store,
        answer(r#"{ "fonts": [{ "index": 0, "blob": 0 }] }"#),
        vec![font_bytes()],
      )
      .unwrap();
    job.close(&store);

    assert!(store.cached("once", false, None).is_none());
  }
}
