//! Bitmap images: JPEG bytes embedded as they came, the IDAT data of a non-interlaced
//! grayscale, RGB, or indexed PNG passed through, other PNGs and WebP decoded, and raw RGBA.

#![cfg_attr(
  not(test),
  deny(
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
  )
)]
mod jpeg;
mod png;

use self::{jpeg::JpegHeader, png::PngData};
use std::{
  fmt::{Debug, Formatter},
  hash::{Hash, Hasher},
  sync::Arc,
};

use pdf_writer::{Filter, Finish, Name, Ref, Str};
use takumi_core::resources::{
  cache::HeapSize,
  image::DecodeFailure,
  png_reader::{ColorType, Header, PngReader},
};
use takumi_core::resources::{image::Orientation, webp_reader::WebpReader};

use crate::writer::{
  Data,
  configure::ValidationError,
  error::WriterError,
  graphics::{
    color::ColorSpace,
    icc::{ICCBasedColorSpace, ICCProfile},
  },
  serialize::{Cacheable, SerializeContext},
  stream::{Compressor, deflate_encode},
  util::cache_key,
};

struct SampledRepr {
  color_channel: Vec<u8>,
  /// In samples of 16 bits where the colors are, and of 8 bits otherwise.
  alpha_channel: Option<Vec<u8>>,
  bits_per_component: u8,
  /// The colors that `color_channel` holds indexes of.
  palette: Option<Vec<u8>>,
}

struct JpegRepr {
  data: Data,
  invert_cmyk: bool,
}

enum Repr {
  Sampled(SampledRepr),
  Jpeg(JpegRepr),
  Png(PngData, Data),
}

impl Repr {
  fn bits_per_component(&self) -> u8 {
    match self {
      Repr::Sampled(sampled) => sampled.bits_per_component,
      Repr::Jpeg(_) => 8,
      Repr::Png(png, _) => png.header.bit_depth,
    }
  }

  fn palette(&self) -> Option<&[u8]> {
    match self {
      Repr::Sampled(sampled) => sampled.palette.as_deref(),
      Repr::Jpeg(_) => None,
      Repr::Png(png, data) => png.palette(data.as_ref()),
    }
  }
}

struct ImageMetadata {
  /// The size the file stores, which the XObject takes.
  size: (u32, u32),
  orientation: Orientation,
  color_space: ColorSpace,
  icc: Option<ICCProfile>,
}

struct ImageRepr {
  inner: Result<Repr, String>,
  metadata: ImageMetadata,
  sip: u128,
  interpolate: bool,
}

impl ImageRepr {
  fn size(&self) -> (u32, u32) {
    self.metadata.size
  }

  fn color_space(&self) -> ColorSpace {
    self.metadata.color_space
  }
}

impl Debug for ImageRepr {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    write!(f, "ImageRepr {{..}}")
  }
}

impl Hash for ImageRepr {
  fn hash<H: Hasher>(&self, state: &mut H) {
    self.sip.hash(state);
  }
}

impl PartialEq for ImageRepr {
  fn eq(&self, other: &Self) -> bool {
    self.sip == other.sip
  }
}

impl Eq for ImageRepr {}

/// A bitmap image.
///
/// This type is cheap to hash and clone, but expensive to create.
#[derive(Debug, Hash, Eq, PartialEq, Clone)]
pub struct Image(Arc<ImageRepr>);

impl HeapSize for Image {
  fn heap_bytes(&self) -> usize {
    let held = match &self.0.inner {
      Ok(repr) => {
        let data = match repr {
          Repr::Sampled(sampled) => {
            sampled.color_channel.heap_bytes() + sampled.alpha_channel.heap_bytes()
          }
          Repr::Jpeg(jpeg) => jpeg.data.as_ref().len(),
          Repr::Png(png, data) => data.as_ref().len() + png.heap_bytes(),
        };

        data + repr.palette().map_or(0, <[u8]>::len)
      }
      Err(error) => error.capacity(),
    };

    let icc = self
      .0
      .metadata
      .icc
      .as_ref()
      .map_or(0, ICCProfile::heap_bytes);

    2 * size_of::<usize>() + size_of::<ImageRepr>() + held + icc
  }
}

