//! Draws arbitrary bytes as an image, at a size and a time its last bytes choose.
#![no_main]

use libfuzzer_sys::fuzz_target;
use takumi::prelude::*;
use takumi_fuzz::render::FONTS;

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

fn crc32(bytes: &[u8]) -> u32 {
  !bytes.iter().fold(!0, |crc, &byte| {
    (0..8).fold(crc ^ u32::from(byte), |crc, _| {
      (crc >> 1) ^ (0xEDB8_8320 * (crc & 1))
    })
  })
}

/// Makes the checksum of every PNG chunk match, so a changed chunk still reaches its reader.
fn repair_png(png: &mut [u8]) {
  let mut rest = &mut png[PNG_SIGNATURE.len()..];

  while let Some((length, chunk)) = rest.split_first_chunk_mut() {
    let end = (u32::from_be_bytes(*length) as usize).saturating_add(4);
    let Some((data, after)) = chunk.split_at_mut_checked(end) else {
      return;
    };
    let Some((checksum, after)) = after.split_first_chunk_mut() else {
      return;
    };

    *checksum = crc32(data).to_be_bytes();
    rest = after;
  }
}

fuzz_target!(|data: &[u8]| {
  let &[.., width, height, time] = data else {
    return;
  };
  let mut data = data.to_vec();

  if data.starts_with(PNG_SIGNATURE) {
    repair_png(&mut data);
  }

  let node = Node::image(data).with_style(
    Style::default()
      .with(StyleDeclaration::width(Length::Px(width.into())))
      .with(StyleDeclaration::height(Length::Px(height.into()))),
  );
  let options = RenderOptions::builder()
    .viewport(Viewport::new((96, 64)))
    .node(node)
    .fonts(&FONTS)
    .time_ms(u64::from(time) * 40)
    .build();

  let _ = takumi::render(options);
});
