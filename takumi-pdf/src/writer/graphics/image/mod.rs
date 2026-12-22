//! Bitmap images: JPEG bytes embedded as they came, the IDAT data of a non-interlaced
//! grayscale, RGB, or indexed PNG passed through, other PNGs and WebP decoded, and raw RGBA.

mod png;

use std::{
  borrow::Cow,
  fmt::{Debug, Formatter},
  hash::{Hash, Hasher},
  iter::once,
  ops::DerefMut,
  sync::Arc,
};

use pdf_writer::{Dict, Finish, Name, Ref, Str};
use takumi_core::resources::{
  deflate::Deflating,
  image::DecodeFailure,
  png_reader::{ColorType, Header, PngReader},
};
use zune_jpeg::{
  JpegDecoder,
  zune_core::{bytestream::ZCursor, colorspace::ColorSpace},
};

#[cfg(feature = "zlib")]
use crate::writer::stream::deflate_encode;
#[cfg(not(feature = "zlib"))]
use crate::writer::stream::deflated;
use crate::writer::{
  Data,
  chunk_container::{ChunkContainer, StreamChunk},
  configure::ValidationError,
  error::WriterError,
  graphics::{
    color::{DEVICE_GRAY, DeviceColorSpace, luma, rgb},
    icc::{GenericICCProfile, ICCBasedColorSpace, ICCProfile},
  },
  serialize::{MaybeDeviceColorSpace, SerializeContext},
  stream::FilterStream,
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

impl TryFrom<ColorSpace> for ImageColorspace {
  type Error = ();

  fn try_from(value: ColorSpace) -> Result<Self, Self::Error> {
    match value {
      ColorSpace::RGB => Ok(ImageColorspace::Rgb),
      ColorSpace::RGBA => Ok(ImageColorspace::Rgb),
      ColorSpace::YCbCr => Ok(ImageColorspace::Rgb),
      ColorSpace::Luma => Ok(ImageColorspace::Luma),
      ColorSpace::LumaA => Ok(ImageColorspace::Luma),
      ColorSpace::YCCK => Ok(ImageColorspace::Cmyk),
      ColorSpace::CMYK => Ok(ImageColorspace::Cmyk),
      _ => Err(()),
    }
  }
}

struct SampledRepr {
  color_channel: Arc<[u8]>,
  alpha_channel: Option<Arc<[u8]>>,
  bits_per_component: BitsPerComponent,
}

struct JpegRepr {
  data: Data,
  bits_per_component: BitsPerComponent,
  invert_cmyk: bool,
}

/// A PNG whose IDAT stream is embedded verbatim, without a decode round trip.
struct PngRepr {
  data: Vec<u8>,
  header: Header,
  palette: Option<Vec<u8>>,
}

enum Repr {
  Sampled(SampledRepr),
  Jpeg(JpegRepr),
  Png(PngRepr),
}

impl Repr {
  fn bits_per_component(&self) -> u8 {
    match self {
      Repr::Sampled(s) => s.bits_per_component.as_u8(),
      Repr::Jpeg(j) => j.bits_per_component.as_u8(),
      Repr::Png(p) => p.header.bit_depth,
    }
  }
}

struct ImageMetadata {
  size: (u32, u32),
  color_space: ImageColorspace,
  has_alpha: bool,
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
    let hash = data.as_ref().sip_hash();
    let metadata = png_metadata(data.as_ref())?;

    Ok(Self(Arc::new(ImageRepr {
      inner: decode_png(data.as_ref()),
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

  /// Create a new RGB image from straight 8-bit RGB bytes and their alpha channel, as
  /// [`Self::from_rgba8`] does from interleaved pixels: the alpha stream is left out when every
  /// pixel is opaque, and the image still counts as having alpha.
  pub(crate) fn from_rgb8_and_alpha(rgb: &[u8], alpha: &[u8], width: u32, height: u32) -> Self {
    let color_channel = channel(Cow::Borrowed(rgb));
    let alpha_channel = alpha
      .iter()
      .any(|&value| value != 255)
      .then(|| channel(Cow::Borrowed(alpha)));
    let hash = stable_hash128(&(width, height, &color_channel, &alpha_channel));
    let metadata = ImageMetadata {
      has_alpha: true,
      size: (width, height),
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

  /// Create a new RGB image from raw RGBA pixels.
  pub fn from_rgba8(data: Vec<u8>, width: u32, height: u32) -> Self {
    let hash = data.sip_hash();
    let metadata = ImageMetadata {
      has_alpha: true,
      size: (width, height),
      color_space: ImageColorspace::Rgb,
      icc: None,
    };

    let (color_channel, alpha_channel, bits_per_component) =
      handle_u8_image(&data, ColorSpace::RGBA);

    Self(Arc::new(ImageRepr {
      inner: Ok(Repr::Sampled(SampledRepr {
        color_channel: color_channel.into(),
        alpha_channel: alpha_channel.map(Into::into),
        bits_per_component,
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
      Ok(Repr::Png(png)) => png.data.len() + png.palette.as_ref().map_or(0, Vec::len),
      Err(_) => 0,
    }
  }

  /// Return the size of the image.
  pub fn size(&self) -> (u32, u32) {
    self.0.size()
  }

  fn icc(&self) -> Option<GenericICCProfile> {
    self.0.icc()
  }

  fn color_space(&self) -> ImageColorspace {
    self.0.color_space()
  }

  pub(crate) fn serialize(
    self,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
    root_ref: Ref,
  ) {
    let soft_mask_id = self.0.metadata.has_alpha.then(|| sc.new_ref());

    let icc_ref = self.icc().and_then(|ic| {
      if sc
        .serialize_settings()
        .pdf_version()
        .supports_icc(ic.metadata())
        && self.color_space().matches_icc_profile(&ic)
      {
        let ref_ = match ic {
          GenericICCProfile::Luma(l) => {
            sc.register_cacheable(chunk_container, ICCBasedColorSpace(l))
          }
          GenericICCProfile::Rgb(r) => {
            sc.register_cacheable(chunk_container, ICCBasedColorSpace(r))
          }
          GenericICCProfile::Cmyk(c) => {
            sc.register_cacheable(chunk_container, ICCBasedColorSpace(c))
          }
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
        ImageColorspace::Rgb => rgb::color_space(sc.serialize_settings().no_device_cs).into(),
        ImageColorspace::Luma => luma::color_space(sc.serialize_settings().no_device_cs).into(),
        // A device-independent PDF, such as PDF/A, needs a CMYK profile no image is given.
        ImageColorspace::Cmyk => {
          if sc.serialize_settings().no_device_cs {
            sc.register_validation_error(ValidationError::MissingCMYKProfile);
          }

          DeviceColorSpace::Cmyk.into()
        }
      };

      sc.register_colorspace(chunk_container, cs)
    };

    let location = sc.location;

    let repr = match &self.0.inner {
      Ok(repr) => repr,
      Err(error) => {
        chunk_container.streams.images.push(Err(WriterError::Image(
          self.clone(),
          location,
          error.clone(),
        )));
        return;
      }
    };

    let (channels, soft_mask_id) = match repr {
      Repr::Sampled(sampled) => {
        let mask = sampled.alpha_channel.as_ref().zip(soft_mask_id);

        (
          Deflating::all(
            once(&sampled.color_channel)
              .chain(mask.map(|(alpha, _)| alpha))
              .map(deflated_channel),
          ),
          mask.map(|(_, soft_mask_id)| soft_mask_id),
        )
      }
      Repr::Jpeg(_) | Repr::Png(_) => (Deflating::ready(Vec::new()), None),
    };
    let refs = soft_mask_id.into_iter().chain([root_ref]).collect();
    let image = self;

    let chunk = StreamChunk::write(sc, refs, channels, move |chunk, channels| {
      let Ok(repr) = &image.0.inner else {
        return;
      };
      let (width, height) = image.size();
      let mut channels = channels.iter();
      let color_channel = channels.next();

      let alpha_mask = soft_mask_id
        .zip(channels.next())
        .map(|(soft_mask_id, mask_data)| {
          let mask_stream = FilterStream::new_from_deflated(mask_data);
          let mut s_mask = chunk.image_xobject(soft_mask_id, mask_stream.encoded_data());
          mask_stream.write_filters(s_mask.deref_mut().deref_mut());
          s_mask.width(width as i32);
          s_mask.height(height as i32);
          s_mask.pair(
            Name(b"ColorSpace"),
            // Mask color space must be device gray -- see Table 145.
            DEVICE_GRAY.to_pdf_name(),
          );

          if image.0.interpolate {
            s_mask.interpolate(true);
          }

          s_mask.bits_per_component(repr.bits_per_component() as i32);
          soft_mask_id
        });

      let filter_stream = match (repr, color_channel) {
        (Repr::Sampled(_), Some(color_channel)) => FilterStream::new_from_deflated(color_channel),
        (Repr::Sampled(_), None) => return,
        (Repr::Jpeg(j), _) => FilterStream::new_from_jpeg_data(j.data.as_ref()),
        (Repr::Png(p), _) => FilterStream::new_from_png_data(
          p.data.as_ref(),
          p.header.color_type.channels() as i32,
          i32::from(p.header.bit_depth),
          width as i32,
        ),
      };

      let mut image_x_object = chunk.image_xobject(root_ref, filter_stream.encoded_data());
      filter_stream.write_filters(image_x_object.deref_mut().deref_mut());
      image_x_object.width(width as i32);
      image_x_object.height(height as i32);

      if let Repr::Png(PngRepr {
        header: Header {
          color_type: ColorType::Indexed,
          ..
        },
        palette: Some(palette),
        ..
      }) = repr
      {
        set_indexed_colorspace(icc_ref, cs, palette, image_x_object.deref_mut());
      } else if let Some(icc_ref) = icc_ref {
        image_x_object.pair(Name(b"ColorSpace"), icc_ref);
      } else {
        cs.write(image_x_object.deref_mut().insert(Name(b"ColorSpace")));
      }

      if image.0.interpolate {
        image_x_object.interpolate(true);
      }

      // Photoshop CMYK images need to be inverted, see
      // https://github.com/sile-typesetter/libtexpdf/blob/1891bee5e0b73165e4a259f910d3ea3fe1df0b42/jpegimage.c#L25-L51
      // I'm not sure if this applies to all JPEG CMYK images out there, but for now we just
      // always do it. In libtexpdf, they only seem to do it if they can find the Adobe APP
      // marker.
      if let Repr::Jpeg(j) = repr
        && j.invert_cmyk
      {
        image_x_object.decode([1.0, 0.0].repeat(image.color_space().num_components() as usize));
      }

      image_x_object.bits_per_component(repr.bits_per_component() as i32);
      if let Some(soft_mask_id) = alpha_mask {
        image_x_object.s_mask(soft_mask_id);
      }
      image_x_object.finish();
    });

    chunk_container.streams.images.push(Ok(chunk));
  }
}

fn png_metadata(data: &[u8]) -> Result<ImageMetadata, String> {
  let reader = PngReader::new(data).map_err(|error| error.to_string())?;
  let color_space = png_color_space(reader.header.color_type);

  Ok(ImageMetadata {
    has_alpha: reader.has_alpha(),
    size: reader.size(),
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

fn decode_png(data: &[u8]) -> Result<Repr, String> {
  if let Some(png_data) = png::PngData::new(data) {
    return Ok(Repr::Png(PngRepr {
      data: png_data.idat,
      header: png_data.header,
      palette: png_data.palette,
    }));
  }

  let mut reader = PngReader::new(data).map_err(|error| error.to_string())?;
  let (color_channel, alpha_channel, bits_per_component) = if reader.header.bit_depth == 16 {
    decode_png_16(&mut reader)
  } else {
    reader.read_rgba().map(|rgba| {
      if png_color_space(reader.header.color_type) == ImageColorspace::Rgb {
        return handle_u8_image(&rgba, ColorSpace::RGBA);
      }

      let luma: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[gray, .., alpha]| [gray, alpha])
        .collect();

      handle_u8_image(&luma, ColorSpace::LumaA)
    })
  }
  .map_err(|error| error.to_string())?;

  Ok(Repr::Sampled(SampledRepr {
    color_channel: color_channel.into(),
    alpha_channel: alpha_channel.map(Into::into),
    bits_per_component,
  }))
}

/// The channels of a PNG with 16-bit samples, which a PDF stores as they are.
fn decode_png_16(reader: &mut PngReader<'_>) -> Result<Channels, DecodeFailure> {
  let (width, height) = reader.size();
  let pixels = width as usize * height as usize;
  let color_type = reader.header.color_type;
  let color_bytes = if png_color_space(color_type) == ImageColorspace::Rgb {
    6
  } else {
    2
  };
  let colors = reader.colors();
  let mut color = vec![0; pixels * color_bytes];
  let mut alpha = vec![0; if reader.has_alpha() { pixels * 2 } else { 0 }];

  reader.read_rows(&mut |row| {
    let start = row.y * width as usize + row.x;

    for (index, samples) in row
      .samples
      .chunks_exact(color_type.channels() * 2)
      .enumerate()
    {
      let pixel = start + index * row.step;
      let (samples, own_alpha) = samples.split_at(color_bytes);

      color[pixel * color_bytes..][..color_bytes].copy_from_slice(samples);
      if let Some(alpha) = alpha.get_mut(pixel * 2..pixel * 2 + 2) {
        alpha.copy_from_slice(if !own_alpha.is_empty() {
          own_alpha
        } else if colors.is_transparent(samples) {
          &[0, 0]
        } else {
          &[255, 255]
        });
      }
    }
  })?;

  Ok((
    channel(Cow::Owned(color)),
    (!alpha.is_empty()).then(|| channel(Cow::Owned(alpha))),
    BitsPerComponent::Sixteen,
  ))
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
  let mut decoder = JpegDecoder::new(ZCursor::new(data));
  decoder
    .decode_headers()
    .map_err(|e| e.to_string().to_ascii_lowercase())?;

  let size = {
    let dimensions = decoder
      .dimensions()
      .ok_or("failed to read image dimensions".to_string())?;
    (dimensions.0 as u32, dimensions.1 as u32)
  };

  let input_color_space = decoder
    .input_colorspace()
    .ok_or("failed to read image colorspace".to_string())?;
  if !matches!(
    input_color_space,
    ColorSpace::Luma | ColorSpace::YCbCr | ColorSpace::RGB | ColorSpace::CMYK | ColorSpace::YCCK
  ) {
    return Err("image has an unknown color space".to_string());
  }

  let image_color_space: ImageColorspace = input_color_space
    .try_into()
    .map_err(|()| "failed to read image colorspace".to_string())?;
  let invert_cmyk = matches!(input_color_space, ColorSpace::YCCK | ColorSpace::CMYK);

  let icc = decoder
    .icc_profile()
    .and_then(|d| get_icc_profile_type(&d, image_color_space));

  Ok((
    ImageMetadata {
      has_alpha: false,
      size,
      color_space: image_color_space,
      icc,
    },
    invert_cmyk,
  ))
}

fn webp_metadata(data: &[u8]) -> Result<ImageMetadata, String> {
  let mut decoder = image_webp::WebPDecoder::new(std::io::Cursor::new(data))
    .map_err(|e| e.to_string().to_ascii_lowercase())?;
  let size = decoder.dimensions();
  let color_space = ImageColorspace::Rgb;
  let icc = decoder
    .icc_profile()
    .map_err(|e| e.to_string().to_ascii_lowercase())?
    .and_then(|d| get_icc_profile_type(&d, color_space));

  Ok(ImageMetadata {
    has_alpha: decoder.has_alpha(),
    size,
    color_space,
    icc,
  })
}

fn decode_webp(data: Data) -> Result<Repr, String> {
  let mut decoder = image_webp::WebPDecoder::new(std::io::Cursor::new(data.as_ref()))
    .map_err(|e| e.to_string().to_ascii_lowercase())?;
  let mut first_frame = vec![0; decoder.output_buffer_size().ok_or("image is too large")?];
  decoder
    .read_image(&mut first_frame)
    .map_err(|e| e.to_string().to_ascii_lowercase())?;

  let color_space = if decoder.has_alpha() {
    ColorSpace::RGBA
  } else {
    ColorSpace::RGB
  };

  let (color_channel, alpha_channel, bits_per_component) =
    handle_u8_image(&first_frame, color_space);

  Ok(Repr::Sampled(SampledRepr {
    color_channel: color_channel.into(),
    alpha_channel: alpha_channel.map(Into::into),
    bits_per_component,
  }))
}

/// An image channel as the image keeps it: deflated at once in a build with `zlib`, so a render
/// cache holds it deflated, and otherwise as it is, for the host to deflate as the image is
/// written.
fn channel(data: Cow<'_, [u8]>) -> Arc<[u8]> {
  #[cfg(feature = "zlib")]
  return deflate_encode(&data).into();

  #[cfg(not(feature = "zlib"))]
  data.into_owned().into()
}

/// The zlib stream of a channel [`channel`] kept.
fn deflated_channel(channel: &Arc<[u8]>) -> Deflating<Arc<[u8]>> {
  #[cfg(feature = "zlib")]
  return Deflating::ready(Arc::clone(channel));

  #[cfg(not(feature = "zlib"))]
  deflated(Cow::Borrowed(channel)).map(Arc::from)
}

/// An image's color samples, its alpha samples if any are not opaque, and their size.
type Channels = (Arc<[u8]>, Option<Arc<[u8]>>, BitsPerComponent);

fn handle_u8_image(data: &[u8], cs: ColorSpace) -> Channels {
  let mut alphas = if cs.has_alpha() {
    Vec::with_capacity(data.len() / cs.num_components())
  } else {
    Vec::new()
  };

  let color_channel = match cs {
    ColorSpace::RGB => channel(Cow::Borrowed(data)),
    ColorSpace::RGBA => {
      let mut buf = Vec::with_capacity(data.len() * 3 / 4);
      data.chunks_exact(4).for_each(|data| {
        buf.extend_from_slice(&data[0..3]);
        alphas.push(data[3]);
      });
      channel(Cow::Owned(buf))
    }
    ColorSpace::Luma => channel(Cow::Borrowed(data)),
    ColorSpace::LumaA => {
      let mut buf = Vec::with_capacity(data.len() / 2);
      data.chunks_exact(2).for_each(|data| {
        buf.push(data[0]);
        alphas.push(data[1]);
      });
      channel(Cow::Owned(buf))
    }
    // The decoders here hand over only RGB, RGBA, luma, and luma with alpha, so any other space
    // is kept whole.
    _ => channel(Cow::Borrowed(data)),
  };

  let alpha_channel = if !alphas.is_empty() && alphas.iter().any(|v| *v != 255) {
    Some(channel(Cow::Owned(alphas)))
  } else {
    None
  };

  (color_channel, alpha_channel, BitsPerComponent::Eight)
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
  fn invalid_jpeg_image() {
    let e = Image::from_jpeg(Arc::new(b"dfngiudfg".to_vec()).into(), false);
    assert!(e.is_err());
  }
}
