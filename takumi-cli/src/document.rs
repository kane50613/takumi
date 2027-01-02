//! An HTML document and everything it loads through the sandbox: style sheets, images, and
//! `@font-face` files.

use std::{
  collections::{BTreeSet, HashMap, HashSet},
  error::Error,
  path::PathBuf,
  sync::Arc,
};

use takumi::{
  parse_html,
  prelude::{
    FontSource, Fonts, FromHtmlOptions, ImageCacheMode, ImageSource, ImageSourceInput, Lang, Node,
    NodeKind, ParsedHtml, RenderOptions, StyleSheet, Viewport,
  },
};
use takumi_core::{
  Cache,
  diagnostics::Warnings,
  layout::{needs::RenderNeeds, tree::Boxes},
  resources::font::FontLoad,
};
use takumi_pdf::{PageOptions, PrintPrep};
use url::Url;

use crate::{
  input::{ExtraCss, read_html_file},
  product::{Images, Media},
  sandbox::{ResourceError, Sandbox},
  stylesheet::StyleSheetLoader,
};

/// The page header and footer, in that order. Either may be absent.
pub(crate) type Bands<T> = [Option<T>; 2];

/// A styled tree built during resource loading, ready for reuse by the renderer.
pub(crate) struct BuiltTree<T> {
  pub(crate) tree: T,
  pub(crate) warnings: Warnings,
  pub(crate) cache: Cache,
  #[cfg(test)]
  pub(crate) style_trees: usize,
}

/// A parsed document, its CSS loaded, and the URL its relative references resolve against.
pub(crate) struct Document {
  pub(crate) node: Node,
  pub(crate) stylesheet: Arc<StyleSheet>,
  pub(crate) base: Url,
  /// The text of its `<title>`.
  pub(crate) title: Option<String>,
  /// The `lang` of its `<html>`.
  pub(crate) lang: Option<Lang>,
  /// The `name` and `content` of its `<meta>` elements.
  pub(crate) meta: Vec<(String, String)>,
  /// Whether the parsed HTML contained any `<script>` element.
  pub(crate) has_scripts: bool,
}

