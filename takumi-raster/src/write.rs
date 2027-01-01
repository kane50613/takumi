#[cfg(feature = "rayon")]
use std::collections::VecDeque;
use std::{
  borrow::{Borrow, Cow},
  io::{self, Write},
  iter::once,
  ops::Range,
  slice::ChunksExact,
  sync::Arc,
};

use takumi_core::diagnostics::Warnings;
use takumi_core::resources::{
  image_buffer::rgba_len,
  png_encoder::{Pixels, PngEncoding, PngWriter},
};
use typed_builder::TypedBuilder;

#[cfg(feature = "rayon")]
use crate::render::HeldSample;
#[cfg(not(feature = "rayon"))]
use crate::render::sequential_frames;
/// Encode a sequence of RGBA frames into an animated WebP and write to `destination`.
pub use crate::webp::write_animated_webp;
use crate::{
  Result,
  error::Error,
  gif::write_gif,
  jpeg::write_jpeg,
  palette::Palette,
  render::{SequentialScene, Timeline},
  webp::{self, encode_animated_webp},
};

/// Lossy-encoding quality, clamped to the `0..=100` range (higher means better
/// quality and larger output).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quality(u8);

impl Quality {
  /// Creates a quality value, clamping out-of-range input into `0..=100`.
  pub const fn new(value: u8) -> Self {
    Self(if value > 100 { 100 } else { value })
  }

  /// The raw quality value in `0..=100`.
  pub const fn get(self) -> u8 {
    self.0
  }
}

impl Default for Quality {
  /// `75`, a balanced default for lossy formats.
  fn default() -> Self {
    Self(75)
  }
}

/// Output format for rendered images. Format-specific encoding parameters live on
/// the variant that supports them, so e.g. a quality value cannot be supplied for
/// the lossless [`Png`](OutputFormat::Png) format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum OutputFormat {
  /// PNG: lossless, widely supported, and the fastest format to encode.
  Png,

  /// JPEG: lossy, does not support transparency.
  Jpeg {
    /// Encoding quality.
    quality: Quality,
  },

  /// Lossy WebP (VP8).
  WebP {
    /// Encoding quality.
    quality: Quality,
  },

  /// Lossless WebP (VP8L). Available on every target.
  WebPLossless,

  /// ICO: favicons and application icons.
  Ico,
}

impl OutputFormat {
  /// Returns the MIME type for the image output format.
  pub fn content_type(&self) -> &'static str {
    match self {
      OutputFormat::WebP { .. } | OutputFormat::WebPLossless => "image/webp",
      OutputFormat::Png => "image/png",
      OutputFormat::Jpeg { .. } => "image/jpeg",
      OutputFormat::Ico => "image/x-icon",
    }
  }
}

/// A rendered RGBA raster image: the output of [`render`](crate::render).
///
/// Encode it with [`write_image`], or reach the raw bytes via [`as_raw`](Bitmap::as_raw) /
/// [`into_raw`](Bitmap::into_raw).
#[derive(Debug, Clone)]
pub struct Bitmap {
  width: u32,
  height: u32,
  data: Arc<Vec<u8>>,
}

impl Bitmap {
  /// Width in pixels.
  pub fn width(&self) -> u32 {
    self.width
  }

  /// Height in pixels.
  pub fn height(&self) -> u32 {
    self.height
  }

  /// Borrows the raw RGBA bytes, row-major, 4 bytes per pixel.
  pub fn as_raw(&self) -> &[u8] {
    &self.data
  }

  /// Consumes the bitmap into its raw RGBA byte buffer.
  pub fn into_raw(self) -> Vec<u8> {
    Arc::unwrap_or_clone(self.data)
  }

  /// Builds a bitmap from raw RGBA bytes, row-major, 4 bytes per pixel. Returns
  /// `None` when `data.len()` is not `width * height * 4`.
  pub fn from_raw(width: u32, height: u32, data: Vec<u8>) -> Option<Self> {
    (data.len() == rgba_len(width, height)?).then(|| Self {
      width,
      height,
      data: Arc::new(data),
    })
  }

  /// A transparent black bitmap.
  #[cfg(test)]
  pub(crate) fn new(width: u32, height: u32) -> Self {
    Self::from_pixel(width, height, [0; 4])
  }

  /// A bitmap filled with `pixel`.
  #[cfg(test)]
  pub(crate) fn from_pixel(width: u32, height: u32, pixel: [u8; 4]) -> Self {
    let len = rgba_len(width, height).expect("the bitmap fits in memory");

    Self {
      width,
      height,
      data: Arc::new(pixel.repeat(len / 4)),
    }
  }

  /// A bitmap whose pixel at `(x, y)` is `pixel(x, y)`.
  #[cfg(test)]
  pub(crate) fn from_fn(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Self {
    let data = (0..height)
      .flat_map(|y| (0..width).map(move |x| (x, y)))
      .flat_map(|(x, y)| pixel(x, y))
      .collect();

    Self {
      width,
      height,
      data: Arc::new(data),
    }
  }

  pub(crate) fn dimensions(&self) -> (u32, u32) {
    (self.width, self.height)
  }

  /// Bytes in one row.
  pub(crate) fn stride(&self) -> usize {
    self.width as usize * 4
  }

  /// The rows of RGBA bytes, top to bottom.
  pub(crate) fn rows(&self) -> ChunksExact<'_, u8> {
    // A zero-width bitmap holds no bytes, so any nonzero chunk size yields no rows.
    self.data.chunks_exact(self.stride().max(4))
  }

  /// The pixels, row-major.
  pub(crate) fn pixels(&self) -> &[[u8; 4]] {
    self.data.as_chunks().0
  }

