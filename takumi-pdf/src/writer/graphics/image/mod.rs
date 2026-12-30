//! Bitmap images: JPEG bytes embedded as they came, the IDAT data of a non-interlaced
//! grayscale, RGB, or indexed PNG passed through, other PNGs and WebP decoded, and raw RGBA.

mod jpeg;
mod png;

use self::{jpeg::JpegHeader, png::PngData};
use std::{
  fmt::{Debug, Formatter},
  hash::{Hash, Hasher},
  ops::DerefMut,
  sync::Arc,
};

use pdf_writer::{Dict, Filter, Finish, Name, Ref, Str};
use takumi_core::resources::{
  image::DecodeFailure,
  png_reader::{ColorType, PngReader},
};
use takumi_core::resources::{image::Orientation, webp_reader::WebpReader};

use crate::writer::{
  Data,
  configure::ValidationError,
  error::WriterError,
  graphics::{
    color::{DEVICE_GRAY, DeviceColorSpace, luma, rgb},
    icc::{ICCBasedColorSpace, ICCProfile},
  },
  serialize::{Cacheable, MaybeDeviceColorSpace, SerializeContext},
  stream::{Compressor, deflate_encode},
  util::{NameExt, SipHashable, stable_hash128},
};

/// The number of bits per color component.
#[derive(Debug, Hash, Eq, PartialEq, Copy, Clone)]
pub enum BitsPerComponent {
  /// Eight bits per component.
  Eight,
  /// Sixteen bits per component.
  Sixteen,
}

impl BitsPerComponent {
  fn as_u8(&self) -> u8 {
    match self {
      BitsPerComponent::Eight => 8,
      BitsPerComponent::Sixteen => 16,
    }
  }
}

/// The color space of the image.
#[derive(Debug, Hash, Eq, PartialEq, Copy, Clone)]
pub enum ImageColorspace {
  /// The RGB color space.
  Rgb,
  /// The luma color space.
  Luma,
  /// The CMYK color space.
  Cmyk,
}

impl ImageColorspace {
  fn num_components(&self) -> u8 {
    match self {
      ImageColorspace::Luma => 1,
      ImageColorspace::Rgb => 3,
      ImageColorspace::Cmyk => 4,
    }
  }
}

struct SampledRepr {
  color_channel: Vec<u8>,
  alpha_channel: Option<Vec<u8>>,
  bits_per_component: BitsPerComponent,
}

struct JpegRepr {
  data: Data,
  bits_per_component: BitsPerComponent,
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
      Repr::Sampled(s) => s.bits_per_component.as_u8(),
      Repr::Jpeg(j) => j.bits_per_component.as_u8(),
      Repr::Png(p, _) => p.header.bit_depth,
    }
  }
}

struct ImageMetadata {
  /// The size the file stores, which the XObject takes.
  size: (u32, u32),
  orientation: Orientation,
  color_space: ImageColorspace,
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

  fn color_space(&self) -> ImageColorspace {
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
    let hash = data.as_ref().sip_hash();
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
    let hash = data.as_ref().sip_hash();
    let (metadata, invert_cmyk) = jpeg_metadata(data.as_ref())?;

    Ok(Self(Arc::new(ImageRepr {
      inner: Ok(Repr::Jpeg(JpegRepr {
        data,
        bits_per_component: BitsPerComponent::Eight,
        invert_cmyk,
      })),
      metadata,
      sip: hash,
      interpolate,
    })))
  }

  /// Create a new bitmap image from a `.webp` file, or the parse error when its header does not
  /// read.
  pub fn from_webp(data: Data, interpolate: bool) -> Result<Image, String> {
    let hash = data.as_ref().sip_hash();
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
    let mut rgb = Compressor::new();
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
    Self::from_channels(rgb.complete(&row), &alpha, width, height)
  }

  fn from_channels(color_channel: Vec<u8>, alpha: &[u8], width: u32, height: u32) -> Self {
    let alpha_channel: Option<Vec<u8>> = alpha
      .iter()
      .any(|&value| value != 255)
      .then(|| deflate_encode(alpha));
    let hash = stable_hash128(&(width, height, &color_channel, &alpha_channel));
    let metadata = ImageMetadata {
      size: (width, height),
      orientation: Orientation::default(),
      color_space: ImageColorspace::Rgb,
      icc: None,
    };

    Self(Arc::new(ImageRepr {
      inner: Ok(Repr::Sampled(SampledRepr {
        color_channel,
        alpha_channel,
        bits_per_component: BitsPerComponent::Eight,
      })),
      metadata,
      sip: hash,
      interpolate: false,
    }))
  }

  /// The bytes the encoded streams hold.
  pub(crate) fn estimated_bytes(&self) -> usize {
    match &self.0.inner {
      Ok(Repr::Sampled(sampled)) => {
        sampled.color_channel.len()
          + sampled
            .alpha_channel
            .as_ref()
            .map_or(0, |alpha| alpha.len())
      }
      Ok(Repr::Jpeg(jpeg)) => jpeg.data.as_ref().len(),
      Ok(Repr::Png(png, data)) => png.len() + png.palette(data.as_ref()).map_or(0, <[u8]>::len),
      Err(_) => 0,
    }
  }

