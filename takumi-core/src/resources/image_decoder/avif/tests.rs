use super::{Container, Error, Turn, avif_dimensions, decode, decode_avif, rgba::Rgba};
use crate::resources::image_decoder::detect_image_format;

/// Each picture, with the FNV-1a sum of its samples as `dav1d` 1.5.5 decodes them.
const PICTURES: &[(&[u8], u32)] = &[
  (
    include_bytes!("../../../../../assets/images/avif/grid.avif"),
    0xf0ba_7d8c,
  ),
  (
    include_bytes!("../../../../../assets/images/avif/logo-alpha.avif"),
    0x0b67_248c,
  ),
  (
    include_bytes!("../../../../../assets/images/avif/logo-premultiplied.avif"),
    0x309f_7fbf,
  ),
  (
    include_bytes!("../../../../../assets/images/avif/lossless.avif"),
    0xa6f7_82b9,
  ),
  (
    include_bytes!("../../../../../assets/images/avif/matrices.avif"),
    0x009d_89e3,
  ),
  (
    include_bytes!("../../../../../assets/images/avif/photo-420.avif"),
    0x2a83_a2be,
  ),
  (
    include_bytes!("../../../../../assets/images/avif/photo-422-10bit.avif"),
    0x8352_7ce0,
  ),
  (
    include_bytes!("../../../../../assets/images/avif/photo-444-12bit.avif"),
    0xced1_7954,
  ),
  (
    include_bytes!("../../../../../assets/images/avif/photo-gray.avif"),
    0xfd5a_2499,
  ),
  (
    include_bytes!("../../../../../assets/images/avif/text.avif"),
    0x63c4_050f,
  ),
  (
    include_bytes!("../../../../../assets/images/avif/tiles.avif"),
    0xc2c9_be4d,
  ),
  (
    include_bytes!("../../../../../assets/images/avif/turned.avif"),
    0xbba2_65c4,
  ),
];

#[test]
fn samples_are_the_same_as_those_of_dav1d() {
  for (index, &(file, expected)) in PICTURES.iter().enumerate() {
    let container = Container::read(file).expect("a container");
    let item = container.primary().expect("a picture");
    let image = container.image(item, 1 << 20).expect("samples");
    let planes = image.planes[..image.count].iter();
    let samples = planes.flat_map(|plane| (0..plane.height).flat_map(|row| plane.row(row)));
    let sum = samples
      .flat_map(|sample| sample.to_le_bytes())
      .fold(0x811c_9dc5u32, |sum, byte| {
        (sum ^ u32::from(byte)).wrapping_mul(0x0100_0193)
      });
    assert_eq!(sum, expected, "picture {index}");
  }
}

#[test]
fn the_size_in_the_header_is_the_size_of_the_pixels() {
  for (index, (file, _)) in PICTURES.iter().enumerate() {
    let image = decode_avif(file).expect("pixels");
    let size = avif_dimensions(file).expect("a size");
    assert_eq!(size, (image.width(), image.height()), "picture {index}");
  }
}

#[test]
fn files_cut_short_are_errors() {
  let (file, _) = PICTURES[5];
  for length in (0..file.len()).step_by(97) {
    let (file, _) = file.split_at(length);
    assert!(decode_avif(file).is_err(), "{length} bytes");
  }
}

#[test]
fn an_avif_sequence_without_a_still_brand_is_not_detected() {
  let brands = |brands: &[u8]| boxed(b"ftyp", brands);
  assert!(detect_image_format(&brands(b"mif1\0\0\0\0miafavif")).is_some());
  assert!(detect_image_format(&brands(b"avis\0\0\0\0msf1")).is_none());
  assert!(detect_image_format(&brands(b"mif1avif")).is_none());
}

#[test]
fn every_way_to_write_the_size_of_the_first_box_is_detected() {
  let brands = b"mif1\0\0\0\0avif";
  let to_the_end = [&[0; 4][..], b"ftyp", brands].concat();
  let long = [&[0, 0, 0, 1][..], b"ftyp", &28u64.to_be_bytes(), brands].concat();
  let too_short = [&[0, 0, 0, 1][..], b"ftyp", &24u64.to_be_bytes(), brands].concat();
  assert!(detect_image_format(&to_the_end).is_some());
  assert!(detect_image_format(&long).is_some());
  assert!(detect_image_format(&too_short).is_none());
}