  pub(crate) fn is_opaque(&self) -> bool {
    // Checking four u64 pairs (eight pixels) per step stays fast even under -Oz.
    const ALPHA_PAIR: u64 = 0xFF00_0000_FF00_0000;
    let (pairs, tail) = self.as_raw().as_chunks::<8>();
    let (groups, rest) = pairs.as_chunks::<4>();

    for &[a, b, c, d] in groups {
      let all = u64::from_le_bytes(a)
        & u64::from_le_bytes(b)
        & u64::from_le_bytes(c)
        & u64::from_le_bytes(d);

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

  pub(crate) fn pixels_mut(&mut self) -> &mut [[u8; 4]] {
    Arc::make_mut(&mut self.data).as_chunks_mut::<4>().0
  }

  /// The pixels with their coordinates, row-major.
  #[cfg(test)]
  pub(crate) fn enumerate_pixels(&self) -> impl Iterator<Item = (u32, u32, &[u8; 4])> {
    let width = self.width.max(1);

    self
      .pixels()
      .iter()
      .enumerate()
      .map(move |(index, pixel)| (index as u32 % width, index as u32 / width, pixel))
  }

  #[cfg(test)]
  pub(crate) fn get_pixel(&self, x: u32, y: u32) -> &[u8; 4] {
    let index = self.index(x, y);

    &self.data.as_chunks().0[index]
  }

  #[cfg(test)]
  pub(crate) fn put_pixel(&mut self, x: u32, y: u32, pixel: [u8; 4]) {
    let index = self.index(x, y);

    self.pixels_mut()[index] = pixel;
  }

  /// The `width` by `height` region whose top-left pixel is `(x, y)`, or none when it is empty or
  /// does not fit.
  pub fn crop(&self, x: u32, y: u32, width: u32, height: u32) -> Option<Self> {
    let fits = |start: u32, length: u32, limit: u32| {
      start.checked_add(length).is_some_and(|end| end <= limit)
    };

    (width > 0 && height > 0 && fits(x, width, self.width) && fits(y, height, self.height))
      .then(|| self.crop_inside(x, y, width, height))
  }

  /// [`Self::crop`] of a region known to fit.
  pub(crate) fn crop_inside(&self, x: u32, y: u32, width: u32, height: u32) -> Self {
    let mut data = Vec::with_capacity(width as usize * height as usize * 4);

    for row in y..y + height {
      let start = self.index(x, row) * 4;

      data.extend_from_slice(&self.data[start..start + width as usize * 4]);
    }

    Self {
      width,
      height,
      data: Arc::new(data),
    }
  }

  /// Whether both have the same size and pixels, which a frame shown again shares.
  pub(crate) fn is_same(&self, other: &Self) -> bool {
    self.dimensions() == other.dimensions()
      && (Arc::ptr_eq(&self.data, &other.data) || self.data == other.data)
  }

  fn index(&self, x: u32, y: u32) -> usize {
    debug_assert!(x < self.width && y < self.height);

    y as usize * self.width as usize + x as usize
  }
}

/// Represents a single frame of an animated image.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct AnimationFrame {
  /// The image data for the frame.
  pub image: Bitmap,
  /// How long to show the image, in milliseconds.
  pub duration_ms: u32,
}

impl AnimationFrame {
  /// Creates a new animation frame.
  pub fn new(image: Bitmap, duration_ms: u32) -> Self {
    Self { image, duration_ms }
  }
}

/// Encoding options for animated WebP output.
#[derive(Debug, Clone, Copy, TypedBuilder)]
#[builder(field_defaults(default))]
#[non_exhaustive]
pub struct AnimatedWebpOptions {
  /// Whether frames should be alpha-blended with previous content.
  #[builder(default = true)]
  pub blend: bool,
  /// Whether frame disposal clears to background before the next frame.
  #[builder(default = false)]
  pub dispose: bool,
  /// Number of times to loop; `None` means infinite loop.
  pub loop_count: Option<u16>,
  /// Encode losslessly. When `true`, `quality` is ignored. Otherwise frames may still use
  /// lossless coding for vertical ramps or to preserve unchanged translucent pixels.
  pub lossless: bool,
  /// Quality in range `0..=100` for lossy encoding; ignored when `lossless`.
  #[builder(default = 75)]
  pub quality: u8,
  /// Reserved for compatibility. The WebP writer uses the same effort at every speed.
  pub speed: Option<u8>,
}

impl Default for AnimatedWebpOptions {
  fn default() -> Self {
    Self::builder().lossless(true).build()
  }
}

/// Encoding options for animated PNG output.
#[derive(Debug, Clone, Copy, Default, TypedBuilder)]
#[builder(field_defaults(default))]
#[non_exhaustive]
pub struct AnimatedPngOptions {
  /// Number of times to loop; `None` means infinite loop.
  pub loop_count: Option<u16>,
}

/// Encoding options for animated GIF output.
#[derive(Debug, Clone, Copy, Default, TypedBuilder)]
#[builder(field_defaults(default))]
#[non_exhaustive]
pub struct AnimatedGifOptions {
  /// Number of times to loop; `None` means infinite loop.
  pub loop_count: Option<u16>,
}

/// Times frames in GIF89a's Delay Time (section 23, hundredths of a second), so each one ends as
/// near its own time as that allows and the rounding never adds up.
#[derive(Default)]
struct GifClock {
  /// When the last frame ends, in milliseconds.
  wanted_ms: u64,
  /// When its delays make it end, in hundredths of a second.
  shown: u64,
}

impl GifClock {
  fn delay(&mut self, duration_ms: u32) -> u16 {
    if duration_ms == 0 {
      return 0;
    }

    let shortest = if duration_ms > u32::from(BROWSER_RAISED_GIF_DELAY) * 10 {
      BROWSER_RAISED_GIF_DELAY + 1
    } else {
      1
    };

    self.wanted_ms += u64::from(duration_ms);

    let due = ((self.wanted_ms + 5) / 10).saturating_sub(self.shown);
    let delay = due.max(u64::from(shortest));

    self.shown += delay;
    // The time a raised delay adds is not taken from the frames after it.
    if delay > due {
      self.wanted_ms = self.shown * 10;
    }
    // A frame longer than the format holds is cut short, and the frames after it keep their length.
    u16::try_from(delay).unwrap_or(u16::MAX)
  }
}

/// Clamps a frame duration to the 16-bit APNG delay numerator, in milliseconds.
fn duration_ms_to_apng_delay(duration_ms: u32) -> u16 {
  duration_ms.min(u16::MAX as u32) as u16
}

/// Where the encoders write, a caller's `Write` behind one function. They are not generic over it,
/// and a `dyn Write` would bring every method of the trait into the WebAssembly file.
pub(crate) struct Sink<'a>(pub(crate) &'a mut dyn FnMut(&[u8]) -> io::Result<()>);

