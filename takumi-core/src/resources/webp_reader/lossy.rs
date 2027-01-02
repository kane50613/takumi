//! Lossy WebP data, which is a key frame of [VP8](https://www.rfc-editor.org/rfc/rfc6386).

pub(crate) mod writer;

mod smooth;
mod vector;
use std::{array, mem};

use self::smooth::{Edges, Filter};
use super::lossless::Pixel;
#[cfg(any(feature = "webp", test))]
use super::scale;
use crate::{
  cpu::dispatch,
  resources::image_decoder::DecodeFailure::{self, Malformed, Truncated, Unsupported},
};

/// The step of the first coefficient of a block, by quantizer index.
const DC_STEPS: [u8; 128] = [
  4, 5, 6, 7, 8, 9, 10, 10, 11, 12, 13, 14, 15, 16, 17, 17, 18, 19, 20, 20, 21, 21, 22, 22, 23, 23,
  24, 25, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 37, 38, 39, 40, 41, 42, 43, 44, 45,
  46, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68,
  69, 70, 71, 72, 73, 74, 75, 76, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 91, 93,
  95, 96, 98, 100, 101, 102, 104, 106, 108, 110, 112, 114, 116, 118, 122, 124, 126, 128, 130, 132,
  134, 136, 138, 140, 143, 145, 148, 151, 154, 157,
];

/// The step of the other coefficients, less the index.
const AC_STEPS: [u8; 128] = [
  4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4,
  4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 5, 6, 7, 8, 9, 10, 11, 12,
  13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 35, 37, 39,
  41, 43, 45, 47, 49, 51, 53, 55, 57, 59, 61, 63, 65, 67, 69, 71, 74, 77, 80, 83, 86, 89, 92, 95,
  98, 101, 104, 107, 110, 113, 117, 121, 126, 129, 133, 137, 141, 145, 149, 153, 157,
];

/// The place in a block, by rows, of each coefficient in the order data gives them.
const ZIGZAG: [u8; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];

/// The band whose probabilities each coefficient uses, and one for the end.
const BANDS: [u8; 17] = [0, 1, 2, 3, 6, 4, 5, 6, 6, 6, 6, 6, 6, 6, 6, 7, 0];

/// The probabilities of the extra bits of each range of large coefficients.
const LARGE: [&[u8]; 4] = [
  &[173, 148, 140],
  &[176, 155, 140, 135],
  &[180, 157, 141, 134, 130],
  &[254, 254, 243, 230, 196, 177, 153, 140, 133, 130, 129],
];

/// The probabilities of a block's coefficients by kind of block, band, and the blocks around.
type Probabilities = [[[[u8; 11]; 3]; 8]; 4];
/// Those of one kind of block by the place of the coefficient, which spares looking up its band.
type Places = [[[u8; 11]; 3]; 17];

const DEFAULT_PROBABILITIES: Probabilities = [
  [
    [
      [128, 128, 128, 128, 128, 128, 128, 128, 128, 128, 128],
      [128, 128, 128, 128, 128, 128, 128, 128, 128, 128, 128],
      [128, 128, 128, 128, 128, 128, 128, 128, 128, 128, 128],
    ],
    [
      [253, 136, 254, 255, 228, 219, 128, 128, 128, 128, 128],
      [189, 129, 242, 255, 227, 213, 255, 219, 128, 128, 128],
      [106, 126, 227, 252, 214, 209, 255, 255, 128, 128, 128],
    ],
    [
      [1, 98, 248, 255, 236, 226, 255, 255, 128, 128, 128],
      [181, 133, 238, 254, 221, 234, 255, 154, 128, 128, 128],
      [78, 134, 202, 247, 198, 180, 255, 219, 128, 128, 128],
    ],
    [
      [1, 185, 249, 255, 243, 255, 128, 128, 128, 128, 128],
      [184, 150, 247, 255, 236, 224, 128, 128, 128, 128, 128],
      [77, 110, 216, 255, 236, 230, 128, 128, 128, 128, 128],
    ],
    [
      [1, 101, 251, 255, 241, 255, 128, 128, 128, 128, 128],
      [170, 139, 241, 252, 236, 209, 255, 255, 128, 128, 128],
      [37, 116, 196, 243, 228, 255, 255, 255, 128, 128, 128],
    ],
    [
      [1, 204, 254, 255, 245, 255, 128, 128, 128, 128, 128],
      [207, 160, 250, 255, 238, 128, 128, 128, 128, 128, 128],
      [102, 103, 231, 255, 211, 171, 128, 128, 128, 128, 128],
    ],
    [
      [1, 152, 252, 255, 240, 255, 128, 128, 128, 128, 128],
      [177, 135, 243, 255, 234, 225, 128, 128, 128, 128, 128],
      [80, 129, 211, 255, 194, 224, 128, 128, 128, 128, 128],
    ],
    [
      [1, 1, 255, 128, 128, 128, 128, 128, 128, 128, 128],
      [246, 1, 255, 128, 128, 128, 128, 128, 128, 128, 128],
      [255, 128, 128, 128, 128, 128, 128, 128, 128, 128, 128],
    ],
  ],
  [
    [
      [198, 35, 237, 223, 193, 187, 162, 160, 145, 155, 62],
      [131, 45, 198, 221, 172, 176, 220, 157, 252, 221, 1],
      [68, 47, 146, 208, 149, 167, 221, 162, 255, 223, 128],
    ],
    [
      [1, 149, 241, 255, 221, 224, 255, 255, 128, 128, 128],
      [184, 141, 234, 253, 222, 220, 255, 199, 128, 128, 128],
      [81, 99, 181, 242, 176, 190, 249, 202, 255, 255, 128],
    ],
    [
      [1, 129, 232, 253, 214, 197, 242, 196, 255, 255, 128],
      [99, 121, 210, 250, 201, 198, 255, 202, 128, 128, 128],
      [23, 91, 163, 242, 170, 187, 247, 210, 255, 255, 128],
    ],
    [
      [1, 200, 246, 255, 234, 255, 128, 128, 128, 128, 128],
      [109, 178, 241, 255, 231, 245, 255, 255, 128, 128, 128],
      [44, 130, 201, 253, 205, 192, 255, 255, 128, 128, 128],
    ],
    [
      [1, 132, 239, 251, 219, 209, 255, 165, 128, 128, 128],
      [94, 136, 225, 251, 218, 190, 255, 255, 128, 128, 128],
      [22, 100, 174, 245, 186, 161, 255, 199, 128, 128, 128],
    ],
    [
      [1, 182, 249, 255, 232, 235, 128, 128, 128, 128, 128],
      [124, 143, 241, 255, 227, 234, 128, 128, 128, 128, 128],
      [35, 77, 181, 251, 193, 211, 255, 205, 128, 128, 128],
    ],
    [
      [1, 157, 247, 255, 236, 231, 255, 255, 128, 128, 128],
      [121, 141, 235, 255, 225, 227, 255, 255, 128, 128, 128],
      [45, 99, 188, 251, 195, 217, 255, 224, 128, 128, 128],
    ],
    [
      [1, 1, 251, 255, 213, 255, 128, 128, 128, 128, 128],
      [203, 1, 248, 255, 255, 128, 128, 128, 128, 128, 128],
      [137, 1, 177, 255, 224, 255, 128, 128, 128, 128, 128],
    ],
  ],
  [
    [
      [253, 9, 248, 251, 207, 208, 255, 192, 128, 128, 128],
      [175, 13, 224, 243, 193, 185, 249, 198, 255, 255, 128],
      [73, 17, 171, 221, 161, 179, 236, 167, 255, 234, 128],
    ],
    [
      [1, 95, 247, 253, 212, 183, 255, 255, 128, 128, 128],
      [239, 90, 244, 250, 211, 209, 255, 255, 128, 128, 128],
      [155, 77, 195, 248, 188, 195, 255, 255, 128, 128, 128],
    ],
    [
      [1, 24, 239, 251, 218, 219, 255, 205, 128, 128, 128],
      [201, 51, 219, 255, 196, 186, 128, 128, 128, 128, 128],
      [69, 46, 190, 239, 201, 218, 255, 228, 128, 128, 128],
    ],
    [
      [1, 191, 251, 255, 255, 128, 128, 128, 128, 128, 128],
      [223, 165, 249, 255, 213, 255, 128, 128, 128, 128, 128],
      [141, 124, 248, 255, 255, 128, 128, 128, 128, 128, 128],
    ],
    [
      [1, 16, 248, 255, 255, 128, 128, 128, 128, 128, 128],
      [190, 36, 230, 255, 236, 255, 128, 128, 128, 128, 128],
      [149, 1, 255, 128, 128, 128, 128, 128, 128, 128, 128],
    ],
    [
      [1, 226, 255, 128, 128, 128, 128, 128, 128, 128, 128],
      [247, 192, 255, 128, 128, 128, 128, 128, 128, 128, 128],
      [240, 128, 255, 128, 128, 128, 128, 128, 128, 128, 128],
    ],
    [
      [1, 134, 252, 255, 255, 128, 128, 128, 128, 128, 128],
      [213, 62, 250, 255, 255, 128, 128, 128, 128, 128, 128],
      [55, 93, 255, 128, 128, 128, 128, 128, 128, 128, 128],
    ],
    [
      [128, 128, 128, 128, 128, 128, 128, 128, 128, 128, 128],
      [128, 128, 128, 128, 128, 128, 128, 128, 128, 128, 128],
      [128, 128, 128, 128, 128, 128, 128, 128, 128, 128, 128],
    ],
  ],
  [
    [
      [202, 24, 213, 235, 186, 191, 220, 160, 240, 175, 255],
      [126, 38, 182, 232, 169, 184, 228, 174, 255, 187, 128],
      [61, 46, 138, 219, 151, 178, 240, 170, 255, 216, 128],
    ],
    [
      [1, 112, 230, 250, 199, 191, 247, 159, 255, 255, 128],
      [166, 109, 228, 252, 211, 215, 255, 174, 128, 128, 128],
      [39, 77, 162, 232, 172, 180, 245, 178, 255, 255, 128],
    ],
    [
      [1, 52, 220, 246, 198, 199, 249, 220, 255, 255, 128],
      [124, 74, 191, 243, 183, 193, 250, 221, 255, 255, 128],
      [24, 71, 130, 219, 154, 170, 243, 182, 255, 255, 128],
    ],
    [
      [1, 182, 225, 249, 219, 240, 255, 224, 128, 128, 128],
      [149, 150, 226, 252, 216, 205, 255, 171, 128, 128, 128],
      [28, 108, 170, 242, 183, 194, 254, 223, 255, 255, 128],
    ],
    [
      [1, 81, 230, 252, 204, 203, 255, 192, 128, 128, 128],
      [123, 102, 209, 247, 188, 196, 255, 233, 128, 128, 128],
      [20, 95, 153, 243, 164, 173, 255, 203, 128, 128, 128],
    ],
    [
      [1, 222, 248, 255, 216, 213, 128, 128, 128, 128, 128],
      [168, 175, 246, 252, 235, 205, 255, 255, 128, 128, 128],
      [47, 116, 215, 255, 211, 212, 255, 255, 128, 128, 128],
    ],
    [
      [1, 121, 236, 253, 212, 214, 255, 255, 128, 128, 128],
      [141, 84, 213, 252, 201, 202, 255, 219, 128, 128, 128],
      [42, 80, 160, 240, 162, 185, 255, 205, 128, 128, 128],
    ],
    [
      [1, 1, 255, 128, 128, 128, 128, 128, 128, 128, 128],
      [244, 1, 255, 128, 128, 128, 128, 128, 128, 128, 128],
      [238, 1, 255, 128, 128, 128, 128, 128, 128, 128, 128],
    ],
  ],
];

