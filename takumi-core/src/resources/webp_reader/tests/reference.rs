use std::{mem::MaybeUninit, ptr, slice};

use libwebp_sys::{
  VP8StatusCode, WEBP_CSP_MODE, WebPAnimDecoderDelete, WebPAnimDecoderGetInfo,
  WebPAnimDecoderGetNext, WebPAnimDecoderHasMoreFrames, WebPAnimDecoderNew, WebPAnimInfo,
  WebPConfig, WebPData, WebPDecode, WebPDecodeRGBA, WebPDecoderConfig, WebPEncode, WebPFree,
  WebPMemoryWrite, WebPMemoryWriter, WebPMemoryWriterClear, WebPMemoryWriterInit, WebPPicture,
  WebPPictureFree, WebPPictureImportRGBA, WebPRGBABuffer,
};

pub(super) fn encode_picture(
  rgba: &[u8],
  (width, height): (usize, usize),
  argb: bool,
  set: impl Fn(&mut WebPConfig),
) -> Vec<u8> {
  let mut config = WebPConfig::new().unwrap();
  let mut picture = WebPPicture::new().unwrap();
  let mut writer = MaybeUninit::<WebPMemoryWriter>::uninit();

  config.quality = 60.0;
  set(&mut config);
  assert_eq!(rgba.len(), width * height * 4);
  picture.width = width as i32;
  picture.height = height as i32;
  picture.use_argb = i32::from(argb);
  // SAFETY: `rgba` holds the picture's rows, `writer` is initialized before use and outlives the
  // encoder, and its bytes are copied before they are freed.
  unsafe {
    WebPMemoryWriterInit(writer.as_mut_ptr());
    picture.writer = Some(WebPMemoryWrite);
    picture.custom_ptr = writer.as_mut_ptr().cast();
    assert_ne!(
      WebPPictureImportRGBA(&mut picture, rgba.as_ptr(), width as i32 * 4),
      0
    );
    assert_ne!(WebPEncode(&config, &mut picture), 0);

    let mut writer = writer.assume_init();
    let bytes = slice::from_raw_parts(writer.mem, writer.size).to_vec();

    WebPMemoryWriterClear(&mut writer);
    WebPPictureFree(&mut picture);
    bytes
  }
}

/// The pixels libwebp reads.
pub(super) fn read_by_libwebp(bytes: &[u8]) -> Vec<u8> {
  let (mut width, mut height) = (0, 0);

  // SAFETY: libwebp reads within `bytes`, and its buffer of the size it gives is copied before it
  // is freed.
  unsafe {
    let pixels = WebPDecodeRGBA(bytes.as_ptr(), bytes.len(), &mut width, &mut height);

    assert!(!pixels.is_null());

    let copy = slice::from_raw_parts(pixels, width as usize * height as usize * 4).to_vec();

    WebPFree(pixels.cast());
    copy
  }
}

/// The canvas after each frame, as libwebp draws it.
pub(super) fn animate_by_libwebp(bytes: &[u8]) -> Vec<Vec<u8>> {
  let data = WebPData {
    bytes: bytes.as_ptr(),
    size: bytes.len(),
  };
  let mut frames = Vec::new();

  // SAFETY: `bytes` outlives the decoder, and each canvas is copied before the next is drawn.
  unsafe {
    let decoder = WebPAnimDecoderNew(&data, ptr::null());

    assert!(!decoder.is_null());
    let mut info = MaybeUninit::<WebPAnimInfo>::uninit();
    assert_ne!(WebPAnimDecoderGetInfo(decoder, info.as_mut_ptr()), 0);
    let info = info.assume_init();
    let len = info.canvas_width as usize * info.canvas_height as usize * 4;
    while WebPAnimDecoderHasMoreFrames(decoder) != 0 {
      let (mut canvas, mut time) = (ptr::null_mut(), 0);

      assert_ne!(WebPAnimDecoderGetNext(decoder, &mut canvas, &mut time), 0);
      frames.push(slice::from_raw_parts(canvas, len).to_vec());
    }
    WebPAnimDecoderDelete(decoder);
  }
  frames
}

pub(super) fn scaled(bytes: &[u8], (width, height): (usize, usize)) -> Vec<u8> {
  let mut pixels = vec![0; width * height * 4];
  let mut config = WebPDecoderConfig::new().unwrap();
  config.options.use_scaling = 1;
  config.options.scaled_width = width as i32;
  config.options.scaled_height = height as i32;
  config.output.colorspace = WEBP_CSP_MODE::MODE_RGBA;
  config.output.is_external_memory = 1;
  config.output.u.RGBA = WebPRGBABuffer {
    rgba: pixels.as_mut_ptr(),
    stride: (width * 4) as i32,
    size: pixels.len(),
  };
  // SAFETY: Both slices outlive the call and the external buffer fits the requested image.
  let status = unsafe { WebPDecode(bytes.as_ptr(), bytes.len(), &mut config) };
  assert_eq!(status, VP8StatusCode::VP8_STATUS_OK);
  pixels
}