impl Write for Sink<'_> {
  fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
    (self.0)(bytes)?;
    Ok(bytes.len())
  }

  fn flush(&mut self) -> io::Result<()> {
    Ok(())
  }
}

impl Sink<'_> {
  pub(crate) fn write_to<W: Write, R>(dest: &mut W, f: impl FnOnce(&mut Sink<'_>) -> R) -> R {
    f(&mut Sink(&mut |bytes| dest.write_all(bytes)))
  }
}

/// Writes a single rendered image to `destination` using `format`.
pub fn write_image<T: Write>(
  image: &Bitmap,
  destination: &mut T,
  format: OutputFormat,
) -> Result<()> {
  Sink::write_to(destination, |sink| encode_image(image, sink, format))
}

/// Neither generic nor inlined, so that the encoders are compiled here and not with the settings of
/// the calling crate, which may be optimized for size.
#[inline(never)]
fn encode_image(image: &Bitmap, destination: &mut Sink<'_>, format: OutputFormat) -> Result<()> {
  match format {
    OutputFormat::Jpeg { quality } => {
      write_jpeg(
        image.as_raw(),
        (
          u16::try_from(image.width()).map_err(Error::encode)?,
          u16::try_from(image.height()).map_err(Error::encode)?,
        ),
        quality.get(),
        destination,
      )?;
    }
    OutputFormat::Png => {
      let palette = Palette::of(image);
      let pixels = match &palette {
        Some(palette) => Pixels::indexed(&palette.indices, image.width() as usize),
        None if !image.is_opaque() => Pixels::rgba(image.as_raw(), image.width() as usize),
        None => Pixels::rgb(image.as_raw(), image.width() as usize),
      }
      .ok_or_else(empty_image)?;

      let mut writer = PngWriter::new(pixels).map_err(Error::encode)?;

      if let Some(palette) = &palette {
        writer.palette(&palette.rgb(), palette.alphas().as_deref());
      }

      let image_data = png_image_data(PngEncoding::for_pixels(pixels), pixels);

      writer.image_data(&image_data, None);
      destination.write_all(&writer.finish())?;
    }
    OutputFormat::WebP { quality } => {
      destination.write_all(&webp::encode(image, Some(quality))?)?
    }
    OutputFormat::WebPLossless => destination.write_all(&webp::encode(image, None)?)?,
    OutputFormat::Ico => write_ico(image, destination)?,
  }

  Ok(())
}

/// The PNG image data of `pixels`. It is not generic, so the scanline filters that inline into it
/// are built with this crate, for speed, and not with the one that names the writer.
#[inline(never)]
fn png_image_data(encoding: PngEncoding, pixels: Pixels<'_>) -> Vec<u8> {
  encoding.encode(pixels)
}

/// The error for an image with no pixels to write.
fn empty_image() -> Error {
  Error::encode(io::Error::new(
    io::ErrorKind::InvalidInput,
    "the image has no pixels",
  ))
}

/// Writes `image` as an ICO holding one PNG-compressed icon, as the ICO format allows from
/// Windows Vista on. <https://learn.microsoft.com/en-us/previous-versions/ms997538(v=msdn.10)>
#[cfg_attr(target_arch = "wasm32", optimize(size))]
fn write_ico(image: &Bitmap, destination: &mut Sink<'_>) -> Result<()> {
  let side = |length: u32| match length {
    1..=255 => Ok(length as u8),
    256 => Ok(0),
    _ => Err(Error::encode(io::Error::new(
      io::ErrorKind::InvalidInput,
      format!("ICO images are 1 to 256 pixels on a side, not {length}"),
    ))),
  };
  let (width, height) = (side(image.width())?, side(image.height())?);
  let mut png = Vec::new();

  write_image(image, &mut png, OutputFormat::Png)?;

  let size = u32::try_from(png.len()).map_err(Error::encode)?;
  // ICONDIR (reserved, type 1 for icons, one image), then its ICONDIRENTRY: size, no palette,
  // 32 bits per pixel, and the PNG's length and offset past these 22 bytes.
  let header = [
    &[0, 0, 1, 0, 1, 0, width, height, 0, 0, 0, 0, 32, 0][..],
    &size.to_le_bytes(),
    &22_u32.to_le_bytes(),
  ]
  .concat();

  destination.write_all(&header)?;
  destination.write_all(&png)?;

  Ok(())
}

/// Encode a sequence of RGBA frames into an animated GIF and write to `destination`.
pub fn write_animated_gif<W: Write>(
  frames: Cow<'_, [AnimationFrame]>,
  destination: &mut W,
  options: AnimatedGifOptions,
) -> Result<()> {
  ensure_uniform_frame_dimensions(&frames)?;
  Sink::write_to(destination, |sink| {
    encode_animated_gif(frames.iter().map(Ok), sink, options)
  })
}

/// Rejects mismatched frame dimensions up front, so a slice-based encoder writes
/// nothing before failing. The streaming encoders check each frame as it arrives.
fn ensure_uniform_frame_dimensions(frames: &[AnimationFrame]) -> Result<()> {
  if frames
    .windows(2)
    .any(|w| w[0].image.dimensions() != w[1].image.dimensions())
  {
    return Err(Error::MixedAnimationFrameDimensions);
  }
  Ok(())
}

/// Streams frames into an animated GIF, holding only a batch of them and the ones on either side.
#[cfg_attr(target_arch = "wasm32", optimize(size))]
fn encode_animated_gif<F, I>(
  mut frames: I,
  destination: &mut Sink<'_>,
  options: AnimatedGifOptions,
) -> Result<()>
where
  F: Borrow<AnimationFrame> + Sync,
  I: Iterator<Item = Result<F>>,
{
  let Some(first) = frames.next().transpose()? else {
    return Err(Error::EmptyAnimationFrames);
  };

  let (width, height) = first.borrow().image.dimensions();

  if width == 0 || height == 0 {
    return Err(empty_image());
  }

  if width > u16::MAX as u32 || height > u16::MAX as u32 {
    return Err(Error::GifFrameDimensionsTooLarge {
      width,
      height,
      max: u16::MAX,
    });
  }

  let frames = HeldFrames {
    frames: once(Ok(first)).chain(frames),
    clock: GifClock::default(),
    held: None,
  };

  write_gif(frames, (width as u16, height as u16), destination, options)
}