/// The probability that each of them changes.
const UPDATE_PROBABILITIES: Probabilities = [
  [
    [
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [176, 246, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [223, 241, 252, 255, 255, 255, 255, 255, 255, 255, 255],
      [249, 253, 253, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 244, 252, 255, 255, 255, 255, 255, 255, 255, 255],
      [234, 254, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [253, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 246, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [239, 253, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [254, 255, 254, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 248, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [251, 255, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 253, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [251, 254, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [254, 255, 254, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 254, 253, 255, 254, 255, 255, 255, 255, 255, 255],
      [250, 255, 254, 255, 254, 255, 255, 255, 255, 255, 255],
      [254, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
  ],
  [
    [
      [217, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [225, 252, 241, 253, 255, 255, 254, 255, 255, 255, 255],
      [234, 250, 241, 250, 253, 255, 253, 254, 255, 255, 255],
    ],
    [
      [255, 254, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [223, 254, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [238, 253, 254, 254, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 248, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [249, 254, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 253, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [247, 254, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 253, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [252, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 254, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [253, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 254, 253, 255, 255, 255, 255, 255, 255, 255, 255],
      [250, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [254, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
  ],
  [
    [
      [186, 251, 250, 255, 255, 255, 255, 255, 255, 255, 255],
      [234, 251, 244, 254, 255, 255, 255, 255, 255, 255, 255],
      [251, 251, 243, 253, 254, 255, 254, 255, 255, 255, 255],
    ],
    [
      [255, 253, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [236, 253, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [251, 253, 253, 254, 254, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 254, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [254, 254, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 254, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [254, 254, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [254, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [254, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
  ],
  [
    [
      [248, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [250, 254, 252, 254, 255, 255, 255, 255, 255, 255, 255],
      [248, 254, 249, 253, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 253, 253, 255, 255, 255, 255, 255, 255, 255, 255],
      [246, 253, 253, 255, 255, 255, 255, 255, 255, 255, 255],
      [252, 254, 251, 254, 254, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 254, 252, 255, 255, 255, 255, 255, 255, 255, 255],
      [248, 254, 253, 255, 255, 255, 255, 255, 255, 255, 255],
      [253, 255, 254, 254, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 251, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [245, 251, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [253, 253, 254, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 251, 253, 255, 255, 255, 255, 255, 255, 255, 255],
      [252, 253, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 254, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 252, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [249, 255, 254, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 254, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 255, 253, 255, 255, 255, 255, 255, 255, 255, 255],
      [250, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
    [
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [254, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
      [255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255],
    ],
  ],
];

/// The probabilities of a small block's mode by the modes above and to the left.
const MODE_PROBABILITIES: [[[u8; 9]; 10]; 10] = [
  [
    [231, 120, 48, 89, 115, 113, 120, 152, 112],
    [152, 179, 64, 126, 170, 118, 46, 70, 95],
    [175, 69, 143, 80, 85, 82, 72, 155, 103],
    [56, 58, 10, 171, 218, 189, 17, 13, 152],
    [144, 71, 10, 38, 171, 213, 144, 34, 26],
    [114, 26, 17, 163, 44, 195, 21, 10, 173],
    [121, 24, 80, 195, 26, 62, 44, 64, 85],
    [170, 46, 55, 19, 136, 160, 33, 206, 71],
    [63, 20, 8, 114, 114, 208, 12, 9, 226],
    [81, 40, 11, 96, 182, 84, 29, 16, 36],
  ],
  [
    [134, 183, 89, 137, 98, 101, 106, 165, 148],
    [72, 187, 100, 130, 157, 111, 32, 75, 80],
    [66, 102, 167, 99, 74, 62, 40, 234, 128],
    [41, 53, 9, 178, 241, 141, 26, 8, 107],
    [104, 79, 12, 27, 217, 255, 87, 17, 7],
    [74, 43, 26, 146, 73, 166, 49, 23, 157],
    [65, 38, 105, 160, 51, 52, 31, 115, 128],
    [87, 68, 71, 44, 114, 51, 15, 186, 23],
    [47, 41, 14, 110, 182, 183, 21, 17, 194],
    [66, 45, 25, 102, 197, 189, 23, 18, 22],
  ],
  [
    [88, 88, 147, 150, 42, 46, 45, 196, 205],
    [43, 97, 183, 117, 85, 38, 35, 179, 61],
    [39, 53, 200, 87, 26, 21, 43, 232, 171],
    [56, 34, 51, 104, 114, 102, 29, 93, 77],
    [107, 54, 32, 26, 51, 1, 81, 43, 31],
    [39, 28, 85, 171, 58, 165, 90, 98, 64],
    [34, 22, 116, 206, 23, 34, 43, 166, 73],
    [68, 25, 106, 22, 64, 171, 36, 225, 114],
    [34, 19, 21, 102, 132, 188, 16, 76, 124],
    [62, 18, 78, 95, 85, 57, 50, 48, 51],
  ],
  [
    [193, 101, 35, 159, 215, 111, 89, 46, 111],
    [60, 148, 31, 172, 219, 228, 21, 18, 111],
    [112, 113, 77, 85, 179, 255, 38, 120, 114],
    [40, 42, 1, 196, 245, 209, 10, 25, 109],
    [100, 80, 8, 43, 154, 1, 51, 26, 71],
    [88, 43, 29, 140, 166, 213, 37, 43, 154],
    [61, 63, 30, 155, 67, 45, 68, 1, 209],
    [142, 78, 78, 16, 255, 128, 34, 197, 171],
    [41, 40, 5, 102, 211, 183, 4, 1, 221],
    [51, 50, 17, 168, 209, 192, 23, 25, 82],
  ],
  [
    [125, 98, 42, 88, 104, 85, 117, 175, 82],
    [95, 84, 53, 89, 128, 100, 113, 101, 45],
    [75, 79, 123, 47, 51, 128, 81, 171, 1],
    [57, 17, 5, 71, 102, 57, 53, 41, 49],
    [115, 21, 2, 10, 102, 255, 166, 23, 6],
    [38, 33, 13, 121, 57, 73, 26, 1, 85],
    [41, 10, 67, 138, 77, 110, 90, 47, 114],
    [101, 29, 16, 10, 85, 128, 101, 196, 26],
    [57, 18, 10, 102, 102, 213, 34, 20, 43],
    [117, 20, 15, 36, 163, 128, 68, 1, 26],
  ],
  [
    [138, 31, 36, 171, 27, 166, 38, 44, 229],
    [67, 87, 58, 169, 82, 115, 26, 59, 179],
    [63, 59, 90, 180, 59, 166, 93, 73, 154],
    [40, 40, 21, 116, 143, 209, 34, 39, 175],
    [57, 46, 22, 24, 128, 1, 54, 17, 37],
    [47, 15, 16, 183, 34, 223, 49, 45, 183],
    [46, 17, 33, 183, 6, 98, 15, 32, 183],
    [65, 32, 73, 115, 28, 128, 23, 128, 205],
    [40, 3, 9, 115, 51, 192, 18, 6, 223],
    [87, 37, 9, 115, 59, 77, 64, 21, 47],
  ],
  [
    [104, 55, 44, 218, 9, 54, 53, 130, 226],
    [64, 90, 70, 205, 40, 41, 23, 26, 57],
    [54, 57, 112, 184, 5, 41, 38, 166, 213],
    [30, 34, 26, 133, 152, 116, 10, 32, 134],
    [75, 32, 12, 51, 192, 255, 160, 43, 51],
    [39, 19, 53, 221, 26, 114, 32, 73, 255],
    [31, 9, 65, 234, 2, 15, 1, 118, 73],
    [88, 31, 35, 67, 102, 85, 55, 186, 85],
    [56, 21, 23, 111, 59, 205, 45, 37, 192],
    [55, 38, 70, 124, 73, 102, 1, 34, 98],
  ],
  [
    [102, 61, 71, 37, 34, 53, 31, 243, 192],
    [69, 60, 71, 38, 73, 119, 28, 222, 37],
    [68, 45, 128, 34, 1, 47, 11, 245, 171],
    [62, 17, 19, 70, 146, 85, 55, 62, 70],
    [75, 15, 9, 9, 64, 255, 184, 119, 16],
    [37, 43, 37, 154, 100, 163, 85, 160, 1],
    [63, 9, 92, 136, 28, 64, 32, 201, 85],
    [86, 6, 28, 5, 64, 255, 25, 248, 1],
    [56, 8, 17, 132, 137, 255, 55, 116, 128],
    [58, 15, 20, 82, 135, 57, 26, 121, 40],
  ],
  [
    [164, 50, 31, 137, 154, 133, 25, 35, 218],
    [51, 103, 44, 131, 131, 123, 31, 6, 158],
    [86, 40, 64, 135, 148, 224, 45, 183, 128],
    [22, 26, 17, 131, 240, 154, 14, 1, 209],
    [83, 12, 13, 54, 192, 255, 68, 47, 28],
    [45, 16, 21, 91, 64, 222, 7, 1, 197],
    [56, 21, 39, 155, 60, 138, 23, 102, 213],
    [85, 26, 85, 85, 128, 128, 32, 146, 171],
    [18, 11, 7, 63, 144, 171, 4, 4, 246],
    [35, 27, 10, 146, 174, 171, 12, 26, 128],
  ],
  [
    [190, 80, 35, 99, 180, 80, 126, 54, 45],
    [85, 126, 47, 87, 176, 51, 41, 20, 32],
    [101, 75, 128, 139, 118, 146, 116, 128, 85],
    [56, 41, 15, 176, 236, 85, 37, 9, 62],
    [146, 36, 19, 30, 171, 255, 97, 27, 20],
    [71, 30, 17, 119, 118, 255, 17, 18, 138],
    [101, 38, 60, 138, 55, 70, 43, 26, 142],
    [138, 45, 61, 62, 219, 1, 81, 188, 64],
    [32, 41, 20, 117, 151, 142, 20, 21, 163],
    [112, 19, 12, 61, 195, 128, 48, 4, 24],
  ],
];

/// The modes of whole blocks, which small blocks have as well.
const DC: u8 = 0;
const GRADIENT: u8 = 1;
const VERTICAL: u8 = 2;
const HORIZONTAL: u8 = 3;

/// A choice bit by bit. A zero leads to the entry at an even place, a one to the entry after it. The
/// entry is the place to go on from, or the choice `n` as `!n`. Each pair has a probability.
type Tree = [i8];

const SEGMENTS: &Tree = &[2, 4, !0, !1, !2, !3];
const LUMA_MODES: &Tree = &[2, 4, !0, !2, !3, !1];
const CHROMA_MODES: &Tree = &[!0, 2, !2, 4, !3, !1];
const SMALL_MODES: &Tree = &[
  !0, 2, !1, 4, !2, 6, 8, 12, !3, 10, !5, !6, !4, 14, !7, 16, !8, !9,
];
/// The pixels a small block's mode averages, from the mode `VERTICAL` on. The low four bits give
/// the first of them in [`Plane::edge`]. With 16 added, an entry averages two pixels, else three.
const AVERAGES: [[u8; 16]; 8] = [
  [6, 7, 8, 9, 6, 7, 8, 9, 6, 7, 8, 9, 6, 7, 8, 9],
  [4, 4, 4, 4, 3, 3, 3, 3, 2, 2, 2, 2, 1, 1, 1, 1],
  [7, 8, 9, 10, 8, 9, 10, 11, 9, 10, 11, 12, 10, 11, 12, 13],
  [5, 6, 7, 8, 4, 5, 6, 7, 3, 4, 5, 6, 2, 3, 4, 5],
  [22, 23, 24, 25, 5, 6, 7, 8, 4, 22, 23, 24, 3, 5, 6, 7],
  [23, 24, 25, 26, 7, 8, 9, 10, 24, 25, 26, 11, 8, 9, 10, 12],
  [21, 5, 6, 7, 20, 4, 21, 5, 19, 3, 20, 4, 18, 2, 19, 3],
  [20, 3, 19, 2, 19, 2, 18, 1, 18, 1, 0, 0, 0, 0, 0, 0],
];

/// The left edge of the rows of a plane, and the row above the first, hold what lies outside.
const LEFT: u8 = 129;
const ABOVE: u8 = 127;

/// Reads the pixels of a `VP8 ` chunk, opaque.
pub(super) fn read(
  data: &[u8],
  size: (usize, usize),
  #[cfg(any(feature = "webp", test))] target: Option<(usize, usize)>,
) -> Result<Vec<Pixel>, DecodeFailure> {
  if self::size(data)? != size {
    return Err(Malformed);
  }

  Frame::new(data, size.0)?.read(
    size,
    #[cfg(any(feature = "webp", test))]
    target,
  )
}

/// The size a `VP8 ` chunk starts with.
pub(super) fn size(data: &[u8]) -> Result<(usize, usize), DecodeFailure> {
  let &[tag, _, _, 0x9D, 0x01, 0x2A, w0, w1, h0, h1] = data.first_chunk().ok_or(Truncated)? else {
    return Err(Malformed);
  };

  if tag & 1 != 0 {
    return Err(Unsupported);
  }

  let side = |bytes| usize::from(u16::from_le_bytes(bytes) & 0x3FFF);
  let size = (side([w0, w1]), side([h0, h1]));

  if size.0 == 0 || size.1 == 0 {
    Err(Malformed)
  } else {
    Ok(size)
  }
}

/// Reads bits of uneven probability, as an arithmetic code packs them.
#[derive(Clone, Copy)]
struct Bits<'a> {
  input: &'a [u8],
  value: u64,
  /// The interval width minus one.
  range: u32,
  /// The bits of `value` below the range's.
  count: i32,
  /// The zeros that stand in for bytes after the end. The first is no fault.
  padding: u32,
}

impl<'a> Bits<'a> {
  fn new(input: &'a [u8]) -> Self {
    Self {
      input,
      value: 0,
      range: 254,
      count: -8,
      padding: 0,
    }
  }

  #[cold]
  #[inline(never)]
  fn last_byte(mut self) -> Self {
    let byte = self.input.split_off_first().copied();

    self.padding += u32::from(byte.is_none());
    self.value = self.value << 8 | u64::from(byte.unwrap_or(0));
    self.count += 8;
    self
  }

  /// Whether the next bit is set, which is likelier the lower `probability` is.
  #[cfg_attr(target_arch = "wasm32", inline(never))]
  #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
  fn is_set(&mut self, probability: u8) -> bool {
    self.read(probability)
  }

  #[inline(always)]
  fn refill(&mut self) {
    if self.count < 0 {
      if let Some(&bytes) = self.input.first_chunk() {
        self.value = self.value << 56 | (u64::from_be_bytes(bytes) >> 8);
        self.count += 56;
        self.input = &self.input[7..];
      } else {
        *self = self.last_byte();
      }
    }
  }

  /// [`Self::is_set`] for the loop over coefficients.
  #[inline(always)]
  fn read(&mut self, probability: u8) -> bool {
    let mut range = self.range;
    self.refill();
    let split = (range * u32::from(probability)) >> 8;
    // The narrow comparison and the branch let the next bit start before this one is stored.
    let bit = (self.value >> self.count) as u32 > split;
    if bit {
      range -= split;
      self.value -= u64::from(split + 1) << self.count;
    } else {
      range = split + 1;
    }
    let shift = 7 ^ (range | 1).ilog2();
    self.range = (range << shift) - 1;
    self.count -= shift as i32;
    bit
  }

  /// The sign always consumes one bit, even outside the coder's range.
  #[inline(always)]
  fn coefficient(&mut self, magnitude: i32) -> i32 {
    self.refill();
    let split = self.range >> 1;
    let value = (self.value >> self.count) as u32;
    let mask = (split.wrapping_sub(value) as i32) >> 31;
    self.value -= u64::from((split + 1) & mask as u32) << self.count;
    self.range = self.range.wrapping_add_signed(mask) | 1;
    self.count -= 1;
    (magnitude ^ mask) - mask
  }

  /// Follows `tree` to one of its choices.
  #[cfg_attr(target_arch = "wasm32", inline(never))]
  fn choose(&mut self, tree: &Tree, probabilities: &[u8]) -> usize {
    let mut entry = 0;

    while entry >= 0 {
      let place = entry as usize;

      entry = tree[place + usize::from(self.is_set(probabilities[place / 2]))];
    }
    !entry as usize
  }

  fn flag(&mut self) -> bool {
    self.is_set(128)
  }

  fn number(&mut self, bits: u32) -> i32 {
    (0..bits).fold(0, |number, _| number << 1 | i32::from(self.flag()))
  }

  /// A number with its sign after it, or 0 when a flag leaves it out.
  fn signed(&mut self, bits: u32) -> i32 {
    if !self.flag() {
      return 0;
    }

    let number = self.number(bits);

    if self.flag() { -number } else { number }
  }

  /// The error of reading past the end, if that happened.
  fn check(&self) -> Result<(), DecodeFailure> {
    (self.padding < 2).then_some(()).ok_or(Truncated)
  }
}

/// How a segment of the image is quantized and smoothed.
#[derive(Clone, Copy, Default)]
struct Segment {
  quantizer: i32,
  filter_level: i32,
  /// The steps of the first and the other coefficients of luma, of luma's averages, and of chroma.
  steps: [[i32; 2]; 3],
}

/// A row of units and the overlap still needed by filtering and chroma interpolation.
struct Plane {
  samples: Vec<u8>,
  stride: usize,
  size: usize,
  top: usize,
}

struct Frame<'a> {
  bits: Bits<'a>,
  partitions: Vec<Bits<'a>>,
  segments: [Segment; 4],
  /// The probabilities of a unit's segment, when the data gives one.
  segment_probabilities: Option<[u8; 3]>,
  /// How each segment is smoothed, and how where units have small blocks.
  filters: [[Filter; 2]; 4],
  is_smoothed: bool,
  by_place: Box<[Places; 4]>,
  /// The probability that a unit has coefficients, when some have none.
  skip_probability: Option<u8>,
  residue: Box<Residue>,
  planes: [Plane; 3],
  /// The modes above each unit, and the flags [`read_residue`] keeps.
  above: Vec<([u8; 4], [u8; 9])>,
  /// What smooths each unit of the row read last.
  edges: Vec<Option<Edges>>,
}

impl Segment {
  #[inline(always)]
  fn set_steps(&mut self, moves: [i32; 5]) {
    let index = |by: i32| (self.quantizer + by).clamp(0, 127) as usize;
    let dc = |by| i32::from(DC_STEPS[index(by)]);
    let ac = |by| i32::from(AC_STEPS[index(by)]) + index(by) as i32;

    self.steps = [
      [dc(moves[0]), ac(0)],
      [dc(moves[1]) * 2, (ac(moves[2]) * 155 / 100).max(8)],
      [dc(moves[3]).min(132), ac(moves[4])],
    ];
  }
}

/// The filter of the edges between blocks. One that reaches nothing smooths nothing.
fn filter(level: i32, sharpness: i32, is_simple: bool) -> Filter {
  let level = level.clamp(0, 63);
  let inner = match sharpness {
    0 => level,
    _ => (level >> (1 + sharpness / 5)).min(9 - sharpness),
  }
  .max(1);

  Filter {
    is_simple,
    outer: if level == 0 {
      0
    } else {
      (level * 2 + inner) as u8
    },
    inner: inner as u8,
    steep: u8::from(level >= 15) + u8::from(level >= 40),
  }
}

impl<'a> Frame<'a> {
  /// Reads what comes before the units, in the order of the data.
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  fn new(data: &'a [u8], width: usize) -> Result<Self, DecodeFailure> {
    let first_size = (u32::from_le_bytes([data[0], data[1], data[2], 0]) >> 5) as usize;
    let (first, rest) = data[10..].split_at_checked(first_size).ok_or(Truncated)?;
    let mut bits = Bits::new(first);

    if bits.flag() {
      return Err(Malformed);
    }
    // Whether samples need clamping, which costs nothing to do always.
    bits.flag();

    let mut segments = [Segment::default(); 4];
    let mut segment_probabilities = None;
    let mut is_relative = true;

    if bits.flag() {
      let has_map = bits.flag();

      is_relative = false;
      if bits.flag() {
        is_relative = !bits.flag();
        for segment in &mut segments {
          segment.quantizer = bits.signed(7);
        }
        for segment in &mut segments {
          segment.filter_level = bits.signed(6);
        }
      }
      if has_map {
        segment_probabilities = Some(array::from_fn(|_| {
          if bits.flag() {
            bits.number(8) as u8
          } else {
            255
          }
        }));
      }
    }

    let is_simple = bits.flag();
    let filter_level = bits.number(6);
    let sharpness = bits.number(3);
    let mut filter_moves = [0; 8];

    if bits.flag() && bits.flag() {
      filter_moves = array::from_fn(|_| bits.signed(6));
    }

    let count = 1 << bits.number(2);
    let (sizes, mut rest) = rest.split_at_checked(3 * (count - 1)).ok_or(Truncated)?;
    let mut partitions = Vec::with_capacity(count);

    for &[a, b, c] in sizes.as_chunks().0 {
      let size = u32::from_le_bytes([a, b, c, 0]) as usize;
      let (partition, after) = rest.split_at_checked(size).ok_or(Truncated)?;

      partitions.push(Bits::new(partition));
      rest = after;
    }
    partitions.push(Bits::new(rest));

    let quantizer = bits.number(7);
    let moves = array::from_fn(|_| bits.signed(4));

    for segment in &mut segments {
      if is_relative {
        segment.quantizer += quantizer;
        segment.filter_level += filter_level;
      }
      segment.set_steps(moves);
    }

    // Whether later frames keep these probabilities.
    bits.flag();

    let mut probabilities = DEFAULT_PROBABILITIES;

    for (probability, &update) in probabilities
      .as_flattened_mut()
      .as_flattened_mut()
      .as_flattened_mut()
      .iter_mut()
      .zip(
        UPDATE_PROBABILITIES
          .as_flattened()
          .as_flattened()
          .as_flattened(),
      )
    {
      if bits.is_set(update) {
        *probability = bits.number(8) as u8;
      }
    }

    let skip_probability = bits.flag().then(|| bits.number(8) as u8);
    let across = width.div_ceil(16);

    bits.check()?;
    Ok(Self {
      bits,
      partitions,
      segments,
      segment_probabilities,
      // The first move is for a key frame, the fifth for small blocks.
      filters: segments.map(|segment| {
        [0, filter_moves[4]].map(|by| {
          filter(
            segment.filter_level + filter_moves[0] + by,
            sharpness,
            is_simple,
          )
        })
      }),
      is_smoothed: filter_level != 0,
      by_place: Box::new(probabilities.map(|bands| BANDS.map(|band| bands[usize::from(band)]))),
      skip_probability,
      residue: Box::default(),
      planes: [16, 8, 8].map(|size| Plane::new(across, size)),
      above: vec![([DC; 4], [0; 9]); across],
      edges: vec![None; across],
    })
  }

  /// Converts the rows no later edge can reach before reusing their plane storage.
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  fn read(
    mut self,
    (width, height): (usize, usize),
    #[cfg(any(feature = "webp", test))] target: Option<(usize, usize)>,
  ) -> Result<Vec<Pixel>, DecodeFailure> {
    let chroma_size = (width.div_ceil(2), height.div_ceil(2));
    #[cfg(any(feature = "webp", test))]
    let sizes = [(width, height), chroma_size, chroma_size];
    #[cfg(any(feature = "webp", test))]
    let (w, h) = target.unwrap_or(sizes[0]);
    #[cfg(not(any(feature = "webp", test)))]
    let (w, h) = (width, height);
    #[cfg(any(feature = "webp", test))]
    let vertical_upscale = target.is_some() && h > height;
    #[cfg(any(feature = "webp", test))]
    let mut pixels = if vertical_upscale {
      vec![[0; 4]; w * h]
    } else {
      Vec::with_capacity(w * h)
    };
    #[cfg(not(any(feature = "webp", test)))]
    let mut pixels = Vec::with_capacity(w * h);
    #[cfg(any(feature = "webp", test))]
    let mut scalers = target.map(|target| sizes.map(|size| scale::Scaler::new(size, target)));
    #[cfg(any(feature = "webp", test))]
    let mut scaled_rows: [Vec<u8>; 3] = array::from_fn(|_| {
      if target.is_some() && !vertical_upscale && h > 0 {
        Vec::with_capacity(w * 2)
      } else {
        Vec::new()
      }
    });
    #[cfg(any(feature = "webp", test))]
    let mut row_buf = vec![0_u8; if vertical_upscale { w } else { 0 }];
    #[cfg(any(feature = "webp", test))]
    let mut out_y = [0_usize; 3];
    #[cfg(any(feature = "webp", test))]
    let no_scale = target.is_none();
    #[cfg(not(any(feature = "webp", test)))]
    let no_scale = true;
    let mut lines = if no_scale {
      [vec![0; chroma_size.0 * 2], vec![0; chroma_size.0 * 2]]
    } else {
      [Vec::new(), Vec::new()]
    };
    let mut sums = if no_scale {
      vec![0; chroma_size.0]
    } else {
      Vec::new()
    };
    let mut written = 0;
    let down = height.div_ceil(16);

    #[cfg(any(feature = "webp", test))]
    {
      self.is_smoothed &= w >= width * 3 / 4 || h >= height * 3 / 4;
    }

    // Prediction reads the preceding row unfiltered. Once the next row is
    // reconstructed its predecessor can be filtered, including the shared top edge.
    let mut pending = vec![None; self.edges.len()];

    for next in 0..=down {
      mem::swap(&mut self.edges, &mut pending);
      if next < down {
        self.read_units(next)?;
      }

      let Some(y) = next.checked_sub(1) else {
        continue;
      };

      if self.is_smoothed {
        dispatch(
          #[inline(always)]
          || self.smooth(y, &pending),
        );
      }

      // The next edge can change three chroma samples. Interpolation needs one more.
      let end = if next == down { height } else { y * 16 + 8 };

      #[cfg(any(feature = "webp", test))]
      let mut handled = false;
      #[cfg(any(feature = "webp", test))]
      if let Some(scalers) = &mut scalers {
        handled = true;
        if vertical_upscale {
          push_upscale_rows(
            &self.planes,
            &sizes,
            scalers,
            written..end,
            &mut row_buf,
            &mut out_y,
            &mut pixels,
          );
        } else {
          for row in written..end {
            for (channel, (scaler, plane)) in scalers.iter_mut().zip(&self.planes).enumerate() {
              let rows = 16 / plane.size;

              if row % rows == 0 {
                let out_buf = &mut scaled_rows[channel];
                scaler.push_row(plane.row(row / rows, sizes[channel].0), &mut |out| {
                  out_buf.extend_from_slice(out);
                });
              }
            }
            let ready = scaled_rows.iter().map(Vec::len).min().unwrap_or(0);
            if ready > 0 {
              for offset in (0..ready).step_by(w) {
                convert(
                  &scaled_rows[0][offset..offset + w],
                  [
                    &scaled_rows[1][offset..offset + w],
                    &scaled_rows[2][offset..offset + w],
                  ],
                  &mut pixels,
                );
              }
              for buf in &mut scaled_rows {
                if ready == buf.len() {
                  buf.clear();
                } else {
                  buf.copy_within(ready.., 0);
                  buf.truncate(buf.len() - ready);
                }
              }
            }
          }
        }
      }
      #[cfg(not(any(feature = "webp", test)))]
      let handled = false;
      if !handled {
        for row in written..end {
          let near = row / 2;
          let far = if row % 2 == 0 {
            near.saturating_sub(1)
          } else {
            (near + 1).min(chroma_size.1 - 1)
          };
          let [luma, chroma @ ..] = &self.planes;

          for (line, plane) in lines.iter_mut().zip(chroma) {
            let row = |y| plane.row(y, chroma_size.0);

            widen(row(near), row(far), &mut sums, line);
          }
          convert(luma.row(row, width), [&lines[0], &lines[1]], &mut pixels);
        }
      }
      written = end;

      if next < down {
        for plane in &mut self.planes {
          plane.advance();
        }
      }
    }

    #[cfg(any(feature = "webp", test))]
    if vertical_upscale {
      finish_upscale_pixels(&mut pixels);
    }
    Ok(pixels)
  }

  /// Reads row `y` of the units into the planes, and what smooths them.
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  fn read_units(&mut self, y: usize) -> Result<(), DecodeFailure> {
    let partition = y % self.partitions.len();
    let across = self.above.len();
    let mut modes_left = [DC; 4];
    let mut flags_left = [0; 9];

    for (x, (modes_above, flags_above)) in self.above.iter_mut().enumerate() {
      let bits = &mut self.bits;
      let segment = self
        .segment_probabilities
        .map_or(0, |probabilities| bits.choose(SEGMENTS, &probabilities));
      let is_empty = self
        .skip_probability
        .is_some_and(|probability| bits.is_set(probability));
      let has_small_blocks = !bits.is_set(145);
      let mut modes = [DC; 16];

      if has_small_blocks {
        for (index, mode) in modes.iter_mut().enumerate() {
          let (above, left) = (&mut modes_above[index % 4], &mut modes_left[index / 4]);
          let probabilities = &MODE_PROBABILITIES[usize::from(*above)][usize::from(*left)];

          *mode = bits.choose(SMALL_MODES, probabilities) as u8;
          (*above, *left) = (*mode, *mode);
        }
      } else {
        modes = [bits.choose(LUMA_MODES, &[156, 163, 128]) as u8; 16];
        (*modes_above, modes_left) = ([modes[0]; 4], [modes[0]; 4]);
      }

      let chroma_mode = bits.choose(CHROMA_MODES, &[142, 114, 183]) as u8;

      bits.check()?;
      if is_empty {
        // The averages of luma stay as they are for a unit without them.
        let kept = usize::from(has_small_blocks);

        flags_above[kept..].fill(0);
        flags_left[kept..].fill(0);
      } else {
        let bits = &mut self.partitions[partition];

        read_residue(
          bits,
          &self.by_place,
          &self.segments[segment].steps,
          has_small_blocks,
          (flags_above, &mut flags_left),
          &mut self.residue,
        );
        bits.check()?;
      }

      let block = self.filters[segment][usize::from(has_small_blocks)];

      self.edges[x] = (block.outer > 0).then_some(Edges {
        unit: Filter {
          outer: block.outer + 4,
          ..block
        },
        block,
        has_left: x > 0,
        has_top: y > 0,
        has_blocks: has_small_blocks || self.residue.set != 0,
      });

      let residue = &mut *self.residue;
      let [luma, chroma @ ..] = &mut self.planes;

      if has_small_blocks {
        luma.read_small_blocks((x, y), across, &modes, residue);
      } else {
        luma.predict((x, y), 16, modes[0]);
        luma.add_blocks((x, y), 4, residue, 0);
      }
      for (plane, first) in chroma.iter_mut().zip([16, 20]) {
        plane.predict((x, y), 8, chroma_mode);
        plane.add_blocks((x, y), 2, residue, first);
      }
    }
    Ok(())
  }

  /// Smooths row `y` of the units, including its shared edge with the preceding row.
  #[inline(always)]
  fn smooth(&mut self, y: usize, units: &[Option<Edges>]) {
    let [luma, chroma @ ..] = &mut self.planes;

    for (x, edges) in units.iter().enumerate() {
      let Some(edges) = edges else {
        continue;
      };

      smooth::luma(edges, luma, luma.at(x * 16, y * 16));
      if !edges.block.is_simple {
        let start = chroma[0].at(x * 8, y * 8);

        smooth::chroma(edges, chroma, start);
      }
    }
  }
}

/// Reads the coefficients of a unit and turns them into what its blocks add. The flags around say
/// which blocks above and to the left have coefficients, first luma's averages, then the edges of
/// luma and of both chroma.
#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
fn read_residue(
  bits: &mut Bits<'_>,
  probabilities: &[Places; 4],
  steps: &[[i32; 2]; 3],
  has_small_blocks: bool,
  (above, left): (&mut [u8; 9], &mut [u8; 9]),
  residue: &mut Residue,
) {
  let mut luma_kind = 3;
  let mut dc = [0_i16; 16];

  if !has_small_blocks {
    let around = usize::from(above[0] + left[0]);
    let end = read_coefficients(bits, &probabilities[1], around, 0, steps[1], &mut dc);

    above[0] = u8::from(end != 0);
    left[0] = above[0];
    dc = block_averages(dc);
    luma_kind = 0;
  }

  // The blocks of luma, then those of each chroma.
  for (first_block, first_flag, size, kind, steps) in [
    (0, 1, 4, luma_kind, steps[0]),
    (16, 5, 2, 2, steps[2]),
    (20, 7, 2, 2, steps[2]),
  ] {
    for index in 0..size * size {
      let above = &mut above[first_flag + index % size];
      let left = &mut left[first_flag + index / size];
      let block = first_block + index;
      let coefficients = &mut residue.blocks[block];
      let first = usize::from(kind == 0);

      if kind == 0 {
        coefficients[0] = dc[index];
      }

      let around = usize::from(*above + *left);
      let end = read_coefficients(
        bits,
        &probabilities[kind],
        around,
        first,
        steps,
        coefficients,
      );

      *above = u8::from(end != 0);
      *left = *above;
      if end != 0 || coefficients[0] != 0 {
        residue.set |= 1 << block;
        residue.several |= u32::from(end > 1) << block;
      }
    }
  }
}

/// Reads a block's coefficients from `place` on, and returns their end, or zero for none.
#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
fn read_coefficients(
  bits: &mut Bits<'_>,
  probabilities: &Places,
  around: usize,
  mut place: usize,
  steps: [i32; 2],
  block: &mut [i16; 16],
) -> usize {
  let of = |place: usize, last: usize| &probabilities[place][last];
  let mut next = of(place, around);
  let first = place;

  while place < 16 && bits.read(next[0]) {
    while !bits.read(next[1]) {
      place += 1;
      if place == 16 {
        return 16;
      }
      next = of(place, 0);
    }

    let mut value = 1;
    let mut last = 1;

    if bits.read(next[2]) {
      last = 2;
      value = read_above_one(bits, next);
    }
    block[usize::from(ZIGZAG[place] & 15)] =
      (bits.coefficient(value) * steps[usize::from(place > 0)]) as i16;
    place += 1;
    next = of(place, last);
  }
  if place > first { place } else { 0 }
}

#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn read_above_one(bits: &mut Bits<'_>, probabilities: &[u8; 11]) -> i32 {
  let mut is_set = |probability| {
    #[cfg(target_arch = "wasm32")]
    let bit = bits.is_set(probability);
    #[cfg(not(target_arch = "wasm32"))]
    let bit = bits.read(probability);
    i32::from(bit)
  };

  if is_set(probabilities[3]) == 0 {
    return if is_set(probabilities[4]) == 0 {
      2
    } else {
      3 + is_set(probabilities[5])
    };
  }
  if is_set(probabilities[6]) == 0 {
    return if is_set(probabilities[7]) == 0 {
      5 + is_set(159)
    } else {
      7 + 2 * is_set(165) + is_set(145)
    };
  }

  let high = is_set(probabilities[8]);
  let range = 2 * high + is_set(probabilities[9 + high as usize]);

  3 + (8 << range)
    + LARGE[range as usize]
      .iter()
      .fold(0, |value, &probability| value * 2 + is_set(probability))
}

/// Spreads the averages of a unit's blocks over their first coefficients.
fn block_averages(averages: [i16; 16]) -> [i16; 16] {
  walsh(averages.map(i32::from)).map(|value| ((value + 3) >> 3) as i16)
}

fn walsh(mut values: [i32; 16]) -> [i32; 16] {
  for _ in 0..2 {
    let mut result = [0; 16];
    for (x, &[a, b, c, d]) in values.as_chunks::<4>().0.iter().enumerate() {
      let (sum, difference) = (a + d, a - d);
      result[x] = sum + b + c;
      result[x + 4] = difference + b - c;
      result[x + 8] = sum - b - c;
      result[x + 12] = difference - b + c;
    }
    values = result;
  }
  values
}

/// Adds the samples a block's coefficients stand for, whatever their size.
#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
fn add_scalar(samples: &mut [u8], stride: usize, block: &[i16; 16]) {
  let cosine = |value: i32| value + (value.wrapping_mul(20091) >> 16);
  let sine = |value: i32| value.wrapping_mul(35468) >> 16;
  let mut block = block.map(i32::from);

  for (step, others, shift) in [(4, 1, 0), (1, 4, 3)] {
    let rounding = 1 << shift >> 1;

    for start in (0..4).map(|index| index * others) {
      let [a, b, c, d] = array::from_fn(|index| block[start + index * step]);
      let (sum, difference) = (a + c + rounding, a - c + rounding);
      let (outer, inner) = (cosine(b) + sine(d), sine(b) - cosine(d));

      block[start] = (sum + outer) >> shift;
      block[start + step] = (difference + inner) >> shift;
      block[start + 2 * step] = (difference - inner) >> shift;
      block[start + 3 * step] = (sum - outer) >> shift;
    }
  }
  for (row, residue) in samples.chunks_mut(stride).zip(block.as_chunks::<4>().0) {
    for (sample, residue) in row.iter_mut().zip(residue) {
      *sample = (i32::from(*sample) + residue).clamp(0, 255) as u8;
    }
  }
}

/// The averages of two neighbors of an edge from 16 on, and those of three before. Sixteen
/// samples are worked on at once in the bits of an integer.
#[inline(always)]
fn averages(edge: &[u8; 16]) -> [u8; 32] {
  const HALF: u128 = u128::from_le_bytes([0x7F; 16]);
  let a = u128::from_le_bytes(*edge);
  let (b, c) = (a >> 8, a >> 16);
  let up = |x: u128, y: u128| (x | y) - (((x ^ y) >> 1) & HALF);
  let outer = (a & c) + (((a ^ c) >> 1) & HALF);
  let mut averages = [0; 32];

  averages[..16].copy_from_slice(&up(outer, b).to_le_bytes());
  averages[16..].copy_from_slice(&up(a, b).to_le_bytes());
  averages
}

impl Plane {
  /// Two rows of units and the overlap needed for the chroma blend.
  fn new(across: usize, size: usize) -> Self {
    let stride = across * size + 1;
    let mut samples = vec![0; stride * (2 * size + size / 2 + 1)];

    for row in samples.chunks_exact_mut(stride) {
      row[0] = LEFT;
    }

    samples[size / 2 * stride..][..stride].fill(ABOVE);
    Self {
      samples,
      stride,
      size,
      top: 0,
    }
  }

  fn at(&self, x: usize, y: usize) -> usize {
    (y + self.size / 2 + 1 - self.top) * self.stride + x + 1
  }

  /// The first `width` samples of row `y`.
  fn row(&self, y: usize, width: usize) -> &[u8] {
    &self.samples[self.at(0, y)..][..width]
  }

  /// Retain the decoded row and the overlap for filtering and chroma interpolation.
  fn advance(&mut self) {
    self.samples.copy_within(self.size * self.stride.., 0);
    self.top += self.size;
  }

  /// Predicts a unit of `size` samples across and down from those around.
  #[inline(always)]
  fn predict(&mut self, (x, y): (usize, usize), size: usize, mode: u8) {
    self.predict_block(self.at(x * size, y * size), size, mode, [y > 0, x > 0]);
  }

  /// Predicts `size` samples across and down from the row above, the column to the left, or both.
  /// An average leaves out a side that is not there.
  #[cfg_attr(target_arch = "wasm32", inline(never))]
  #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
  fn predict_block(&mut self, start: usize, size: usize, mode: u8, sides: [bool; 2]) {
    let stride = self.stride;
    let (before, rows) = self.samples.split_at_mut(start - 1);
    let above = &before[start - stride..][..size];
    let corner = i32::from(before[start - stride - 1]);

    if mode == DC {
      let mut sum = 0;

      if sides[0] {
        sum += above.iter().map(|&sample| u32::from(sample)).sum::<u32>();
      }
      if sides[1] {
        sum += (0..size).map(|y| u32::from(rows[y * stride])).sum::<u32>();
      }

      let count = size as u32 * sides.map(u32::from).iter().sum::<u32>();
      let level = (sum + count / 2).checked_div(count).unwrap_or(128);

      for row in rows.chunks_mut(stride).take(size) {
        row[1..=size].fill(level as u8);
      }
      return;
    }

    for row in rows.chunks_mut(stride).take(size) {
      let [left, row @ ..] = &mut row[..=size] else {
        continue;
      };

      match mode {
        VERTICAL => row.copy_from_slice(above),
        HORIZONTAL => row.fill(*left),
        _ => {
          let change = i32::from(*left) - corner;

          for (sample, &above) in row.iter_mut().zip(above) {
            *sample = (i32::from(above) + change).clamp(0, 255) as u8;
          }
        }
      }
    }
  }

  /// Predicts each small block of a unit from those before it, and adds its residue.
  #[cfg_attr(target_arch = "wasm32", inline(never))]
  fn read_small_blocks(
    &mut self,
    (x, y): (usize, usize),
    across: usize,
    modes: &[u8; 16],
    residue: &mut Residue,
  ) {
    let start = self.at(x * 16, y * 16);
    let above = start - self.stride + 16;
    // The blocks on the right all continue the row above the unit.
    let beyond = if y == 0 {
      [ABOVE; 4]
    } else if x + 1 == across {
      [self.samples[above - 1]; 4]
    } else {
      array::from_fn(|index| self.samples[above + index])
    };

    for (index, &mode) in modes.iter().enumerate() {
      let (column, row) = (index % 4, index / 4);
      let start = start + (row * self.stride + column) * 4;

      if matches!(mode, DC | GRADIENT) {
        self.predict_block(start, 4, mode, [true; 2]);
      } else {
        let edge = self.edge(start, (column == 3).then_some(beyond));

        self.predict_from(start, mode, &edge);
      }
      self.add(start, residue, index);
    }
  }

  /// The samples around a small block, from the lowest to the left, which comes three times, over
  /// the corner to the last of eight above, which comes twice.
  #[cfg_attr(target_arch = "wasm32", inline(never))]
  fn edge(&self, start: usize, beyond: Option<[u8; 4]>) -> [u8; 16] {
    let above = start - self.stride;
    let mut edge = [0; 16];

    for (index, sample) in edge[2..6].iter_mut().enumerate() {
      *sample = self.samples[start - 1 + (3 - index) * self.stride];
    }
    edge[0] = edge[2];
    edge[1] = edge[2];
    edge[6..11].copy_from_slice(&self.samples[above - 1..above + 4]);
    edge[11..15].copy_from_slice(match &beyond {
      Some(beyond) => beyond,
      None => &self.samples[above + 4..above + 8],
    });
    edge[15] = edge[14];
    edge
  }

  /// Predicts a small block from the averages of `edge` that `mode` chooses.
  #[cfg_attr(target_arch = "wasm32", inline(never))]
  fn predict_from(&mut self, start: usize, mode: u8, edge: &[u8; 16]) {
    let averages = averages(edge);
    let chosen = &AVERAGES[usize::from(mode - VERTICAL)];

    for (y, chosen) in chosen.as_chunks::<4>().0.iter().enumerate() {
      let row = chosen.map(|index| averages[usize::from(index & 31)]);

      self.samples[start + y * self.stride..][..4].copy_from_slice(&row);
    }
  }

  /// Adds the residue of the small blocks of a unit, `count` across and down, from `first` on.
  #[cfg_attr(target_arch = "wasm32", inline(never))]
  fn add_blocks(
    &mut self,
    (x, y): (usize, usize),
    count: usize,
    residue: &mut Residue,
    first: usize,
  ) {
    let start = self.at(x * count * 4, y * count * 4);

    for index in 0..count * count {
      let start = start + (index / count * self.stride + index % count) * 4;

      self.add(start, residue, first + index);
    }
  }

  #[inline(always)]
  fn add_block(&mut self, start: usize, block: &[i16; 16]) {
    let samples = &mut self.samples[start..];

    if !vector::add(samples, self.stride, block) {
      add_scalar(samples, self.stride, block);
    }
  }

  /// Adds what a block of the residue holds, if anything, and clears it.
  #[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
  fn add(&mut self, start: usize, residue: &mut Residue, block: usize) {
    let bit = 1 << block;

    if residue.set & bit == 0 {
      return;
    }

    let coefficients = &mut residue.blocks[block];

    if residue.several & bit != 0 {
      self.add_block(start, coefficients);
      *coefficients = [0; 16];
    } else {
      let level = (i32::from(mem::take(&mut coefficients[0])) + 4) >> 3;
      let [up, down] = [level, -level].map(|by| by.clamp(0, 255) as u8);

      for row in self.samples[start..].chunks_mut(self.stride).take(4) {
        for sample in &mut row[..4] {
          *sample = sample.saturating_add(up).saturating_sub(down);
        }
      }
    }
    residue.set &= !bit;
    residue.several &= !bit;
  }
}

/// Writes two samples for each of a row, blended with those beside it and in the row `far`.
#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn widen(near: &[u8], far: &[u8], sums: &mut [u16], output: &mut [u8]) {
  for ((sum, &near), &far) in sums.iter_mut().zip(near).zip(far) {
    *sum = 3 * u16::from(near) + u16::from(far);
  }

  let blend = |near: u16, far: u16| ((3 * near + far + 8) >> 4) as u8;
  let last = sums.len() - 1;
  let output = output.as_chunks_mut::<2>().0;

  output[0][0] = blend(sums[0], sums[0]);
  output[last][1] = blend(sums[last], sums[last]);
  for index in 0..last {
    output[index][1] = blend(sums[index], sums[index + 1]);
    output[index + 1][0] = blend(sums[index + 1], sums[index]);
  }
}

#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn convert(luma: &[u8], [blue, red]: [&[u8]; 2], pixels: &mut Vec<Pixel>) {
  let (whole, rest) = luma.as_chunks::<16>();

  for ((luma, blue), red) in whole.iter().zip(blue.as_chunks().0).zip(red.as_chunks().0) {
    let mut output = [[0; 4]; 16];

    vector::store(&mut output, luma, blue, red);
    pixels.extend_from_slice(&output);
  }

  let done = luma.len() - rest.len();

  for ((&luma, &blue), &red) in rest.iter().zip(&blue[done..]).zip(&red[done..]) {
    pixels.push(color(luma, blue, red));
  }
}

#[cold]
#[inline(never)]
#[optimize(size)]
#[cfg(any(feature = "webp", test))]
fn push_upscale_rows(
  planes: &[Plane; 3],
  sizes: &[(usize, usize); 3],
  scalers: &mut [scale::Scaler; 3],
  rows_range: std::ops::Range<usize>,
  row_buf: &mut [u8],
  out_y: &mut [usize; 3],
  pixels: &mut [Pixel],
) {
  let w = row_buf.len();
  for row in rows_range {
    for (channel, (scaler, plane)) in scalers.iter_mut().zip(planes).enumerate() {
      let rows = 16 / plane.size;
      if row % rows == 0 {
        scaler.start_upscale_row(plane.row(row / rows, sizes[channel].0));
        while scaler.next_upscale_row(row_buf) {
          let base = out_y[channel] * w;
          for (pixel, &value) in pixels[base..base + w].iter_mut().zip(row_buf.iter()) {
            pixel[channel] = value;
          }
          out_y[channel] += 1;
        }
      }
    }
  }
}

#[cfg(any(feature = "webp", test))]
#[cold]
#[inline(never)]
#[optimize(size)]
fn finish_upscale_pixels(pixels: &mut [Pixel]) {
  for pixel in pixels {
    *pixel = color(pixel[0], pixel[1], pixel[2]);
  }
}

#[inline]
fn color(luma: u8, blue: u8, red: u8) -> Pixel {
  let scaled = |value: u8, by: i32| (i32::from(value) * by) >> 8;
  let channel = |value: i32| (value >> 6).clamp(0, 255) as u8;
  let luma = scaled(luma, 19077);

  [
    channel(luma + scaled(red, 26149) - 14234),
    channel(luma - scaled(blue, 6419) - scaled(red, 13320) + 8708),
    channel(luma + scaled(blue, 33050) - 17685),
    255,
  ]
}

/// The coefficients of a unit that are still to be added. All blocks without a bit are zero.
#[derive(Default)]
struct Residue {
  blocks: [[i16; 16]; 24],
  /// A bit for each block that changes its samples, and for each with more than its average.
  set: u32,
  several: u32,
}

#[cfg(test)]
mod tests {
  use std::array;

  use super::{Bits, Plane, add_scalar, color, convert, read, size, vector};

  #[test]
  fn inverse_matches_scalar() {
    let mut seed = 0x9e3779b9u32;
    for case in 0..4096 {
      let block = array::from_fn(|i| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        match case {
          0 => [2047, -2048][i % 2],
          1 => 2047,
          2 => -2048,
          3 => 0,
          4 => i16::MIN,
          5 => i16::MAX,
          _ => (seed as i16) >> 4,
        }
      });
      let mut p = Plane::new(1, 16);
      for (i, v) in p.samples.iter_mut().enumerate() {
        *v = (i as u8).wrapping_add(seed as u8);
      }
      let mut expected = p.samples.clone();
      let start = p.at(0, 0);
      if vector::add(&mut p.samples[start..], p.stride, &block) {
        add_scalar(&mut expected[start..], p.stride, &block);
      }
      assert_eq!(p.samples, expected, "case {case}");
    }
  }

  #[test]
  fn rgb_matches_scalar_with_padded_chroma() {
    let luma: Vec<_> = (0..=255).collect();
    let mut lines = [vec![0; 256], vec![0; 256]];
    let mut pixels = Vec::new();
    for blue in [0, 1, 63, 127, 128, 192, 254, 255] {
      lines[0].fill(blue);
      for red in 0..=255 {
        lines[1].fill(red);
        for n in [1, 15, 16, 17, 31, 32, 255, 256] {
          pixels.clear();
          convert(&luma[..n], [&lines[0], &lines[1]], &mut pixels);
          for (i, pixel) in pixels[..n].iter().enumerate() {
            assert_eq!(*pixel, color(i as u8, blue, red));
          }
        }
      }
    }
  }

  #[test]
  fn range_decisions_match_the_normalized_interval() {
    for range in 127..=255u32 {
      for probability in 0..=255u8 {
        let split = 1 + ((range * u32::from(probability)) >> 8);
        for value in [0, split - 1, split, range] {
          let mut bits = Bits::new(&[]);
          bits.range = range;
          bits.count = 55;
          bits.value = (u64::from(value) << 55) | ((1 << 55) - 1);
          let mut expected = bits.value;
          let high = value >= split;
          let mut width = if high {
            expected -= u64::from(split) << 55;
            range + 1 - split
          } else {
            split
          };
          let mut count = 55;
          while width < 128 {
            width *= 2;
            count -= 1;
          }
          assert_eq!(bits.read(probability), high);
          assert_eq!(
            (bits.range, bits.count, bits.value),
            (width - 1, count, expected)
          );
        }
      }
    }
  }

  #[test]
  fn scaled_zero_height_and_vertical_upscale() {
    let file = include_bytes!("../../../tests/webp/reference/scaled-lossy.webp");
    let mut rest = &file[12..];
    let vp8 = loop {
      let (id, tail) = rest.split_first_chunk::<4>().unwrap();
      let (len, tail) = tail.split_first_chunk::<4>().unwrap();
      let len = u32::from_le_bytes(*len) as usize;
      if id == b"VP8 " {
        break &tail[..len];
      }
      rest = &tail[len + (len & 1)..];
    };
    let dims = size(vp8).unwrap();

    assert!(read(vp8, dims, Some((10, 0))).unwrap().is_empty());

    let narrow = (dims.0 / 2).max(1);
    let tall = dims.1 * 3;
    let same_h = read(vp8, dims, Some((narrow, dims.1))).unwrap();
    let mixed = read(vp8, dims, Some((narrow, tall))).unwrap();
    assert_eq!(mixed.len(), narrow * tall);
    assert_eq!(&mixed[..narrow], &same_h[..narrow]);
    assert_eq!(
      &mixed[narrow * (tall - 1)..],
      &same_h[narrow * (dims.1 - 1)..]
    );

    let grown = read(vp8, dims, Some((dims.0, tall))).unwrap();
    assert_eq!(grown.len(), dims.0 * tall);
    let full = read(vp8, dims, Some(dims)).unwrap();
    assert_eq!(&grown[..dims.0], &full[..dims.0]);
    assert_eq!(
      &grown[dims.0 * (tall - 1)..],
      &full[dims.0 * (dims.1 - 1)..]
    );
  }
}