impl Document {
  /// The document as every output takes it.
  pub(crate) fn render_options<'a>(
    &self,
    viewport: Viewport,
    fonts: &'a Fonts,
    images: Images,
  ) -> RenderOptions<'a> {
    RenderOptions::builder()
      .viewport(viewport)
      .fonts(fonts)
      .node(self.node.clone())
      .images(images)
      .stylesheet(Arc::clone(&self.stylesheet))
      .build()
  }

  /// Whether the document has `<script>` elements but neither text nor pictures in its body.
  pub(crate) fn is_script_only(&self) -> bool {
    self.has_scripts && !node_has_text_or_image(&self.node)
  }

  /// The non-empty `content` of each `<meta>` named `name`, in document order.
  pub(crate) fn meta(&self, name: &'static str) -> impl Iterator<Item = &str> {
    self
      .meta
      .iter()
      .filter(move |(named, _)| named.eq_ignore_ascii_case(name))
      .map(|(_, content)| content.trim())
      .filter(|content| !content.is_empty())
  }

  /// Page and bands share one cascade, in defaults, page, header, footer, `--css` order.
  pub(crate) fn load(
    html: &str,
    location: Url,
    default_css: Option<String>,
    bands: Bands<PathBuf>,
    extra_css: &[ExtraCss],
    loader: &mut StyleSheetLoader<'_>,
  ) -> Result<(Self, Bands<Self>), Box<dyn Error>> {
    let mut css: Vec<_> = default_css.into_iter().collect();
    let mut parse = |html: &str, location: Url, options| -> Result<_, Box<dyn Error>> {
      let mut parsed = parse_html(html, options)?;

      let base = parsed
        .base_href
        .as_deref()
        .and_then(|href| location.join(href).ok())
        .unwrap_or(location);

      for (css, style) in parsed.css.iter_mut().zip(&mut parsed.styles) {
        style.text = loader.rewrite(&style.text, &base)?;
        *css = style.css();
      }

      resolve_image_sources(&mut parsed.node, &base);

      let mut denied = None;

      css.extend(parsed.css_with_links(|link| {
        if denied.is_some() {
          return None;
        }

        let url = base.join(&link.href).ok()?;

        loader.load(&url).unwrap_or_else(|error| {
          denied = Some(error);
          None
        })
      }));

      if let Some(error) = denied {
        return Err(error.into());
      }

      Ok((parsed, base))
    };
    let page = parse(
      html,
      location,
      FromHtmlOptions::builder().document(true).build(),
    )?;

    let mut band = |path: PathBuf| {
      let (html, location) = read_html_file(&path)?;
      parse(
        &html,
        location,
        FromHtmlOptions::builder().fragment(true).build(),
      )
    };
    let [header, footer] = bands;
    let bands = [
      header.map(&mut band).transpose()?,
      footer.map(band).transpose()?,
    ];
    for sheet in extra_css {
      css.push(loader.rewrite(&sheet.rules, sheet.file.as_ref().unwrap_or(&page.1))?);
    }
    let stylesheet = Arc::new(StyleSheet::parse_owned_list_loosy(css));
    let lang = page.0.lang.as_deref().and_then(|tag| Lang::parse(tag).ok());
    let document = |(parsed, base): (ParsedHtml, Url)| Self {
      node: parsed.node,
      base,
      title: parsed.title,
      meta: parsed.meta,
      has_scripts: parsed.has_scripts,
      lang,
      stylesheet: Arc::clone(&stylesheet),
    };
    Ok((document(page), bands.map(|band| band.map(document))))
  }

  /// Loads the `@font-face` files the document reaches into `fonts`, then its images into
  /// `images`. Fonts come first, since each font loaded can change which other faces the text
  /// reaches.
  pub(crate) fn load_resources(
    &self,
    media: &Media,
    fonts: &mut Fonts,
    images: &mut ImageCache,
    sandbox: &Sandbox,
    warnings: &mut Vec<String>,
  ) -> Result<bool, Box<dyn Error>> {
    let mut loaded_fonts = false;
    let needed = self.resolve_fonts_batch(media, fonts, |fonts, batch| {
      let count = batch.len();
      let failed = self.fetch_font_batch(fonts, batch, sandbox, warnings)?;
      if failed.len() < count {
        loaded_fonts = true;
      }
      Ok(failed)
    })?;

    self.fetch_images(needed, images, sandbox, warnings)?;
    Ok(loaded_fonts)
  }

  /// Builds the screen box tree and loads any `@font-face` files and images it reaches.
  pub(crate) fn load_screen_resources(
    &self,
    viewport: Viewport,
    fonts: &mut Fonts,
    images: &mut ImageCache,
    sandbox: &Sandbox,
    warnings: &mut Vec<String>,
  ) -> Result<BuiltTree<Boxes>, Box<dyn Error>> {
    self.load_tree_resources(
      fonts,
      images,
      sandbox,
      warnings,
      |watched, image_snapshot| {
        let options = self.render_options(viewport, watched, image_snapshot);
        let tree_warnings = options.warnings.clone();
        let cache = options.cache.clone();
        let boxes = options.into_unculled_render_tree();
        let needs = boxes.needs();
        (boxes, needs, tree_warnings, cache)
      },
    )
  }

  /// Builds the print box tree and loads any `@font-face` files and images it reaches.
  pub(crate) fn load_print_resources(
    &self,
    fonts: &mut Fonts,
    images: &mut ImageCache,
    sandbox: &Sandbox,
    warnings: &mut Vec<String>,
  ) -> Result<BuiltTree<PrintPrep>, Box<dyn Error>> {
    self.load_tree_resources(
      fonts,
      images,
      sandbox,
      warnings,
      |watched, image_snapshot| {
        let mut options = self.render_options(Viewport::default(), watched, image_snapshot);
        options.lang = self.lang;
        let tree_warnings = options.warnings.clone();
        let cache = options.cache.clone();
        let (prep, needs) = PrintPrep::discover(options, PageOptions::A4);
        (prep, needs, tree_warnings, cache)
      },
    )
  }

  /// Builds a styled tree and loads any `@font-face` files and images it reaches.
  ///
  /// Reuses the first tree when nothing needs loading, or rebuilds once after loading missing
  /// fonts and images (looping only when a newly loaded font or SVG discovers further assets).
  pub(crate) fn load_tree_resources<T>(
    &self,
    fonts: &mut Fonts,
    images: &mut ImageCache,
    sandbox: &Sandbox,
    warnings: &mut Vec<String>,
    mut build: impl FnMut(&Fonts, Images) -> (T, RenderNeeds, Warnings, Cache),
  ) -> Result<BuiltTree<T>, Box<dyn Error>> {
    let lookup = FontLoad::default();
    let mut tried_images = HashSet::new();
    #[cfg(test)]
    let mut style_trees = 0usize;

    loop {
      let watched = lookup.watch(fonts);
      let (tree, needs, tree_warnings, cache) = build(&watched, images.snapshot());
      #[cfg(test)]
      {
        style_trees += 1;
      }
      let new_images: Vec<String> = needs
        .images
        .into_iter()
        .filter(|written| tried_images.insert(written.clone()))
        .collect();
      let pending_fonts = !needs.font_files.is_empty();

      if !pending_fonts && new_images.is_empty() {
        crate::logger::print(&tree_warnings);
        return Ok(BuiltTree {
          tree,
          warnings: tree_warnings,
          cache,
          #[cfg(test)]
          style_trees,
        });
      }

      let mut changed = false;

      if pending_fonts {
        let mut pending: Vec<String> = needs.font_files.into_iter().collect();
        let mut failed = Vec::new();
        while !pending.is_empty() {
          let first = failed.len();
          failed.extend(self.fetch_font_batch(fonts, pending, sandbox, warnings)?);
          pending = lookup.next(fonts, &failed[first..]).collect();
        }
        *fonts = fonts.with_failed_font_files(&failed);
        changed = true;
      }

      if !new_images.is_empty() {
        let before = images.len();
        self.fetch_images(new_images, images, sandbox, warnings)?;
        if images.len() != before {
          changed = true;
        }
      }

      if !changed {
        crate::logger::print(&tree_warnings);
        return Ok(BuiltTree {
          tree,
          warnings: tree_warnings,
          cache,
          #[cfg(test)]
          style_trees,
        });
      }
    }
  }

  fn fetch_font_batch(
    &self,
    fonts: &mut Fonts,
    batch: Vec<String>,
    sandbox: &Sandbox,
    warnings: &mut Vec<String>,
  ) -> Result<Vec<String>, Box<dyn Error>> {
    let resolved: Vec<(String, Option<Url>)> = batch
      .into_iter()
      .map(|written| {
        let url = self.base.join(&written).ok();
        (written, url)
      })
      .collect();
    let urls: Vec<Url> = resolved.iter().filter_map(|(_, u)| u.clone()).collect();
    let fetched = sandbox.read_many(&urls);
    let mut fetched_iter = fetched.into_iter();
    let mut failed = Vec::new();

    for (written, url) in resolved {
      let Some(_) = url else {
        failed.push(written);
        continue;
      };
      let Some(result) = fetched_iter.next() else {
        failed.push(written);
        continue;
      };
      let Some(bytes) = unwrap_or_warn(result, warnings)? else {
        failed.push(written);
        continue;
      };
      if let Err(error) = fonts.load_font_file(written.as_str(), FontSource::from(bytes)) {
        warnings.push(format!("{written} could not be decoded: {error}"));
        failed.push(written);
        continue;
      }
      log::debug!(target: "takumi::font", "loaded {written}");
    }

    Ok(failed)
  }

  fn fetch_images(
    &self,
    needed: impl IntoIterator<Item = String>,
    images: &mut ImageCache,
    sandbox: &Sandbox,
    warnings: &mut Vec<String>,
  ) -> Result<(), Box<dyn Error>> {
    let mut to_add: Vec<(String, Url)> = Vec::new();
    let mut to_fetch: Vec<Url> = Vec::new();
    let mut queued: HashMap<Url, usize> = HashMap::new();

    for written in needed {
      let Ok(url) = self.base.join(&written) else {
        continue;
      };
      if !images.has_decoded(&url) && !queued.contains_key(&url) {
        queued.insert(url.clone(), to_fetch.len());
        to_fetch.push(url.clone());
      }
      to_add.push((written, url));
    }

    let fetched = sandbox.read_many(&to_fetch);
    let mut fetched_by_url: HashMap<Url, Option<Vec<u8>>> = HashMap::with_capacity(to_fetch.len());

    for (url, result) in to_fetch.into_iter().zip(fetched) {
      let bytes = unwrap_or_warn(result, warnings)?;
      fetched_by_url.insert(url, bytes);
    }

    for (written, url) in to_add {
      let bytes = fetched_by_url.get(&url).and_then(|entry| entry.as_deref());
      images.add_fetched(written, url, bytes, warnings);
    }

    Ok(())
  }

  fn resolve_fonts_batch(
    &self,
    media: &Media,
    fonts: &mut Fonts,
    mut load_batch: impl FnMut(&mut Fonts, Vec<String>) -> Result<Vec<String>, Box<dyn Error>>,
  ) -> Result<BTreeSet<String>, Box<dyn Error>> {
    let lookup = FontLoad::default();
    loop {
      let needs = media.needs(self, &lookup.watch(fonts));

      if needs.font_files.is_empty() {
        return Ok(needs.images);
      }
      let mut pending: Vec<String> = needs.font_files.into_iter().collect();
      let mut failed = Vec::new();
      while !pending.is_empty() {
        let first = failed.len();
        failed.extend(load_batch(fonts, pending)?);
        pending = lookup.next(fonts, &failed[first..]).collect();
      }
      *fonts = fonts.with_failed_font_files(&failed);
    }
  }

  /// Prints each image and font the document reaches, fallback `@font-face` sources included,
  /// with whether the sandbox lets it load, tab-separated.
  pub(crate) fn list_resources(
    &self,
    media: &Media,
    fonts: &Fonts,
    sandbox: &Sandbox,
    listing: &mut Vec<String>,
  ) -> Result<(), Box<dyn Error>> {
    let mut fonts = fonts.clone();
    let images = media.needs(self, &fonts).images;

    for written in &images {
      listing.push(self.listing_line("image", written, sandbox));
    }

    self.resolve_fonts_batch(media, &mut fonts, |_, batch| {
      for written in &batch {
        listing.push(self.listing_line("font", written, sandbox));
      }
      Ok(batch)
    })?;
    Ok(())
  }

  /// The listing line of the resource written as `written`.
  fn listing_line(&self, kind: &str, written: &str, sandbox: &Sandbox) -> String {
    match self.base.join(written) {
      Ok(url) => match sandbox.check(&url) {
        Ok(()) => format!("{kind}\tallowed\t{url}"),
        Err(error) => format!("{kind}\t{}\t{url}\t{error}", error.listing_status()),
      },
      Err(_) => format!("{kind}\tinvalid\t{written}"),
    }
  }
}