/// The longest GIF delay, in hundredths of a second, that browsers raise to 100ms.
const BROWSER_RAISED_GIF_DELAY: u16 = 1;

/// Frames with each run of equal images made one frame shown for the run's summed delay.
///
/// A run splits where the sum would pass `u16::MAX`. A frame of 10ms or less ends the run, since
/// browsers raise such a delay to 100ms and the merged frame would play shorter than the frames
/// would one by one.
struct HeldFrames<I, F> {
  frames: I,
  clock: GifClock,
  /// The frame shown and its delay so far, in hundredths of a second.
  held: Option<(F, u16)>,
}

impl<I, F> Iterator for HeldFrames<I, F>
where
  I: Iterator<Item = Result<F>>,
  F: Borrow<AnimationFrame>,
{
  type Item = Result<(F, u16)>;

  fn next(&mut self) -> Option<Self::Item> {
    loop {
      let frame = match self.frames.next() {
        Some(Ok(frame)) => frame,
        Some(Err(error)) => return Some(Err(error)),
        None => return self.held.take().map(Ok),
      };
      let delay = self.clock.delay(frame.borrow().duration_ms);

      match &mut self.held {
        Some((held, held_delay))
          if *held_delay > BROWSER_RAISED_GIF_DELAY
            && delay > BROWSER_RAISED_GIF_DELAY
            && held_delay.checked_add(delay).is_some()
            && shows_same_image(held, &frame) =>
        {
          *held_delay += delay;
        }
        held => {
          if let Some(shown) = held.replace((frame, delay)) {
            return Some(Ok(shown));
          }
        }
      }
    }
  }
}

fn shows_same_image<F: Borrow<AnimationFrame>>(a: &F, b: &F) -> bool {
  a.borrow().image.is_same(&b.borrow().image)
}

/// Encode a sequence of RGBA frames into an animated PNG and write to `destination`.
pub fn write_animated_png<W: Write>(
  frames: &[AnimationFrame],
  destination: &mut W,
  options: AnimatedPngOptions,
) -> Result<()> {
  if frames.is_empty() {
    return Err(Error::EmptyAnimationFrames);
  }
  ensure_uniform_frame_dimensions(frames)?;

  Sink::write_to(destination, |sink| {
    encode_animated_png(frames.iter().map(Ok), frames.len() as u32, sink, options)
  })
}

/// Streams frames into an animated PNG. `frame_count` is passed in because APNG
/// writes it into the header before the first frame.
#[cfg_attr(target_arch = "wasm32", optimize(size))]
fn encode_animated_png<F, I>(
  mut frames: I,
  frame_count: u32,
  destination: &mut Sink<'_>,
  options: AnimatedPngOptions,
) -> Result<()>
where
  F: Borrow<AnimationFrame>,
  I: Iterator<Item = Result<F>>,
{
  let Some(first) = frames.next().transpose()? else {
    return Err(Error::EmptyAnimationFrames);
  };
  let first_image = &first.borrow().image;
  let (width, height) = (first_image.width(), first_image.height());
  let first_pixels = Pixels::rgba(first_image.as_raw(), width as usize).ok_or_else(empty_image)?;
  let encoding = PngEncoding::for_pixels(first_pixels);
  let mut writer = PngWriter::new(first_pixels).map_err(Error::encode)?;
  let mut animation_control = [0; 8];

  animation_control[..4].copy_from_slice(&frame_count.to_be_bytes());
  animation_control[4..].copy_from_slice(&u32::from(options.loop_count.unwrap_or(0)).to_be_bytes());
  writer.chunk(*b"acTL", &animation_control);

  let mut sequence = 0_u32;
  let mut written = 0_u32;
  let mut previous: Option<F> = None;

  for frame in once(Ok(first)).chain(frames) {
    let frame = frame?;
    let AnimationFrame { image, duration_ms } = frame.borrow();

    if image.width() != width || image.height() != height {
      return Err(Error::MixedAnimationFrameDimensions);
    }
    if written == frame_count {
      return Err(frame_count_mismatch());
    }

    // A held frame still writes its own `fcTL`, so the count in `acTL` stays the caller's.
    let region = match &previous {
      None => FrameRegion::full(width, height),
      Some(previous) => FrameRegion::changed(&previous.borrow().image, image, |before, after| {
        before == after
      })
      .unwrap_or(FrameRegion::ORIGIN),
    };

    writer.chunk(*b"fcTL", &frame_control(sequence, region, *duration_ms));
    sequence += 1;

    let part;
    let pixels = if region == FrameRegion::full(width, height) {
      image
    } else {
      part = image.crop_inside(region.x, region.y, region.width, region.height);
      &part
    };
    let frame_pixels =
      Pixels::rgba(pixels.as_raw(), pixels.width() as usize).ok_or_else(empty_image)?;

    let image_data = png_image_data(encoding, frame_pixels);

    writer.image_data(&image_data, (written > 0).then_some(&mut sequence));
    destination.write_all(&writer.take())?;
    written += 1;
    previous = Some(frame);
  }

  if written != frame_count {
    return Err(frame_count_mismatch());
  }

  destination.write_all(&writer.finish())?;
  Ok(())
}

/// The pixels of the canvas a frame of an animation replaces.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct FrameRegion {
  pub(crate) x: u32,
  pub(crate) y: u32,
  pub(crate) width: u32,
  pub(crate) height: u32,
}

impl FrameRegion {
  /// The one pixel a frame that changes nothing writes again.
  pub(crate) const ORIGIN: Self = Self {
    x: 0,
    y: 0,
    width: 1,
    height: 1,
  };

  /// The whole canvas, `width` by `height`.
  pub(crate) fn full(width: u32, height: u32) -> Self {
    Self {
      x: 0,
      y: 0,
      width,
      height,
    }
  }

  /// The smallest region that holds both.
  pub(crate) fn union(self, other: Self) -> Self {
    let (x, y) = (self.x.min(other.x), self.y.min(other.y));

    Self {
      x,
      y,
      width: (self.x + self.width).max(other.x + other.width) - x,
      height: (self.y + self.height).max(other.y + other.height) - y,
    }
  }