impl Image {
  /// Create a new bitmap image from a `.png` file.
  pub fn from_png(data: Data, interpolate: bool) -> Result<Image, String> {
    let orientation = Orientation::read(data.as_ref());

    Self::png(data, orientation, interpolate)
  }

  /// A font's `.png` glyph, which draws as stored.
  pub(crate) fn from_png_glyph(data: Data) -> Result<Image, String> {
    Self::png(data, Orientation::default(), false)
  }

  fn png(data: Data, orientation: Orientation, interpolate: bool) -> Result<Image, String> {
    let hash = cache_key(&data.as_ref());
    let metadata = png_metadata(data.as_ref(), orientation)?;

    Ok(Self(Arc::new(ImageRepr {
      inner: decode_png(data),
      metadata,
      sip: hash,
      interpolate,
    })))
  }

  /// Create a new bitmap image from a `.jpg` file.
  pub fn from_jpeg(data: Data, interpolate: bool) -> Result<Image, String> {
    let hash = cache_key(&data.as_ref());
    let (metadata, invert_cmyk) = jpeg_metadata(data.as_ref())?;

    Ok(Self(Arc::new(ImageRepr {
      inner: Ok(Repr::Jpeg(JpegRepr { data, invert_cmyk })),
      metadata,
      sip: hash,
      interpolate,
    })))
  }

  /// Create a new bitmap image from a `.webp` file, or the parse error when its header does not
  /// read.
  pub fn from_webp(data: Data, interpolate: bool) -> Result<Image, String> {
    let hash = cache_key(&data.as_ref());
    let metadata = webp_metadata(data.as_ref())?;

    Ok(Self(Arc::new(ImageRepr {
      inner: decode_webp(data),
      metadata,
      sip: hash,
      interpolate,
    })))
  }

  /// An RGB image with a separate alpha stream for non-opaque pixels.
  pub(crate) fn from_rgb8_and_alpha(rgb: &[u8], alpha: &[u8], width: u32, height: u32) -> Self {
    Self::from_channels(deflate_encode(rgb), alpha, width, height)
  }

  pub(crate) fn from_pixels(
    pixels: impl Iterator<Item = [u8; 4]>,
    width: u32,
    height: u32,
  ) -> Self {
    let mut rgb = Compressor::take();
    let mut row = Vec::with_capacity(width as usize * 3);
    let count = pixels.size_hint().0;
    let mut alpha = Vec::new();
    for (index, [r, g, b, a]) in pixels.enumerate() {
      row.extend_from_slice(&[r, g, b]);
      if a != 255 || !alpha.is_empty() {
        if alpha.is_empty() {
          alpha.reserve_exact(count);
          alpha.resize(index, 255);
        }
        alpha.push(a);
      }
      if row.len() == width as usize * 3 {
        rgb.push(&row);
        row.clear();
      }
    }
    let color_channel = rgb.complete(&row);
    rgb.recycle();
    Self::from_channels(color_channel, &alpha, width, height)
  }

  fn from_channels(color_channel: Vec<u8>, alpha: &[u8], width: u32, height: u32) -> Self {
    let alpha_channel: Option<Vec<u8>> = alpha
      .iter()
      .any(|&value| value != 255)
      .then(|| deflate_encode(alpha));
    let hash = cache_key(&(width, height, &color_channel, &alpha_channel));
    let metadata = ImageMetadata {
      size: (width, height),
      orientation: Orientation::default(),
      color_space: ColorSpace::Rgb,
      icc: None,
    };

    Self(Arc::new(ImageRepr {
      inner: Ok(Repr::Sampled(SampledRepr {
        color_channel,
        alpha_channel,
        bits_per_component: 8,
        palette: None,
      })),
      metadata,
      sip: hash,
      interpolate: false,
    }))
  }