fn node_has_text_or_image(node: &Node) -> bool {
  match &node.kind {
    NodeKind::Text(text) => !text.text.trim().is_empty(),
    NodeKind::Image(_) => true,
    NodeKind::Container { children } => children.iter().any(node_has_text_or_image),
    _ => false,
  }
}

/// Resolves each image `src` under `node` against `base`, so the render tells apart two documents
/// that write the same `src` for different files, as a page and its header can.
fn resolve_image_sources(node: &mut Node, base: &Url) {
  match &mut node.kind {
    NodeKind::Container { children } => {
      for child in children {
        resolve_image_sources(child, base);
      }
    }
    // An empty `src` names no image, and against the base it would name the document. A `data:` URL
    // is already absolute, and can be far too long to parse again.
    NodeKind::Image(image) => {
      if let ImageSourceInput::Url(src) = &mut image.src
        && !src.is_empty()
        && !src.starts_with("data:")
        && let Ok(url) = base.join(src)
      {
        *src = Arc::from(url.as_str());
      }
    }
    _ => {}
  }
}

/// Unwraps a resource read, pushing a warning for skippable errors and propagating errors that
/// [fail the render](ResourceError::fails_render).
fn unwrap_or_warn(
  result: Result<Vec<u8>, ResourceError>,
  warnings: &mut Vec<String>,
) -> Result<Option<Vec<u8>>, ResourceError> {
  match result {
    Ok(bytes) => Ok(Some(bytes)),
    Err(error) if error.fails_render() => Err(error),
    Err(error) => {
      warnings.push(error.to_string());
      Ok(None)
    }
  }
}