  /// The columns of `outer`, counted from its left edge, that this region covers in `row`.
  pub(crate) fn columns_within(self, outer: Self, row: u32) -> Range<usize> {
    if !(self.y..self.y + self.height).contains(&row) {
      return 0..0;
    }

    let start = self.x.max(outer.x);
    let end = (self.x + self.width).min(outer.x + outer.width).max(start);

    (start - outer.x) as usize..(end - outer.x) as usize
  }

  /// The smallest region outside which every pixel of `current` is `same` as in `previous`, both the
  /// same size, or `None` when none differ.
  pub(crate) fn changed(
    previous: &Bitmap,
    current: &Bitmap,
    same: impl Fn(&[u8; 4], &[u8; 4]) -> bool,
  ) -> Option<Self> {
    Self::full(current.width(), current.height()).changed_inside(previous, current, same)
  }

  pub(crate) fn changed_inside(
    self,
    previous: &Bitmap,
    current: &Bitmap,
    same: impl Fn(&[u8; 4], &[u8; 4]) -> bool,
  ) -> Option<Self> {
    if Arc::ptr_eq(&previous.data, &current.data) {
      return None;
    }

    let mut rows: Option<(u32, u32)> = None;
    let (mut left, mut right) = (current.width(), 0);

    let columns = self.x as usize * 4..(self.x + self.width) as usize * 4;
    for (row, (before, after)) in previous
      .rows()
      .zip(current.rows())
      .enumerate()
      .skip(self.y as usize)
      .take(self.height as usize)
    {
      let (before, after) = (&before[columns.clone()], &after[columns.clone()]);
      if before == after {
        continue;
      }

      let mut differing = before
        .as_chunks::<4>()
        .0
        .iter()
        .zip(after.as_chunks::<4>().0)
        .enumerate()
        .filter(|(_, (before, after))| !same(before, after))
        .map(|(column, _)| column as u32);
      let Some(first) = differing.next() else {
        continue;
      };
      let last = differing.next_back().unwrap_or(first);

      rows = Some((rows.map_or(row as u32, |(top, _)| top), row as u32));
      left = left.min(first);
      right = right.max(last);
    }

    rows.map(|(top, bottom)| Self {
      x: self.x + left,
      y: top,
      width: right + 1 - left,
      height: bottom + 1 - top,
    })
  }
}

fn frame_count_mismatch() -> Error {
  Error::encode(io::Error::other("APNG frames do not match the frame count"))
}

/// An `fcTL` for a frame shown for `duration_ms` that replaces `region` of the canvas and leaves
/// the rest as the frame before it left it.
fn frame_control(sequence: u32, region: FrameRegion, duration_ms: u32) -> [u8; 26] {
  let mut control = [0; 26];

  control[..4].copy_from_slice(&sequence.to_be_bytes());
  control[4..8].copy_from_slice(&region.width.to_be_bytes());
  control[8..12].copy_from_slice(&region.height.to_be_bytes());
  control[12..16].copy_from_slice(&region.x.to_be_bytes());
  control[16..20].copy_from_slice(&region.y.to_be_bytes());
  control[20..22].copy_from_slice(&duration_ms_to_apng_delay(duration_ms).to_be_bytes());
  control[22..24].copy_from_slice(&1000_u16.to_be_bytes());
  control
}

/// Output format and per-format options for [`write_animation`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy)]
pub enum AnimationFormat {
  /// Animated WebP.
  WebP(AnimatedWebpOptions),
  /// Animated PNG.
  Apng(AnimatedPngOptions),
  /// Animated GIF.
  Gif(AnimatedGifOptions),
}

impl AnimationFormat {
  /// Shortest per-frame duration, in milliseconds, the format encodes without
  /// decoders clamping it. Browsers bump any frame of 10ms or less to 100ms; GIF
  /// stores delays in centiseconds, so its shortest honored step is 20ms.
  const fn min_frame_duration_ms(self) -> u32 {
    match self {
      AnimationFormat::Gif(_) => 20,
      AnimationFormat::WebP(_) | AnimationFormat::Apng(_) => 11,
    }
  }

  /// Highest frame rate this format encodes faithfully. Above it, per-frame
  /// durations fall to or below [`min_frame_duration_ms`](Self::min_frame_duration_ms)
  /// and decoders clamp them to 100ms, stalling playback.
  pub const fn max_fps(self) -> u32 {
    1000 / self.min_frame_duration_ms()
  }
}

