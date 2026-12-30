//! An HTML document and everything it loads through the sandbox: style sheets, images, and
//! `@font-face` files.

use std::{
  collections::{BTreeSet, HashMap},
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
use takumi_core::{Cache, resources::font::FontLoad};
use url::Url;

use crate::{
  input::read_html_file,
  product::{Images, Media},
  sandbox::{ResourceError, Sandbox},
  stylesheet::StyleSheetLoader,
};

/// The page header and footer, in that order. Either may be absent.
pub(crate) type Bands<T> = [Option<T>; 2];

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

  /// The non-empty `content` of each `<meta>` named `name`, in document order.
  pub(crate) fn meta(&self, name: &'static str) -> impl Iterator<Item = &str> {
    self
      .meta
      .iter()
      .filter(move |(named, _)| named.eq_ignore_ascii_case(name))
      .map(|(_, content)| content.trim())
      .filter(|content| !content.is_empty())
  }

  /// Page and bands share one cascade, in command-line, page, header, footer order.
  pub(crate) fn load(
    html: &str,
    location: Url,
    default_css: Option<String>,
    bands: Bands<PathBuf>,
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
    let stylesheet = Arc::new(StyleSheet::parse_owned_list_loosy(css));
    let lang = page.0.lang.as_deref().and_then(|tag| Lang::parse(tag).ok());
    let document = |(parsed, base): (ParsedHtml, Url)| Self {
      node: parsed.node,
      base,
      title: parsed.title,
      meta: parsed.meta,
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
    sandbox: &mut Sandbox,
    warnings: &mut Vec<String>,
  ) -> Result<(), Box<dyn Error>> {
    let needed = self.resolve_fonts(media, fonts, |fonts, written| {
      let Some(bytes) = self.read(written, sandbox, warnings)? else {
        return Ok(false);
      };
      if let Err(error) = fonts.load_font_file(written, FontSource::from(bytes)) {
        warnings.push(format!("{written} could not be decoded: {error}"));
        return Ok(false);
      }
      log::debug!(target: "takumi::font", "loaded {written}");
      Ok(true)
    })?;

    for written in needed {
      let Ok(url) = self.base.join(&written) else {
        continue;
      };

      images.add(written, url, sandbox, warnings)?;
    }

    Ok(())
  }

  fn resolve_fonts(
    &self,
    media: &Media,
    fonts: &mut Fonts,
    mut load: impl FnMut(&mut Fonts, &str) -> Result<bool, Box<dyn Error>>,
  ) -> Result<BTreeSet<String>, Box<dyn Error>> {
    let lookup = FontLoad::default();
    loop {
      let needs = media.needs(self, &lookup.watch(fonts));

      if needs.font_files.is_empty() {
        return Ok(needs.images);
      }
      let mut pending = needs.font_files;
      let mut failed = Vec::new();
      while !pending.is_empty() {
        let first = failed.len();
        for written in pending {
          if !load(fonts, &written)? {
            failed.push(written);
          }
        }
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
    sandbox: &mut Sandbox,
    listing: &mut Vec<String>,
  ) -> Result<(), Box<dyn Error>> {
    let mut fonts = fonts.clone();
    let images = media.needs(self, &fonts).images;

    for written in &images {
      listing.push(self.listing_line("image", written, sandbox));
    }

    self.resolve_fonts(media, &mut fonts, |_, written| {
      listing.push(self.listing_line("font", written, sandbox));
      Ok(false)
    })?;
    Ok(())
  }

  /// The listing line of the resource written as `written`.
  fn listing_line(&self, kind: &str, written: &str, sandbox: &mut Sandbox) -> String {
    match self.base.join(written) {
      Ok(url) => match sandbox.check(&url) {
        Ok(()) => format!("{kind}\tallowed\t{url}"),
        Err(error) => format!("{kind}\t{}\t{url}\t{error}", error.listing_status()),
      },
      Err(_) => format!("{kind}\tinvalid\t{written}"),
    }
  }

  /// The bytes of the resource written as `written`, none when a browser would skip it.
  fn read(
    &self,
    written: &str,
    sandbox: &mut Sandbox,
    warnings: &mut Vec<String>,
  ) -> Result<Option<Vec<u8>>, ResourceError> {
    let Ok(url) = self.base.join(written) else {
      return Ok(None);
    };

    read_or_skip(&url, sandbox, warnings)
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

/// The bytes at `url`, none when a browser would skip it. Only a read that
/// [fails the render](ResourceError::fails_render) is an error.
fn read_or_skip(
  url: &Url,
  sandbox: &mut Sandbox,
  warnings: &mut Vec<String>,
) -> Result<Option<Vec<u8>>, ResourceError> {
  match sandbox.read(url) {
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
  /// Adds the image a document writes as `written` and resolves to `url`.
  fn add(
    &mut self,
    written: String,
    url: Url,
    sandbox: &mut Sandbox,
    warnings: &mut Vec<String>,
  ) -> Result<(), ResourceError> {
    if let Some(kept) = self.keys.get(written.as_str()) {
      if **kept != url {
        warnings.push(format!("`{written}` names {kept} in one document and {url} in another, so both draw {kept}. Give the files different names."));
      }
      return Ok(());
    }
    let url = match self.decoded.get_key_value(&url) {
      Some((url, _)) => Arc::clone(url),
      None => {
        let Some(bytes) = read_or_skip(&url, sandbox, warnings)? else {
          return Ok(());
        };
        // Kept encoded, so a bitmap decodes at the size it is drawn.
        let image = match Cache::shared().decode_image(&bytes, ImageCacheMode::Auto) {
          Ok(image) => image,
          Err(error) => {
            warnings.push(format!("{url} could not be decoded: {error}"));
            return Ok(());
          }
        };
        let url = Arc::new(url);

        self.decoded.insert(Arc::clone(&url), image);
        url
      }
    };
    log::debug!(target: "takumi::image", "loaded {url}");
    self.keys.insert(Arc::from(written), url);
    Ok(())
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
