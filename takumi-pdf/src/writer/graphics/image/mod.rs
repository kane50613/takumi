//! Bitmap images: JPEG bytes embedded as they came, the IDAT data of a non-interlaced
//! grayscale, RGB, or indexed PNG passed through, other PNGs and WebP decoded, and raw RGBA.

mod jpeg;
mod png;

use self::{jpeg::JpegHeader, png::PngData};
use std::{
  fmt::{Debug, Formatter},
  hash::{Hash, Hasher},
  io::Cursor,
  ops::DerefMut,
  sync::Arc,
};

use ::png::{BitDepth, ColorType, Transformations};
use pdf_writer::{Dict, Filter, Finish, Name, Ref, Str};
use takumi_core::resources::{image::Orientation, webp_reader::WebpReader};

use crate::writer::{
  Data,
  configure::ValidationError,
  error::WriterError,
  graphics::{
    color::{DEVICE_GRAY, DeviceColorSpace, luma, rgb},
    icc::{GenericICCProfile, ICCBasedColorSpace, ICCProfile},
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

  fn matches_icc_profile(&self, profile: &GenericICCProfile) -> bool {
    match self {
      ImageColorspace::Rgb => matches!(profile, GenericICCProfile::Rgb(_)),
      ImageColorspace::Luma => matches!(profile, GenericICCProfile::Luma(_)),
      ImageColorspace::Cmyk => matches!(profile, GenericICCProfile::Cmyk(_)),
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
  Png(PngData),
}

impl Repr {
  fn bits_per_component(&self) -> u8 {
    match self {
      Repr::Sampled(s) => s.bits_per_component.as_u8(),
      Repr::Jpeg(j) => j.bits_per_component.as_u8(),
      Repr::Png(p) => p.bit_depth as u8,
    }
  }
}

struct ImageMetadata {
  /// The size the file stores, which the XObject takes.
  size: (u32, u32),
  orientation: Orientation,
  color_space: ImageColorspace,
  icc: Option<GenericICCProfile>,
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

  fn icc(&self) -> Option<GenericICCProfile> {
    self.metadata.icc.clone()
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
      Ok(Repr::Png(png)) => png.len() + png.palette().map_or(0, <[u8]>::len),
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

  fn icc(&self) -> Option<GenericICCProfile> {
    self.0.icc()
  }

  fn color_space(&self) -> ImageColorspace {
    self.0.color_space()
  }
}

impl Cacheable for Image {
  fn serialize(self, sc: &mut SerializeContext, root_ref: Ref) {
    let icc_ref = self.icc().and_then(|ic| {
      if sc
        .serialize_settings()
        .pdf_version()
        .supports_icc(ic.metadata())
        && self.color_space().matches_icc_profile(&ic)
      {
        let ref_ = match ic {
          GenericICCProfile::Luma(l) => sc.register_cacheable(ICCBasedColorSpace(l)),
          GenericICCProfile::Rgb(r) => sc.register_cacheable(ICCBasedColorSpace(r)),
          GenericICCProfile::Cmyk(c) => sc.register_cacheable(ICCBasedColorSpace(c)),
        };

        Some(ref_)
      } else {
        // Don't embed ICC profiles from images if the current
        // PDF version does not support it.
        None
      }
    });

    if self.0.interpolate {
      sc.register_validation_error(ValidationError::ImageInterpolation(sc.location));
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

    let location = sc.location;

    let repr = match &self.0.inner {
      Ok(repr) => repr,
      Err(error) => {
        sc.image_error
          .get_or_insert(WriterError::Image(self.clone(), location, error.clone()));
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
      Repr::Jpeg(_) | Repr::Png(_) => None,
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
      Repr::Png(p) => {
        image_x_object.filter(Filter::FlateDecode);
        let mut params = image_x_object.insert(Name(b"DecodeParms")).dict();
        params
          .pair(Name(b"Predictor"), 15)
          .pair(Name(b"Colors"), p.color_type.samples() as i32)
          .pair(Name(b"BitsPerComponent"), p.bit_depth as i32)
          .pair(Name(b"Columns"), self.size().0 as i32);
      }
    }
    image_x_object.width(self.size().0 as i32);
    image_x_object.height(self.size().1 as i32);

    if let Repr::Png(png) = repr
      && let Some(palette) = png.palette()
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
      Repr::Png(png) => sc.output.parts(chunk, png.len(), &mut png.parts()),
    }
  }
}

const PNG_TRANSFORMATIONS: Transformations = Transformations::EXPAND;

fn png_metadata(data: &[u8], orientation: Orientation) -> Result<ImageMetadata, String> {
  let cursor = Cursor::new(data);
  let mut decoder = ::png::Decoder::new(cursor);
  decoder.set_transformations(PNG_TRANSFORMATIONS);
  let reader = decoder
    .read_info()
    .map_err(|e| e.to_string().to_ascii_lowercase())?;
  let info = reader.info();

  let size = (info.width, info.height);
  let (color_type, _) = reader.output_color_type();

  let image_color_space = match color_type {
    ColorType::Grayscale => ImageColorspace::Luma,
    ColorType::GrayscaleAlpha => ImageColorspace::Luma,
    ColorType::Rgb => ImageColorspace::Rgb,
    ColorType::Rgba => ImageColorspace::Rgb,
    ColorType::Indexed => {
      return Err("image uses an indexed color space, which is unsupported".to_string());
    }
  };
  let icc = info
    .icc_profile
    .as_ref()
    .and_then(|i| get_icc_profile_type(i, image_color_space));

  Ok(ImageMetadata {
    size,
    orientation,
    color_space: image_color_space,
    icc,
  })
}

fn decode_png(data: Data) -> Result<Repr, String> {
  if let Some(png) = PngData::new(&data) {
    return Ok(Repr::Png(png));
  }
  let cursor = Cursor::new(data.as_ref());
  let mut decoder = ::png::Decoder::new(cursor);
  decoder.set_transformations(PNG_TRANSFORMATIONS);
  let mut reader = decoder
    .read_info()
    .map_err(|e| e.to_string().to_ascii_lowercase())?;

  let mut img_data = vec![0; reader.output_buffer_size().ok_or("image is too large")?];
  let _ = reader
    .next_frame(&mut img_data)
    .map_err(|e| e.to_string())?;
  let (color_type, bit_depth) = reader.output_color_type();

  let (color_channel, alpha_channel, bits_per_component) = match bit_depth {
    BitDepth::Eight => handle_u8_image(&img_data, color_type),
    BitDepth::Sixteen => handle_u16_image(&img_data, color_type),
    _ => return Err("image has an unsupported bit-depth".to_string()),
  };

  Ok(Repr::Sampled(SampledRepr {
    color_channel,
    alpha_channel,
    bits_per_component,
  }))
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
  let (color_channel, alpha_channel, bits_per_component) =
    handle_u8_image(&first_frame, ColorType::Rgba);

  Ok(Repr::Sampled(SampledRepr {
    color_channel,
    alpha_channel,
    bits_per_component,
  }))
}

fn handle_u8_image(
  data: &[u8],
  color_type: ColorType,
) -> (Vec<u8>, Option<Vec<u8>>, BitsPerComponent) {
  let mut alphas = if matches!(color_type, ColorType::Rgba | ColorType::GrayscaleAlpha) {
    Vec::with_capacity(data.len() / color_type.samples())
  } else {
    Vec::new()
  };

  let color_channel = match color_type {
    ColorType::Rgb => deflate_encode(data),
    ColorType::Rgba => {
      let mut buf = Vec::with_capacity(data.len() * 3 / 4);
      data.chunks_exact(4).for_each(|data| {
        buf.extend_from_slice(&data[0..3]);
        alphas.push(data[3]);
      });
      deflate_encode(&buf)
    }
    ColorType::Grayscale => deflate_encode(data),
    ColorType::GrayscaleAlpha => {
      let mut buf = Vec::with_capacity(data.len() / 2);
      data.chunks_exact(2).for_each(|data| {
        buf.push(data[0]);
        alphas.push(data[1]);
      });
      deflate_encode(&buf)
    }
    // The decoders expand a palette before it gets here.
    ColorType::Indexed => deflate_encode(data),
  };

  let alpha_channel = if !alphas.is_empty() && alphas.iter().any(|v| *v != 255) {
    Some(deflate_encode(&alphas))
  } else {
    None
  };

  (color_channel, alpha_channel, BitsPerComponent::Eight)
}

fn handle_u16_image(
  data: &[u8],
  color_type: ColorType,
) -> (Vec<u8>, Option<Vec<u8>>, BitsPerComponent) {
  let mut alphas = if matches!(color_type, ColorType::Rgba | ColorType::GrayscaleAlpha) {
    Vec::with_capacity(data.len() / color_type.samples())
  } else {
    Vec::new()
  };

  let encoded_image = match color_type {
    ColorType::Rgb => deflate_encode(data),
    ColorType::Rgba => {
      let mut buf = Vec::with_capacity(data.len() * 3 / 4);
      data.chunks_exact(8).for_each(|data| {
        buf.extend_from_slice(&data[0..6]);
        alphas.extend_from_slice(&data[6..]);
      });
      deflate_encode(&buf)
    }
    ColorType::Grayscale => deflate_encode(data),
    ColorType::GrayscaleAlpha => {
      let mut buf = Vec::with_capacity(data.len() / 2);
      data.chunks_exact(4).for_each(|data| {
        buf.extend_from_slice(&data[0..2]);
        alphas.extend_from_slice(&data[2..]);
      });
      deflate_encode(&buf)
    }
    // The decoders expand a palette before it gets here.
    ColorType::Indexed => deflate_encode(data),
  };

  let encoded_mask = if !alphas.is_empty() {
    Some(deflate_encode(&alphas))
  } else {
    None
  };

  (encoded_image, encoded_mask, BitsPerComponent::Sixteen)
}

fn get_icc_profile_type(data: &[u8], color_space: ImageColorspace) -> Option<GenericICCProfile> {
  let wrapper = match color_space {
    ImageColorspace::Rgb => GenericICCProfile::Rgb(ICCProfile::new(data)?),
    ImageColorspace::Luma => GenericICCProfile::Luma(ICCProfile::new(data)?),
    ImageColorspace::Cmyk => GenericICCProfile::Cmyk(ICCProfile::new(data)?),
  };

  Some(wrapper)
}

#[cfg(test)]
mod tests {
  use crate::writer::image::Image;
  use std::sync::Arc;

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