  /// Return the size of the image.
  pub fn size(&self) -> (u32, u32) {
    self.0.size()
  }

  /// Where the stored pixels go in the upright picture.
  pub(crate) fn orientation(&self) -> Orientation {
    self.0.metadata.orientation
  }

  fn color_space(&self) -> ImageColorspace {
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
          .supports_icc(ic.metadata())
      })
      .map(|ic| sc.register_cacheable(ICCBasedColorSpace(ic)));

    if self.0.interpolate {
      sc.register_validation_error(ValidationError::ImageInterpolation);
    }

    let cs = {
      let cs = match self.color_space() {
        ImageColorspace::Rgb => rgb::color_space(sc.serialize_settings().no_device_cs()).into(),
        ImageColorspace::Luma => luma::color_space(sc.serialize_settings().no_device_cs()).into(),
        // A device-independent PDF, such as PDF/A, needs a CMYK profile no image is given.
        ImageColorspace::Cmyk => {
          if sc.serialize_settings().no_device_cs() {
            sc.register_validation_error(ValidationError::MissingCMYKProfile);
          }

          DeviceColorSpace::Cmyk.into()
        }
      };

      sc.register_colorspace(cs)
    };

    let repr = match &self.0.inner {
      Ok(repr) => repr,
      Err(error) => {
        sc.image_error
          .get_or_insert(WriterError::Image(error.clone()));
        return;
      }
    };

    let alpha_mask = match repr {
      Repr::Sampled(sampled) => {
        sampled.alpha_channel.as_ref().map(|mask_data| {
          let soft_mask_id = sc.new_ref();
          let mut chunk = sc.new_chunk();

          let mut s_mask = chunk.image_xobject(soft_mask_id, &[]);
          s_mask.filter(Filter::FlateDecode);
          s_mask.width(self.size().0 as i32);
          s_mask.height(self.size().1 as i32);
          s_mask.pair(
            Name(b"ColorSpace"),
            // Mask color space must be device gray -- see Table 145.
            DEVICE_GRAY.to_pdf_name(),
          );

          if self.0.interpolate {
            s_mask.interpolate(true);
          }

          s_mask.bits_per_component(repr.bits_per_component() as i32);
          s_mask.finish();
          sc.output.stream(chunk, mask_data);
          soft_mask_id
        })
      }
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

    if let Repr::Png(png, data) = repr
      && let Some(palette) = png.palette(data.as_ref())
    {
      set_indexed_colorspace(icc_ref, cs, palette, image_x_object.deref_mut());
    } else if let Some(icc_ref) = icc_ref {
      image_x_object.pair(Name(b"ColorSpace"), icc_ref);
    } else {
      cs.write(image_x_object.deref_mut().insert(Name(b"ColorSpace")));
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
        image_x_object.decode([1.0, 0.0].repeat(self.color_space().num_components() as usize));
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
      .and_then(|profile| get_icc_profile_type(&profile, color_space)),
  })
}

fn png_color_space(color_type: ColorType) -> ImageColorspace {
  match color_type {
    ColorType::Grayscale | ColorType::GrayscaleAlpha => ImageColorspace::Luma,
    ColorType::Rgb | ColorType::Rgba | ColorType::Indexed => ImageColorspace::Rgb,
  }
}

fn decode_png(data: Data) -> Result<Repr, String> {
  if let Some(png) = PngData::new(data.as_ref()) {
    return Ok(Repr::Png(png, data));
  }

  let mut reader = PngReader::new(data.as_ref()).map_err(|error| error.to_string())?;
  if reader.header.bit_depth == 16 {
    return read_16_bit(&mut reader).map_err(|error| error.to_string());
  }

  let mut pixels = reader.read_rgba().map_err(|error| error.to_string())?;
  let color = if png_color_space(reader.header.color_type) == ImageColorspace::Luma {
    // Each gray level is repeated in the three color channels.
    let count = pixels.len() / 4;
    for pixel in 0..count {
      pixels[pixel * 2] = pixels[pixel * 4];
      pixels[pixel * 2 + 1] = pixels[pixel * 4 + 3];
    }
    pixels.truncate(count * 2);
    ColorType::GrayscaleAlpha
  } else {
    ColorType::Rgba
  };

  Ok(Repr::sampled(pixels, color, BitsPerComponent::Eight))
}