#[test]
fn a_crop_outside_the_picture_is_an_error() {
  let turn = |rectangle| {
    let picture = Rgba {
      data: vec![0; 8],
      width: 2,
      height: 1,
      is_premultiplied: false,
    };
    picture.turn(Turn::Crop(rectangle))
  };
  assert!(turn([1, 0, 4, 1]).is_ok_and(|picture| picture.width == 1));
  assert!(matches!(turn([2, 0, 2, 1]), Err(Error::Malformed)));
  assert!(matches!(turn([0, 1, 2, 1]), Err(Error::Malformed)));
}

#[derive(Default)]
struct Bits(Vec<bool>);

impl Bits {
  fn put(mut self, width: u32, value: u32) -> Self {
    self
      .0
      .extend((0..width).rev().map(|bit| value >> bit & 1 == 1));
    self
  }

  fn unit(mut self, kind: u8) -> Vec<u8> {
    self.0.push(true);
    let payload = self.0.chunks(8).map(|byte| {
      byte
        .iter()
        .enumerate()
        .fold(0, |sum, (at, &bit)| sum | u8::from(bit) << (7 - at))
    });
    let payload: Vec<u8> = payload.collect();
    [vec![kind << 3 | 2, payload.len() as u8], payload].concat()
  }
}

fn sequence(large_superblocks: u32) -> Vec<u8> {
  let size = Bits::default()
    .put(3, 0)
    .put(2, 3)
    .put(5, 0)
    .put(4, 7)
    .put(4, 7)
    .put(8, 191)
    .put(8, 191);
  // Neither tools nor high bit depth, one plane.
  size
    .put(1, large_superblocks)
    .put(5, 0)
    .put(1, 0)
    .put(1, 1)
    .put(2, 0)
    .put(1, 0)
    .unit(1)
}

fn frame() -> Vec<u8> {
  // Two columns and two rows of tiles, one and two superblocks long, without loss.
  let tiles = Bits::default().put(3, 0).put(1, 0).put(4, 0b0101).put(4, 0);
  tiles.put(8, 0).put(2, 0).put(1, 0).put(1, 0).unit(3)
}

fn tiles(fill: u8) -> Vec<u8> {
  let tile = [fill; 40];
  let mut group = vec![0];
  for _ in 0..3 {
    group.push(tile.len() as u8 - 1);
    group.extend(tile);
  }
  group.extend(tile);
  [vec![4 << 3 | 2, group.len() as u8 | 0x80, 1], group].concat()
}

#[test]
fn a_second_sequence_does_not_change_the_picture() {
  for fill in (0..=255).step_by(5) {
    let plain = [sequence(0), frame(), tiles(fill)].concat();
    let changed = [sequence(0), frame(), sequence(1), tiles(fill)].concat();
    let [plain, changed] = [plain, changed]
      .map(|data| decode(&data, &[], 1 << 20).map(|image| image.planes[0].data.clone()));
    assert!(plain.is_ok(), "{fill}: {:?}", plain.err());
    assert_eq!(plain.ok(), changed.ok(), "{fill}");
  }
}

#[test]
fn a_unit_longer_than_four_gigabytes_is_an_error() {
  let long = [
    &[1 << 3 | 2, 0x80, 0x80, 0x80, 0x80, 0x10][..],
    &sequence(0),
    &frame(),
    &tiles(0),
  ]
  .concat();
  assert!(decode(&long, &[], 1 << 20).is_err());
}

fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
  [&(body.len() as u32 + 8).to_be_bytes()[..], kind, body].concat()
}

#[test]
fn parts_that_take_no_bytes_are_an_error() {
  let entry = |id: u32| [&id.to_be_bytes()[..], &[0, 0, 0, 0, 0xff, 0xff]].concat();
  let places: Vec<u8> = (0..20_000).flat_map(entry).collect();
  let places = boxed(
    b"iloc",
    &[&[2, 0, 0, 0, 0, 0][..], &20_000u32.to_be_bytes(), &places].concat(),
  );
  let file = [
    boxed(b"ftyp", b"avif\0\0\0\0avif"),
    boxed(b"meta", &[&[0; 4][..], &places].concat()),
  ]
  .concat();
  assert!(Container::read(&file).is_err());
}