  /// Return the size of the image.
  pub fn size(&self) -> (u32, u32) {
    self.0.size()
  }

  /// Where the stored pixels go in the upright picture.
  pub(crate) fn orientation(&self) -> Orientation {
    self.0.metadata.orientation
  }

  fn color_space(&self) -> ColorSpace {
    self.0.color_space()
  }
}

impl Cacheable for Image {
  fn serialize(self, sc: &mut SerializeContext, root_ref: Ref) {
    let icc_ref = self
      .0
      .metadata
      .icc
      .as_ref()
      .filter(|ic| {
        sc.serialize_settings()
          .pdf_version()
          .supports_icc(ic.version)
      })
      .map(|ic| sc.register_cacheable(ICCBasedColorSpace(ic)));

    if self.0.interpolate {
      sc.register_validation_error(ValidationError::ImageInterpolation);
    }

    let space = self.color_space();

    if space == ColorSpace::Cmyk && sc.serialize_settings().no_device_cs() {
      sc.register_validation_error(ValidationError::MissingCMYKProfile);
    }

    let icc_ref = icc_ref.or_else(|| sc.icc_space(space));
    let repr = match &self.0.inner {
      Ok(repr) => repr,
      Err(error) => {
        sc.image_error
          .get_or_insert(WriterError::Image(error.clone()));
        return;
      }
    };

    let alpha_mask = match repr {
      Repr::Sampled(sampled) => sampled.alpha_channel.as_ref().map(|mask_data| {
        let soft_mask_id = sc.new_ref();
        let mut chunk = sc.new_chunk();

        let mut s_mask = chunk.image_xobject(soft_mask_id, &[]);
        s_mask.filter(Filter::FlateDecode);
        s_mask.width(self.size().0 as i32);
        s_mask.height(self.size().1 as i32);
        ColorSpace::Gray.write(None, s_mask.insert(Name(b"ColorSpace")));

        if self.0.interpolate {
          s_mask.interpolate(true);
        }

        s_mask.bits_per_component(repr.bits_per_component().max(8).into());
        s_mask.finish();
        sc.output.stream(chunk, mask_data);
        soft_mask_id
      }),
      Repr::Jpeg(_) | Repr::Png(..) => None,
    };

    let mut chunk = sc.new_chunk();
    let mut image_x_object = chunk.image_xobject(root_ref, &[]);
    match repr {
      Repr::Jpeg(_) => {
        image_x_object.filter(Filter::DctDecode);
      }
      Repr::Sampled(_) => {
        image_x_object.filter(Filter::FlateDecode);
      }
      Repr::Png(p, _) => {
        image_x_object.filter(Filter::FlateDecode);
        let mut params = image_x_object.insert(Name(b"DecodeParms")).dict();
        params
          .pair(Name(b"Predictor"), 15)
          .pair(Name(b"Colors"), p.header.color_type.channels() as i32)
          .pair(Name(b"BitsPerComponent"), p.header.bit_depth as i32)
          .pair(Name(b"Columns"), self.size().0 as i32);
      }
    }
    image_x_object.width(self.size().0 as i32);
    image_x_object.height(self.size().1 as i32);

    if let Some(palette) = repr.palette() {
      let mut indexed = image_x_object.insert(Name(b"ColorSpace")).array();

      indexed.item(Name(b"Indexed"));
      space.write(icc_ref, indexed.push());
      indexed.item((palette.len() / 3 - 1) as i32);
      indexed.item(Str(palette));
      indexed.finish();
    } else {
      space.write(icc_ref, image_x_object.insert(Name(b"ColorSpace")));
    }

    if self.0.interpolate {
      image_x_object.interpolate(true);
    }

    // Photoshop CMYK images need to be inverted, see
    // https://github.com/sile-typesetter/libtexpdf/blob/1891bee5e0b73165e4a259f910d3ea3fe1df0b42/jpegimage.c#L25-L51
    // I'm not sure if this applies to all JPEG CMYK images out there, but for now we just
    // always do it. In libtexpdf, they only seem to do it if they can find the Adobe APP
    // marker.
    if let Repr::Jpeg(j) = repr {
      if j.invert_cmyk {
        image_x_object.decode([1.0, 0.0].repeat(self.color_space().components() as usize));
      }
    }

    image_x_object.bits_per_component(repr.bits_per_component() as i32);
    if let Some(soft_mask_id) = alpha_mask {
      image_x_object.s_mask(soft_mask_id);
    }
    image_x_object.finish();

    match repr {
      Repr::Jpeg(jpeg) => sc.output.stream(chunk, jpeg.data.as_ref()),
      Repr::Sampled(sampled) => sc.output.stream(chunk, &sampled.color_channel),
      Repr::Png(png, data) => sc
        .output
        .parts(chunk, png.len(), &mut png.parts(data.as_ref())),
    }
  }
}