/// Renders a timeline at `fps` and streams each frame straight into `format`,
/// holding one raw frame at a time instead of the whole animation.
///
/// Every scene must render to the same frame size. `write_animation` encodes each
/// frame as it renders it, so it cannot reject mismatched sizes up front: a
/// timeline whose scenes use different viewports may write partial GIF or APNG
/// output before failing with
/// [`MixedAnimationFrameDimensions`](Error::MixedAnimationFrameDimensions).
///
/// `fps` must not exceed [`AnimationFormat::max_fps`]. Above that ceiling frames
/// fall to a duration decoders clamp to 100ms, so `write_animation` rejects it
/// with [`AnimationFrameRateTooHigh`](Error::AnimationFrameRateTooHigh) before
/// rendering anything.
///
/// [`render_animation`](crate::render_animation) plus a `write_animated_*` call is
/// the eager alternative. It holds every frame at once but rejects mismatched
/// dimensions before writing.
pub fn write_animation<W: Write>(
  scenes: &[SequentialScene<'_>],
  fps: u32,
  format: AnimationFormat,
  destination: &mut W,
  warnings: &Warnings,
) -> Result<()> {
  encode_scenes(
    scenes,
    fps,
    format,
    &mut Sink(&mut |bytes| destination.write_all(bytes)),
    warnings,
  )
}

/// Compiled here, as [`encode_image`].
#[inline(never)]
#[cfg_attr(target_arch = "wasm32", optimize(size))]
fn encode_scenes(
  scenes: &[SequentialScene<'_>],
  fps: u32,
  format: AnimationFormat,
  destination: &mut Sink<'_>,
  warnings: &Warnings,
) -> Result<()> {
  let max_fps = format.max_fps();
  if fps > max_fps {
    return Err(Error::AnimationFrameRateTooHigh { fps, max_fps });
  }

  let timeline = Timeline::new(scenes, fps)?;
  if timeline.len() == 0 {
    return Err(Error::EmptyAnimationFrames);
  }

  #[cfg(feature = "rayon")]
  {
    encode_frames(
      ChunkedFrames::new(&timeline, warnings),
      timeline.len(),
      format,
      destination,
    )
  }
  #[cfg(not(feature = "rayon"))]
  {
    encode_frames(
      sequential_frames(&timeline, warnings),
      timeline.len(),
      format,
      destination,
    )
  }
}

#[cfg_attr(target_arch = "wasm32", optimize(size))]
fn encode_frames(
  frames: impl Iterator<Item = Result<AnimationFrame>>,
  frame_count: u32,
  format: AnimationFormat,
  destination: &mut Sink<'_>,
) -> Result<()> {
  match format {
    AnimationFormat::WebP(options) => encode_animated_webp(frames, destination, options),
    AnimationFormat::Gif(options) => encode_animated_gif(frames, destination, options),
    AnimationFormat::Apng(options) => {
      encode_animated_png(frames, frame_count, destination, options)
    }
  }
}

/// Frames rendered or quantized at once: one for each `rayon` thread.
#[cfg(feature = "rayon")]
pub(crate) fn frame_batch_len() -> usize {
  rayon::current_num_threads().max(1)
}

/// Frames rendered a chunk at a time in parallel, `next()` rendering a chunk once the last is used
/// and the last painted one paints no more.
#[cfg(feature = "rayon")]
struct ChunkedFrames<'a, 'g> {
  warnings: &'a Warnings,
  timeline: &'a Timeline<'a, 'g>,
  next: u32,
  ready: VecDeque<Result<AnimationFrame>>,
  held: HeldSample,
}

#[cfg(feature = "rayon")]
impl<'a, 'g> ChunkedFrames<'a, 'g> {
  fn new(timeline: &'a Timeline<'a, 'g>, warnings: &'a Warnings) -> Self {
    Self {
      warnings,
      timeline,
      next: 0,
      ready: VecDeque::new(),
      held: HeldSample::default(),
    }
  }
}

#[cfg(feature = "rayon")]
impl Iterator for ChunkedFrames<'_, '_> {
  type Item = Result<AnimationFrame>;

  fn next(&mut self) -> Option<Self::Item> {
    use rayon::prelude::*;

    if let Some(frame) = self.ready.pop_front() {
      return Some(frame);
    }

    let timeline = self.timeline;
    let span = timeline.span(self.next)?;

    if let Some(frame) = self.held.frame(span) {
      self.next += 1;

      return Some(Ok(frame));
    }

    let end = timeline.len().min(self.next + frame_batch_len() as u32);
    let chunk: Vec<_> = (self.next..end)
      .filter_map(|index| timeline.span(index))
      .collect();
    let samples: Vec<_> = chunk
      .par_iter()
      .map(|&span| timeline.render(span))
      .collect();

    self.next = end;

    // Only the last sample of a chunk can paint a span not yet rendered.
    let next = timeline.span(self.next);

    self.ready.extend(chunk.iter().zip(samples).enumerate().map(
      |(index, (&span, (sample, frame)))| {
        self.warnings.replay(&frame);
        let sample = sample?;

        Ok(if index + 1 == chunk.len() {
          self.held.keep(span, sample, next)
        } else {
          sample.into_frame(span)
        })
      },
    ));
    self.ready.pop_front()
  }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
  use std::{assert_matches, borrow::Cow, io::Cursor};

  use takumi_core::Error;

  use super::{
    AnimatedGifOptions, AnimatedPngOptions, AnimatedWebpOptions, AnimationFrame, Bitmap, GifClock,
    OutputFormat, Quality, write_animated_gif, write_animated_png, write_image,
  };

  use crate::gif::tests::play;

  #[test]
  fn any_translucent_pixel_counts_wherever_it_sits() {
    let opaque = Bitmap::from_pixel(9, 5, [10, 20, 30, 255]);

    assert!(opaque.is_opaque());
    assert!(Bitmap::new(0, 0).is_opaque());
    for index in [0, 15, 16, 31, 40, 44] {
      let mut translucent = opaque.clone();

      translucent.put_pixel(index % 9, index / 9, [10, 20, 30, 254]);
      assert!(!translucent.is_opaque(), "pixel {index}");
    }
  }

  fn mk_frame(image: Bitmap, duration_ms: u32) -> AnimationFrame {
    AnimationFrame { image, duration_ms }
  }

  #[test]
  fn write_animated_png_writes_per_frame_delays() {
    let frames = vec![
      mk_frame(Bitmap::from_pixel(2, 2, [255, 0, 0, 255]), 120),
      mk_frame(Bitmap::from_pixel(2, 2, [0, 255, 0, 255]), 30),
    ];

    let mut bytes = Vec::new();
    let encode_result =
      write_animated_png(&frames, &mut bytes, AnimatedPngOptions { loop_count: None });
    assert!(encode_result.is_ok(), "failed to encode animated png");

    let decode_result = png::Decoder::new(Cursor::new(&bytes)).read_info();
    assert!(decode_result.is_ok(), "failed to decode animated png");
    let mut reader = match decode_result {
      Ok(reader) => reader,
      Err(_) => return,
    };

    let Some(first) = reader.info().frame_control else {
      panic!("missing frame control for the first png frame");
    };
    assert_eq!((first.delay_num, first.delay_den), (120, 1000));

    let second = reader.next_frame_info();
    assert!(second.is_ok(), "missing frame control for the second frame");
    let Ok(second) = second else {
      return;
    };
    assert_eq!((second.delay_num, second.delay_den), (30, 1000));
  }

  /// Frames that hold, change in one corner, and change throughout decode, one after another, to
  /// the frames they were written from, each replacing no more than what changed.
  #[test]
  fn write_animated_png_decodes_to_the_frames_it_was_given() {
    let base = Bitmap::from_fn(40, 30, |x, y| {
      let alpha = if (x + y) % 7 == 0 { 0 } else { u8::MAX };

      [(x * 6) as u8, (y * 8) as u8, 90, alpha]
    });
    let mut corner = base.clone();

    for y in 20..27 {
      for x in 31..38 {
        corner.put_pixel(x, y, [255, 255, 0, 128]);
      }
    }

    let other = Bitmap::from_fn(40, 30, |x, y| {
      [(y * 3) as u8 + 1, (x * 5) as u8, 7, u8::MAX]
    });
    let frames = vec![
      mk_frame(base.clone(), 100),
      mk_frame(base.clone(), 50),
      mk_frame(corner.clone(), 40),
      mk_frame(corner, 40),
      mk_frame(other, 70),
      mk_frame(base, 10),
    ];
    let mut bytes = Vec::new();

    write_animated_png(&frames, &mut bytes, AnimatedPngOptions { loop_count: None }).unwrap();

    let mut reader = png::Decoder::new(Cursor::new(&bytes)).read_info().unwrap();
    let mut canvas = vec![0u8; 40 * 30 * 4];
    let mut regions = Vec::new();

    assert_eq!(reader.info().animation_control.unwrap().num_frames, 6);
    for (index, frame) in frames.iter().enumerate() {
      let control = if index == 0 {
        reader.info().frame_control.unwrap()
      } else {
        *reader.next_frame_info().unwrap()
      };
      let mut part = vec![0; reader.output_buffer_size().unwrap()];

      reader.next_frame(&mut part).unwrap();
      assert_eq!(control.blend_op, png::BlendOp::Source);
      assert_eq!(control.dispose_op, png::DisposeOp::None);
      assert_eq!(u32::from(control.delay_num), frame.duration_ms);

      let row_bytes = control.width as usize * 4;

      for (row, from) in part
        .chunks_exact(row_bytes)
        .take(control.height as usize)
        .enumerate()
      {
        let to = ((control.y_offset as usize + row) * 40 + control.x_offset as usize) * 4;

        canvas[to..to + row_bytes].copy_from_slice(from);
      }
      assert_eq!(canvas, frame.image.as_raw(), "frame {index}");
      regions.push((
        control.x_offset,
        control.y_offset,
        control.width,
        control.height,
      ));
    }

    assert_eq!(regions[0], (0, 0, 40, 30));
    assert_eq!(regions[1], (0, 0, 1, 1));
    assert_eq!(regions[2], (31, 20, 7, 7));
    assert_eq!(regions[3], (0, 0, 1, 1));
    assert_eq!(regions[4], (0, 0, 40, 30));
  }

  /// A held image becomes one GIF frame shown for as long as its frames were, each rounded to
  /// hundredths of a second on its own, and splits where a GIF delay runs out.
  #[test]
  fn write_animated_gif_shows_a_held_frame_once() {
    let red = Bitmap::from_pixel(6, 4, [255, 0, 0, 255]);
    let green = Bitmap::from_pixel(6, 4, [0, 255, 0, 255]);
    let blue = Bitmap::from_pixel(6, 4, [0, 0, 255, 255]);
    let frames = vec![
      mk_frame(red.clone(), 33),
      mk_frame(red.clone(), 34),
      mk_frame(red.clone(), 33),
      mk_frame(green.clone(), 33),
      mk_frame(green.clone(), 34),
      mk_frame(red, 100),
      mk_frame(blue.clone(), 400_000),
      mk_frame(blue, 400_000),
      mk_frame(green.clone(), 10),
      mk_frame(green, 10),
    ];
    let mut bytes = Vec::new();

    write_animated_gif(
      Cow::Owned(frames),
      &mut bytes,
      AnimatedGifOptions { loop_count: None },
    )
    .unwrap();

    let shown: Vec<_> = play(&bytes)
      .into_iter()
      .map(|frame| (frame.delay, frame.pixels[0].to_vec()))
      .collect();

    assert_eq!(
      shown,
      [
        (10, vec![255, 0, 0, 255]),
        (7, vec![0, 255, 0, 255]),
        (10, vec![255, 0, 0, 255]),
        (40_000, vec![0, 0, 255, 255]),
        (40_000, vec![0, 0, 255, 255]),
        (1, vec![0, 255, 0, 255]),
        (1, vec![0, 255, 0, 255]),
      ]
    );
  }

  #[test]
  fn gif_delays_add_up_to_the_animation_length() {
    let total = |durations: &[u32]| {
      let mut clock = GifClock::default();

      durations
        .iter()
        .map(|&duration| u32::from(clock.delay(duration)))
        .sum::<u32>()
    };

    // One second at 30fps, and one frame past the longest delay before ten short ones.
    assert_eq!(total(&[33, 33, 34].repeat(10)), 100);
    assert_eq!(total(&[700_000]) + total(&[20; 10]), 65_535 + 20);
    assert_eq!(total(&[700_000, 20, 20]), 65_535 + 4);
    // Browsers raise a delay of 1 to 100ms, so a frame above 10ms never gets one.
    assert_eq!(total(&[15; 4]), 8);
    assert_eq!(total(&[10; 4]), 4);
    // A raised delay leaves the frames after it their own length.
    assert_eq!(total(&[&[15; 100][..], &[500]].concat()), 200 + 50);
    assert_eq!(total(&[&[5; 10][..], &[100]].concat()), 10 + 10);
  }

  #[test]
  fn write_animated_gif_writes_valid_animation_and_delays() {
    let frame_a = mk_frame(
      Bitmap::from_fn(2, 2, |x, y| {
        if x == 0 && y == 0 {
          [255, 0, 0, 255]
        } else {
          [0, 0, 0, 0]
        }
      }),
      45,
    );
    let frame_b = mk_frame(
      Bitmap::from_fn(2, 2, |x, y| {
        if x == 1 && y == 1 {
          [0, 255, 0, 255]
        } else {
          [0, 0, 0, 0]
        }
      }),
      10,
    );

    let mut bytes = Vec::new();
    let encode_result = write_animated_gif(
      Cow::Owned(vec![frame_a, frame_b]),
      &mut bytes,
      AnimatedGifOptions {
        loop_count: Some(7),
      },
    );
    assert!(encode_result.is_ok(), "failed to encode animated gif");

    let delays: Vec<_> = play(&bytes).iter().map(|frame| frame.delay).collect();
    assert_eq!(delays, [5, 1]);

    assert!(
      bytes
        .windows(b"NETSCAPE2.0".len())
        .any(|chunk| chunk == b"NETSCAPE2.0"),
      "encoded gif should contain application extension for loop count"
    );
    assert!(
      bytes
        .windows(5)
        .any(|chunk| chunk == [0x03, 0x01, 0x07, 0x00, 0x00]),
      "encoded gif should store loop count = 7"
    );
  }

  #[test]
  fn write_animated_gif_rejects_mismatched_frame_dimensions() {
    let frame_a = mk_frame(Bitmap::from_fn(2, 2, |_, _| [255, 0, 0, 255]), 10);
    let frame_b = mk_frame(Bitmap::from_fn(3, 2, |_, _| [0, 255, 0, 255]), 10);

    let mut bytes = Vec::new();
    let encode_result = write_animated_gif(
      Cow::Owned(vec![frame_a, frame_b]),
      &mut bytes,
      AnimatedGifOptions::default(),
    );
    assert!(encode_result.is_err(), "mismatched frames should error");
    assert!(
      bytes.is_empty(),
      "encoder should not write bytes before validating frame dimensions"
    );
  }

  #[test]
  fn write_image_rejects_an_empty_image() {
    for (width, height) in [(0, 1), (1, 0), (0, 0)] {
      let image = Bitmap::from_raw(width, height, Vec::new()).unwrap();

      for format in [
        OutputFormat::Png,
        OutputFormat::Jpeg {
          quality: Quality::default(),
        },
      ] {
        assert!(write_image(&image, &mut Vec::new(), format).is_err());
      }
    }
  }

  #[test]
  fn write_animated_gif_rejects_frames_without_pixels() {
    let empty = Bitmap::from_raw(0, 0, Vec::new()).unwrap();
    let frames = vec![AnimationFrame::new(empty, 10); 2];

    assert!(
      write_animated_gif(
        Cow::Owned(frames),
        &mut Vec::new(),
        AnimatedGifOptions::default()
      )
      .is_err()
    );
  }

  #[test]
  fn write_animated_gif_rejects_empty_frames() {
    let mut bytes = Vec::new();
    let result = write_animated_gif(
      Cow::Owned(Vec::new()),
      &mut bytes,
      AnimatedGifOptions::default(),
    );

    assert_matches!(result, Err(Error::EmptyAnimationFrames));
  }

  #[test]
  fn write_animated_png_rejects_empty_frames() {
    let mut bytes = Vec::new();
    let result = write_animated_png(&[], &mut bytes, AnimatedPngOptions::default());

    assert_matches!(result, Err(Error::EmptyAnimationFrames));
  }

  #[test]
  fn write_animated_png_rejects_mismatched_frame_dimensions() {
    let frames = vec![
      mk_frame(Bitmap::from_pixel(2, 2, [255, 0, 0, 255]), 100),
      mk_frame(Bitmap::from_pixel(3, 2, [0, 255, 0, 255]), 100),
    ];

    let mut bytes = Vec::new();
    let result = write_animated_png(&frames, &mut bytes, AnimatedPngOptions::default());

    assert_matches!(result, Err(Error::MixedAnimationFrameDimensions));
  }

  /// A byte length past `usize` is rejected rather than wrapped.
  #[test]
  fn from_raw_rejects_an_overflowing_size() {
    assert!(Bitmap::from_raw(u32::MAX, u32::MAX, Vec::new()).is_none());
  }

  /// A crop keeps the region's rows, each starting at its left column.
  #[test]
  fn crop_keeps_the_region() {
    let image = Bitmap::from_fn(4, 3, |x, y| [x as u8, y as u8, 0, 255]);
    let cropped = image.crop(1, 1, 2, 2).unwrap();

    assert_eq!(cropped.dimensions(), (2, 2));
    assert_eq!(
      cropped.as_raw(),
      [
        [1, 1, 0, 255],
        [2, 1, 0, 255],
        [1, 2, 0, 255],
        [2, 2, 0, 255]
      ]
      .concat()
    );
  }

  /// An empty region, one past an edge, or one whose end overflows is no crop.
  #[test]
  fn crop_refuses_a_region_that_does_not_fit() {
    let image = Bitmap::from_pixel(2, 2, [0, 0, 0, 255]);

    assert!(image.crop(1, 1, 2, 1).is_none());
    assert!(image.crop(1, 0, 2, 1).is_none());
    assert!(image.crop(u32::MAX, 0, 2, 1).is_none());
    assert!(image.crop(2, 0, 0, 1).is_none());
    assert!(image.crop(0, 0, 1, 0).is_none());
    assert!(image.crop(0, 0, 2, 2).is_some());
  }

  /// One icon directory entry pointing at a PNG of the image right after the header.
  #[test]
  fn write_image_ico_wraps_one_png() {
    let image = Bitmap::from_pixel(16, 16, [255, 0, 0, 255]);
    let mut encoded = Vec::new();

    write_image(&image, &mut encoded, OutputFormat::Ico).unwrap();

    let (header, png) = encoded.split_at(22);
    let size = u32::from_le_bytes(header[14..18].try_into().unwrap());

    assert_eq!(header[..6], [0, 0, 1, 0, 1, 0]);
    assert_eq!(header[6..14], [16, 16, 0, 0, 0, 0, 32, 0]);
    assert_eq!(size as usize, png.len());
    assert_eq!(header[18..22], 22_u32.to_le_bytes());

    let mut decoder = png::Decoder::new(Cursor::new(png));

    decoder.set_transformations(png::Transformations::EXPAND);

    let mut reader = decoder.read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();

    assert_eq!((info.width, info.height), (16, 16));
    assert!(
      pixels
        .chunks_exact(info.color_type.samples())
        .all(|pixel| pixel[..3] == [255, 0, 0])
    );
  }

  #[test]
  fn write_image_ico_rejects_dimensions_over_256() {
    let image = Bitmap::from_pixel(257, 16, [255, 0, 0, 255]);
    let mut encoded = Vec::new();
    let result = write_image(&image, &mut encoded, OutputFormat::Ico);

    let err = result.err();
    assert!(err.is_some(), "expected oversized ico image to fail");
    let Some(err) = err else {
      return;
    };
    assert!(
      err
        .to_string()
        .contains("ICO images are 1 to 256 pixels on a side, not 257")
    );
  }

  #[test]
  fn animated_webp_builder_blend_matches_default() {
    let built = AnimatedWebpOptions::builder().build();

    assert!(built.blend);
    assert_eq!(built.blend, AnimatedWebpOptions::default().blend);
    assert_eq!(built.dispose, AnimatedWebpOptions::default().dispose);
  }
}