/// The pixels of a PNG with 16-bit samples, which a PDF stores as they are.
fn read_16_bit(reader: &mut PngReader<'_>) -> Result<Repr, DecodeFailure> {
  let width = reader.size().0 as usize;
  let has_alpha = reader.has_alpha();
  let color = match png_color_space(reader.header.color_type) {
    ImageColorspace::Luma if has_alpha => ColorType::GrayscaleAlpha,
    ImageColorspace::Luma => ColorType::Grayscale,
    _ if has_alpha => ColorType::Rgba,
    _ => ColorType::Rgb,
  };
  let (source, stride) = (
    reader.header.color_type.channels() * 2,
    color.channels() * 2,
  );
  let colors = reader.colors();
  let mut pixels = vec![u8::MAX; reader.frame_pixels()? * stride];

  reader.read_rows(&mut |row| {
    let first = row.y * width + row.x;

    for (index, samples) in row.samples.chunks_exact(source).enumerate() {
      let pixel = &mut pixels[(first + index * row.step) * stride..][..stride];

      pixel[..source].copy_from_slice(samples);
      if colors.is_transparent(samples) {
        pixel[source..].fill(0);
      }
    }
  })?;
  Ok(Repr::sampled(pixels, color, BitsPerComponent::Sixteen))
}

fn set_indexed_colorspace(
  icc_ref: Option<Ref>,
  base: MaybeDeviceColorSpace,
  palette: &[u8],
  target: &mut Dict,
) {
  let mut color_space = target.insert(Name(b"ColorSpace")).array();
  color_space.item(Name(b"Indexed"));

  if let Some(icc_ref) = icc_ref {
    color_space.item(icc_ref);
  } else {
    base.write(color_space.push());
  }

  color_space.item((palette.len() / 3 - 1) as i32);
  color_space.item(Str(palette));
  color_space.finish();
}

fn jpeg_metadata(data: &[u8]) -> Result<(ImageMetadata, bool), String> {
  let header = JpegHeader::read(data)?;
  let color_space = match header.components {
    1 => ImageColorspace::Luma,
    3 => ImageColorspace::Rgb,
    4 => ImageColorspace::Cmyk,
    _ => return Err("image has an unknown color space".to_string()),
  };

  Ok((
    ImageMetadata {
      size: header.size,
      orientation: Orientation::read(data),
      color_space,
      icc: header
        .icc_profile
        .and_then(|profile| get_icc_profile_type(&profile, color_space)),
    },
    color_space == ImageColorspace::Cmyk,
  ))
}

fn webp_metadata(data: &[u8]) -> Result<ImageMetadata, String> {
  let decoder = WebpReader::new(data).map_err(|e| e.to_string())?;
  let size = decoder.size();
  let color_space = ImageColorspace::Rgb;
  let icc = decoder
    .icc_profile
    .and_then(|d| get_icc_profile_type(d, color_space));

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
  Ok(Repr::sampled(
    first_frame,
    ColorType::Rgba,
    BitsPerComponent::Eight,
  ))
}

impl Repr {
  fn sampled(mut pixels: Vec<u8>, color: ColorType, bits_per_component: BitsPerComponent) -> Self {
    let alpha_channel = if matches!(color, ColorType::Rgba | ColorType::GrayscaleAlpha) {
      let sample = usize::from(bits_per_component.as_u8() / 8);
      let stride = color.channels() * sample;
      let colors = stride - sample;
      let mut alpha = Vec::with_capacity(pixels.len() / stride * sample);
      let mut dest = 0;
      // The destination can only trail the next unread pixel.
      for start in (0..pixels.len()).step_by(stride) {
        alpha.extend_from_slice(&pixels[start + colors..start + stride]);
        pixels.copy_within(start..start + colors, dest);
        dest += colors;
      }
      pixels.truncate(dest);
      (bits_per_component == BitsPerComponent::Sixteen || alpha.iter().any(|&a| a != 255))
        .then(|| deflate_encode(&alpha))
    } else {
      None
    };
    Self::Sampled(SampledRepr {
      color_channel: deflate_encode(&pixels),
      alpha_channel,
      bits_per_component,
    })
  }
}

fn get_icc_profile_type(data: &[u8], color_space: ImageColorspace) -> Option<ICCProfile> {
  ICCProfile::new(data, color_space.num_components())
}

#[cfg(test)]
mod tests {
  use super::{BitsPerComponent, ColorType, Image, Repr, deflate_encode};
  use std::sync::Arc;

  #[test]
  fn split_samples_preserves_channel_order_and_depth() {
    for (color, depth, input, pixels, alpha) in [
      (
        ColorType::Rgba,
        BitsPerComponent::Eight,
        &[1, 2, 3, 4, 5, 6, 7, 8][..],
        &[1, 2, 3, 5, 6, 7][..],
        &[4, 8][..],
      ),
      (
        ColorType::GrayscaleAlpha,
        BitsPerComponent::Eight,
        &[1, 255, 2, 255],
        &[1, 2],
        &[],
      ),
      (
        ColorType::GrayscaleAlpha,
        BitsPerComponent::Sixteen,
        &[1, 2, 3, 4, 5, 6, 7, 8],
        &[1, 2, 5, 6],
        &[3, 4, 7, 8],
      ),
      (
        ColorType::Rgba,
        BitsPerComponent::Sixteen,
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