fn png_metadata(data: &[u8], orientation: Orientation) -> Result<ImageMetadata, String> {
  let reader = PngReader::new(data).map_err(|error| error.to_string())?;
  let color_space = png_color_space(reader.header.color_type);

  Ok(ImageMetadata {
    size: reader.size(),
    orientation,
    color_space,
    icc: reader
      .icc_profile()
      .and_then(|profile| ICCProfile::new(&profile, color_space)),
  })
}

fn png_color_space(color_type: ColorType) -> ColorSpace {
  match color_type {
    ColorType::Grayscale | ColorType::GrayscaleAlpha => ColorSpace::Gray,
    ColorType::Rgb | ColorType::Rgba | ColorType::Indexed => ColorSpace::Rgb,
  }
}

fn decode_png(data: Data) -> Result<Repr, String> {
  if let Some(png) = PngData::new(data.as_ref()) {
    return Ok(Repr::Png(png, data));
  }

  PngReader::new(data.as_ref())
    .and_then(|mut reader| match reader.header {
      Header {
        color_type: ColorType::Rgb | ColorType::Rgba,
        bit_depth: 8,
        ..
      } if reader.has_alpha() => Ok(Repr::sampled(reader.read_rgba()?, ColorType::Rgba, 8)),
      Header {
        color_type: ColorType::Grayscale | ColorType::Indexed,
        bit_depth: ..=8,
        ..
      } => read_indexes(&mut reader),
      _ => read_samples(&mut reader),
    })
    .map_err(|error| error.to_string())
}

/// The pixels of a PNG with one sample each, a gray level or a palette index, as deep as they are.
#[allow(
  clippy::expect_used,
  reason = "PngReader validates pass and scanline dimensions"
)]
fn read_indexes(reader: &mut PngReader<'_>) -> Result<Repr, DecodeFailure> {
  let depth = usize::from(reader.header.bit_depth);
  let width = reader.size().0 as usize;
  let pixels = reader.frame_pixels()?;
  let stride = width
    .checked_mul(depth)
    .ok_or(DecodeFailure::Malformed)?
    .div_ceil(8);
  let palette = (reader.header.color_type == ColorType::Indexed)
    .then(|| reader.palette().ok_or(DecodeFailure::Malformed))
    .transpose()?
    .map(|palette| palette.iter().take(3 << depth).copied().collect());
  let colors = reader.colors();
  let mut samples = vec![
    0;
    pixels
      .checked_div(width)
      .and_then(|h| h.checked_mul(stride))
      .ok_or(DecodeFailure::Malformed)?
  ];
  let mut alpha = vec![u8::MAX; if reader.has_alpha() { pixels } else { 0 }];

  reader.read_rows(&mut |row| {
    let target = samples
      .get_mut(row.y * stride..(row.y + 1) * stride)
      .expect("validated row");
    let sample = |index: usize| {
      let bit = index * depth;

      *row.samples.get(bit / 8).expect("packed sample") >> (8 - depth - bit % 8)
        & (u8::MAX >> (8 - depth))
    };

    if row.step == 1 && row.x == 0 {
      target.copy_from_slice(row.samples);
    } else {
      for index in 0..row.width {
        let bit = (row.x + index * row.step) * depth;

        *target.get_mut(bit / 8).expect("packed destination") |=
          sample(index) << (8 - depth - bit % 8);
      }
    }

    if !alpha.is_empty() {
      for index in 0..row.width {
        *alpha
          .get_mut(row.y * width + row.x + index * row.step)
          .expect("pass fits image") = colors.alpha(sample(index));
      }
    }
  })?;

  Ok(Repr::Sampled(SampledRepr {
    color_channel: deflate_encode(&samples),
    alpha_channel: alpha
      .iter()
      .any(|&alpha| alpha != u8::MAX)
      .then(|| deflate_encode(&alpha)),
    bits_per_component: depth as u8,
    palette,
  }))
}