/// The images of every document in one render, each file read and decoded once.
#[derive(Default)]
pub(crate) struct ImageCache {
  keys: HashMap<Arc<str>, Arc<Url>>,
  decoded: HashMap<Arc<Url>, ImageSource>,
}

impl ImageCache {
  fn has_decoded(&self, url: &Url) -> bool {
    self.decoded.contains_key(url)
  }

  /// Adds an already-fetched image that a document writes as `written` and resolves to `url`.
  fn add_fetched(
    &mut self,
    written: String,
    url: Url,
    bytes: Option<&[u8]>,
    warnings: &mut Vec<String>,
  ) {
    if let Some(kept) = self.keys.get(written.as_str()) {
      if **kept != url {
        warnings.push(format!("`{written}` names {kept} in one document and {url} in another, so both draw {kept}. Give the files different names."));
      }
      return;
    }
    let url = match self.decoded.get_key_value(&url) {
      Some((url, _)) => Arc::clone(url),
      None => {
        let Some(bytes) = bytes else {
          return;
        };
        // Kept encoded, so a bitmap decodes at the size it is drawn.
        let image = match Cache::shared().decode_image(bytes, ImageCacheMode::Auto) {
          Ok(image) => image,
          Err(error) => {
            warnings.push(format!("{url} could not be decoded: {error}"));
            return;
          }
        };
        let url = Arc::new(url);

        self.decoded.insert(Arc::clone(&url), image);
        url
      }
    };
    log::debug!(target: "takumi::image", "loaded {url}");
    self.keys.insert(Arc::from(written), url);
  }

  pub(crate) fn len(&self) -> usize {
    self.keys.len()
  }

  fn snapshot(&self) -> Images {
    self
      .keys
      .iter()
      .map(|(key, url)| (Arc::clone(key), self.decoded[url].clone()))
      .collect()
  }

  /// The images, keyed as the documents write them.
  pub(crate) fn into_images(self) -> Images {
    self
      .keys
      .into_iter()
      .map(|(key, url)| (key, self.decoded[&url].clone()))
      .collect()
  }
}