/// The pixels of a PNG with samples of whole bytes, which a PDF stores as they are.
fn read_samples(reader: &mut PngReader<'_>) -> Result<Repr, DecodeFailure> {
  let depth = reader.header.bit_depth;
  let sample = usize::from(depth / 8);
  let width = reader.size().0 as usize;
  let has_alpha = reader.has_alpha();
  let color = match png_color_space(reader.header.color_type) {
    ColorSpace::Gray if has_alpha => ColorType::GrayscaleAlpha,
    ColorSpace::Gray => ColorType::Grayscale,
    _ if has_alpha => ColorType::Rgba,
    _ => ColorType::Rgb,
  };
  let (source, stride) = (
    reader.header.color_type.channels() * sample,
    color.channels() * sample,
  );
  let colors = reader.colors();
  let has_transparent_color = source < stride;
  let mut pixels = vec![
    u8::MAX;
    reader
      .frame_pixels()?
      .checked_mul(stride)
      .ok_or(DecodeFailure::Malformed)?
  ];

  reader.read_rows(&mut |row| {
    let first = row.y * width + row.x;

    let output = pixels
      .chunks_exact_mut(stride)
      .skip(first)
      .step_by(row.step);
    for (pixel, samples) in output.zip(row.samples.chunks_exact(source)) {
      let (channels, alpha) = pixel.split_at_mut(source);
      channels.copy_from_slice(samples);
      if has_transparent_color && colors.is_transparent(samples) {
        alpha.fill(0);
      }
    }
  })?;
  Ok(Repr::sampled(pixels, color, depth))
}

fn jpeg_metadata(data: &[u8]) -> Result<(ImageMetadata, bool), String> {
  let header = JpegHeader::read(data)?;
  let color_space = match header.components {
    1 => ColorSpace::Gray,
    3 => ColorSpace::Rgb,
    4 => ColorSpace::Cmyk,
    _ => return Err("image has an unknown color space".to_string()),
  };

  Ok((
    ImageMetadata {
      size: header.size,
      orientation: Orientation::read(data),
      color_space,
      icc: header
        .icc_profile
        .and_then(|profile| ICCProfile::new(&profile, color_space)),
    },
    color_space == ColorSpace::Cmyk,
  ))
}

fn webp_metadata(data: &[u8]) -> Result<ImageMetadata, String> {
  let decoder = WebpReader::new(data).map_err(|e| e.to_string())?;
  let size = decoder.size();
  let color_space = ColorSpace::Rgb;
  let icc = decoder
    .icc_profile
    .and_then(|d| ICCProfile::new(d, color_space));

  Ok(ImageMetadata {
    orientation: Orientation::read(data),
    size,
    color_space,
    icc,
  })
}

fn decode_webp(data: Data) -> Result<Repr, String> {
  let first_frame = WebpReader::new(data.as_ref())
    .and_then(WebpReader::read_rgba)
    .map_err(|e| e.to_string())?;
  Ok(Repr::sampled(first_frame, ColorType::Rgba, 8))
}

impl Repr {
  fn sampled(mut pixels: Vec<u8>, color: ColorType, bits_per_component: u8) -> Self {
    let alpha_channel = if matches!(color, ColorType::Rgba | ColorType::GrayscaleAlpha) {
      let sample = usize::from(bits_per_component / 8);
      let stride = color.channels() * sample;
      let colors = stride - sample;
      let mut alpha = Vec::with_capacity(pixels.len() / stride * sample);
      let mut dest = 0;
      // The destination can only trail the next unread pixel.
      for start in (0..pixels.len()).step_by(stride) {
        let (_, channels) = pixels.split_at(start + colors);
        let (opacity, _) = channels.split_at(sample);
        alpha.extend_from_slice(opacity);
        pixels.copy_within(start..start + colors, dest);
        dest += colors;
      }
      pixels.truncate(dest);
      (bits_per_component == 16 || alpha.iter().any(|&a| a != 255)).then(|| deflate_encode(&alpha))
    } else {
      None
    };
    Self::Sampled(SampledRepr {
      color_channel: deflate_encode(&pixels),
      alpha_channel,
      bits_per_component,
      palette: None,
    })
  }
}

#[cfg(test)]
mod tests {
  use super::{ColorType, Data, Image, Repr, decode_png, deflate_encode};
  use std::sync::Arc;
  use takumi_core::resources::deflate::crc32;

  #[test]
  fn split_samples_preserves_channel_order_and_depth() {
    for (color, depth, input, pixels, alpha) in [
      (
        ColorType::Rgba,
        8,
        &[1, 2, 3, 4, 5, 6, 7, 8][..],
        &[1, 2, 3, 5, 6, 7][..],
        &[4, 8][..],
      ),
      (
        ColorType::GrayscaleAlpha,
        8,
        &[1, 255, 2, 255],
        &[1, 2],
        &[],
      ),
      (
        ColorType::GrayscaleAlpha,
        16,
        &[1, 2, 3, 4, 5, 6, 7, 8],
        &[1, 2, 5, 6],
        &[3, 4, 7, 8],
      ),
      (
        ColorType::Rgba,
        16,
        &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 255, 255],
        &[1, 2, 3, 4, 5, 6, 9, 10, 11, 12, 13, 14],
        &[7, 8, 255, 255],
      ),
    ] {
      let Repr::Sampled(image) = Repr::sampled(input.to_vec(), color, depth) else {
        unreachable!()
      };
      assert_eq!(image.color_channel, deflate_encode(pixels));
      assert_eq!(
        image.alpha_channel,
        (!alpha.is_empty()).then(|| deflate_encode(alpha))
      );
      assert_eq!(image.bits_per_component, depth);
    }
  }

  /// A PNG of 13 by 11 pixels with one sample each, that has a pattern and the `chunks`.
  fn png(color_type: ColorType, depth: u8, interlaced: bool, chunks: &[(&[u8; 4], &[u8])]) -> Data {
    const PASSES: [([u32; 2], [u32; 2]); 7] = [
      ([0, 0], [8, 8]),
      ([4, 0], [8, 8]),
      ([0, 4], [4, 8]),
      ([2, 0], [4, 4]),
      ([0, 2], [2, 4]),
      ([1, 0], [2, 2]),
      ([0, 1], [1, 2]),
    ];
    let passes = if interlaced {
      &PASSES[..]
    } else {
      &[([0, 0], [1, 1])]
    };
    let mut rows = Vec::new();

    for &([left, top], [across, down]) in passes {
      for y in (top..11).step_by(down as usize) {
        rows.push(0);

        let xs: Vec<_> = (left..13).step_by(across as usize).collect();

        rows.extend(xs.chunks(8 / usize::from(depth)).map(|xs| {
          xs.iter().zip(0..).fold(0_u8, |byte, (x, index)| {
            let sample = (x * 5 + y * 3 + x * y) as u8 & (u8::MAX >> (8 - depth));

            byte | sample << (8 - depth - index * depth)
          })
        }));
      }
    }

    let mut header = [0, 0, 0, 13, 0, 0, 0, 11, depth, color_type as u8, 0, 0, 0];
    header[12] = u8::from(interlaced);

    let data = fdeflate::compress_to_vec(&rows);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let chunks = [(b"IHDR", &header[..])]
      .into_iter()
      .chain(chunks.iter().copied())
      .chain([(b"IDAT", &data[..]), (b"IEND", &[])]);

    for (id, data) in chunks {
      png.extend((data.len() as u32).to_be_bytes());
      png.extend(id);
      png.extend(data);
      png.extend(crc32(crc32(0, id), data).to_be_bytes());
    }
    Arc::new(png).into()
  }

  #[test]
  fn an_interlaced_image_keeps_its_depth() {
    let palette: Vec<u8> = (0..=255)
      .flat_map(|index| [index, 0, 255 - index])
      .collect();

    for depth in [1, 2, 4, 8] {
      for color_type in [ColorType::Grayscale, ColorType::Indexed] {
        let palette = &palette[..3 << depth];
        let is_indexed = color_type == ColorType::Indexed;
        let chunks = [(b"PLTE", palette)];
        let transparent = [(b"tRNS", if is_indexed { &[0][..] } else { &[0, 0] })];
        let chunks = if is_indexed { &chunks[..] } else { &[] };
        let read = |interlaced, chunks: &[_]| {
          let Ok(Repr::Sampled(image)) = decode_png(png(color_type, depth, interlaced, chunks))
          else {
            unreachable!()
          };

          image
        };
        // An image without `tRNS` that is not interlaced is embedded as it is.
        let plain = read(false, &[chunks, &transparent].concat());
        let interlaced = read(true, chunks);

        assert_eq!(interlaced.color_channel, plain.color_channel);
        assert_eq!(interlaced.alpha_channel, None);
        assert_eq!(interlaced.bits_per_component, depth);
        assert_eq!(interlaced.palette.as_deref(), is_indexed.then_some(palette));
        assert_eq!(
          read(true, &[chunks, &transparent].concat()).alpha_channel,
          plain.alpha_channel
        );
        assert!(plain.alpha_channel.is_some());
      }
    }
  }

  #[test]
  fn invalid_png_image() {
    let e = Image::from_png(Arc::new(b"dfngiudfg".to_vec()).into(), false);
    assert!(e.is_err());
  }

  #[test]
  fn rows_match_separate_color_and_alpha_channels() {
    for a in [255, 0, 127] {
      let pixels = [
        [1, 2, 3, 255],
        [4, 5, 6, 255],
        [7, 8, 9, a],
        [10, 11, 12, 255],
      ];
      let image = Image::from_pixels(pixels.into_iter(), 2, 2);
      let rgb = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
      assert_eq!(
        image,
        Image::from_rgb8_and_alpha(&rgb, &[255, 255, a, 255], 2, 2)
      );
    }
  }

  #[test]
  fn only_a_jpeg_a_viewer_reads_is_embedded() {
    let jpeg = include_bytes!("../../../../../takumi-core/tests/jpeg/420.jpg");
    let frame = jpeg
      .windows(2)
      .position(|marker| marker == [0xFF, 0xC0])
      .expect("a baseline frame");
    let with = |offset: usize, bytes: &[u8]| {
      let mut jpeg = jpeg.to_vec();

      jpeg[frame + offset..frame + offset + bytes.len()].copy_from_slice(bytes);
      Image::from_jpeg(Arc::new(jpeg).into(), false)
    };

    assert_eq!(with(0, &[]).expect("a baseline image").size(), (35, 21));
    assert!(with(1, &[0xC3]).is_err(), "lossless");
    assert!(with(1, &[0xC9]).is_err(), "arithmetic coding");
    assert!(with(4, &[12]).is_err(), "12 bits a sample");
    assert!(with(5, &[0, 0]).is_err(), "no height");
    assert!(with(9, &[2]).is_err(), "two components");
  }

  #[test]
  fn invalid_jpeg_image() {
    let e = Image::from_jpeg(Arc::new(b"dfngiudfg".to_vec()).into(), false);
    assert!(e.is_err());
  }
}
