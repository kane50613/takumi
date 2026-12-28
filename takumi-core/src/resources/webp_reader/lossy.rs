//! Lossy WebP data, which is a key frame of [VP8](https://www.rfc-editor.org/rfc/rfc6386).

#[cfg(feature = "webp")]
pub(crate) mod writer;

#[cfg(any(
  all(target_arch = "x86_64", target_feature = "sse2"),
  all(target_arch = "aarch64", target_feature = "neon"),
  all(target_arch = "wasm32", target_feature = "simd128")
))]
mod edges;
#[cfg(any(
  all(target_arch = "x86_64", target_feature = "sse2"),
  all(target_arch = "aarch64", target_feature = "neon"),
  all(target_arch = "wasm32", target_feature = "simd128")
))]
mod inverse;
use std::array;

use super::{lossless::Pixel, scale};
use crate::resources::image_decoder::DecodeFailure::{self, Malformed, Truncated, Unsupported};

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
  target: Option<(usize, usize)>,
) -> Result<Vec<Pixel>, DecodeFailure> {
  if self::size(data)? != size {
    return Err(Malformed);
  }

  Frame::new(data, size)?.read(size, target)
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
  /// The interval width minus one, as in libwebp's VP8GetBit.
  range: u32,
  /// The bits of `value` below the range's.
  count: i32,
  /// Whether a zero already stands in for the byte after the end.
  has_padding: bool,
  is_past_end: bool,
}

impl<'a> Bits<'a> {
  fn new(input: &'a [u8]) -> Self {
    Self {
      input,
      value: 0,
      range: 254,
      count: -8,
      has_padding: false,
      is_past_end: false,
    }
  }

  #[cold]
  #[inline(never)]
  fn last_byte(mut self) -> Self {
    let byte = match self.input.split_first() {
      Some((&byte, rest)) => {
        self.input = rest;
        byte
      }
      None => {
        self.is_past_end = self.has_padding;
        self.has_padding = true;
        0
      }
    };

    self.value = self.value << 8 | u64::from(byte);
    self.count += 8;
    self
  }

  /// Whether the next bit is set, which is likelier the lower `probability` is.
  #[inline(never)]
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
    const SHIFT: [u8; 256] = {
      let mut shifts = [0; 256];
      let mut i = 1;
      while i < shifts.len() {
        shifts[i] = (i as u8).leading_zeros() as u8;
        i += 1;
      }
      shifts
    };

    let range = self.range;
    self.refill();
    let split = (range * u32::from(probability)) >> 8;
    let bit = (self.value >> self.count) as u32 > split;
    let mask = 0_u32.wrapping_sub(u32::from(bit));
    let width = if bit { range - split } else { split + 1 };
    self.value -= u64::from((split + 1) & mask) << self.count;
    let shift = SHIFT[width as u8 as usize];
    self.range = (width << shift) - 1;
    self.count -= i32::from(shift);
    bit
  }

  /// libwebp's VP8GetSigned always consumes one bit, even outside the coder's range.
  #[inline(always)]
  fn coefficient(&mut self, magnitude: i32) -> i32 {
    self.refill();
    let split = self.range >> 1;
    let value = (self.value >> self.count) as u32;
    let mask = split.wrapping_sub(value).cast_signed() >> 31;
    self.value -= u64::from((split + 1) & mask.cast_unsigned()) << self.count;
    self.range = self.range.wrapping_add_signed(mask) | 1;
    self.count -= 1;
    (magnitude ^ mask) - mask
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
    if self.is_past_end {
      Err(Truncated)
    } else {
      Ok(())
    }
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

/// What a large block needs after its pixels are read.
#[derive(Clone, Copy, Default)]
struct Unit {
  segment: u8,
  has_small_blocks: bool,
  /// Whether any of its blocks changed what was predicted.
  has_residue: bool,
}

/// A row of units and the overlap still needed by filtering and chroma interpolation.
struct Plane {
  samples: Vec<u8>,
  stride: usize,
  size: usize,
  top: usize,
  /// The last line before filtering, needed for prediction of the next row.
  above: Vec<u8>,
}

struct Frame<'a> {
  bits: Bits<'a>,
  partitions: Vec<Bits<'a>>,
  units: (usize, usize),
  has_segments: bool,
  updates_segments: bool,
  segments: [Segment; 4],
  segment_probabilities: [u8; 3],
  has_simple_filter: bool,
  filter_level: i32,
  sharpness: i32,
  /// How far the filter's level moves for a key frame, and for one with small blocks.
  filter_moves: [i32; 2],
  probabilities: Box<Probabilities>,
  /// The probability that a unit has coefficients, when some have none.
  skip_probability: Option<u8>,
  read_units: Vec<Unit>,
  planes: [Plane; 3],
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

impl<'a> Frame<'a> {
  fn new(data: &'a [u8], (width, height): (usize, usize)) -> Result<Self, DecodeFailure> {
    let units = (width.div_ceil(16), height.div_ceil(16));
    let first_size = (u32::from_le_bytes([data[0], data[1], data[2], 0]) >> 5) as usize;
    let (first, rest) = data[10..].split_at_checked(first_size).ok_or(Truncated)?;
    let mut bits = Bits::new(first);

    if bits.flag() {
      return Err(Malformed);
    }
    // Whether samples need clamping, which costs nothing to do always.
    bits.flag();

    let mut frame = Self {
      has_segments: bits.flag(),
      bits,
      partitions: Vec::new(),
      units,
      updates_segments: false,
      segments: [Segment::default(); 4],
      segment_probabilities: [255; 3],
      has_simple_filter: false,
      filter_level: 0,
      sharpness: 0,
      filter_moves: [0; 2],
      probabilities: Box::new(DEFAULT_PROBABILITIES),
      skip_probability: None,
      read_units: Vec::with_capacity(units.0),
      planes: [
        Plane::new(units.0, 16),
        Plane::new(units.0, 8),
        Plane::new(units.0, 8),
      ],
    };

    frame.read_header(rest)?;
    Ok(frame)
  }

  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  fn read_header(&mut self, rest: &'a [u8]) -> Result<(), DecodeFailure> {
    let bits = &mut self.bits;
    let mut has_absolute_segments = self.has_segments;

    if self.has_segments {
      self.updates_segments = bits.flag();
      if bits.flag() {
        has_absolute_segments = bits.flag();
        for segment in &mut self.segments {
          segment.quantizer = bits.signed(7);
        }
        for segment in &mut self.segments {
          segment.filter_level = bits.signed(6);
        }
      }
      if self.updates_segments {
        for probability in &mut self.segment_probabilities {
          if bits.flag() {
            *probability = bits.number(8) as u8;
          }
        }
      }
    }

    self.has_simple_filter = bits.flag();
    self.filter_level = bits.number(6);
    self.sharpness = bits.number(3);
    if bits.flag() && bits.flag() {
      let moves: [i32; 8] = array::from_fn(|_| bits.signed(6));

      self.filter_moves = [moves[0], moves[4]];
    }

    let count = 1 << bits.number(2);
    let (sizes, mut rest) = rest.split_at_checked(3 * (count - 1)).ok_or(Truncated)?;

    for &[a, b, c] in sizes.as_chunks().0 {
      let size = u32::from_le_bytes([a, b, c, 0]) as usize;
      let (partition, after) = rest.split_at_checked(size).ok_or(Truncated)?;

      self.partitions.push(Bits::new(partition));
      rest = after;
    }
    self.partitions.push(Bits::new(rest));

    let base = bits.number(7);
    let moves: [i32; 5] = array::from_fn(|_| bits.signed(4));

    for segment in &mut self.segments {
      if !has_absolute_segments {
        segment.quantizer += base;
        if self.has_segments {
          segment.filter_level += self.filter_level;
        }
      }
      if !self.has_segments {
        segment.filter_level = self.filter_level;
      }

      segment.set_steps(moves);
    }

    // Whether later frames keep these probabilities.
    bits.flag();
    for (probability, &update) in self
      .probabilities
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
    if bits.flag() {
      self.skip_probability = Some(bits.number(8) as u8);
    }
    bits.check()
  }

  /// Converts the rows no later edge can reach before reusing their plane storage.
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  fn read(
    &mut self,
    (width, height): (usize, usize),
    target: Option<(usize, usize)>,
  ) -> Result<Vec<Pixel>, DecodeFailure> {
    let (w, h) = target.unwrap_or((width, height));
    let mut pixels = vec![[0; 4]; w * h];

    let (chroma_width, chroma_height) = (width.div_ceil(2), height.div_ceil(2));
    let mut scalers = target.map(|target| {
      [
        (width, height),
        (chroma_width, chroma_height),
        (chroma_width, chroma_height),
      ]
      .map(|size| scale::Scaler::new(size, target))
    });
    let mut lines = [vec![0; chroma_width * 2], vec![0; chroma_width * 2]];
    let mut sums = vec![0; chroma_width];

    let mut written = 0;
    let (across, down) = self.units;
    let mut modes_above = vec![[DC; 4]; across];
    let mut has_coefficients_above = vec![[0; 9]; across];

    for y in 0..down {
      let partition = y % self.partitions.len();
      let mut modes_left = [DC; 4];
      let mut has_coefficients_left = [0; 9];

      for x in 0..across {
        let mut unit = Unit::default();
        let mut residue = [Residue::Empty; 24];
        let mut modes = [DC; 16];
        let bits = &mut self.bits;

        if self.updates_segments {
          let [first, low, high] = self.segment_probabilities;

          unit.segment = if bits.is_set(first) {
            2 + u8::from(bits.is_set(high))
          } else {
            u8::from(bits.is_set(low))
          };
        }

        let is_empty = self
          .skip_probability
          .is_some_and(|probability| bits.is_set(probability));
        let luma_mode = if !bits.is_set(145) {
          unit.has_small_blocks = true;
          for (index, mode) in modes.iter_mut().enumerate() {
            let (above, left) = (&mut modes_above[x][index % 4], &mut modes_left[index / 4]);

            *mode = read_mode(
              bits,
              &MODE_PROBABILITIES[usize::from(*above)][usize::from(*left)],
            );
            *above = *mode;
            *left = *mode;
          }
          DC
        } else {
          let mode = read_unit_mode(bits, [156, 163, 128]);

          modes_above[x] = [mode; 4];
          modes_left = [mode; 4];
          mode
        };
        let chroma_mode = if !bits.is_set(142) {
          DC
        } else if !bits.is_set(114) {
          VERTICAL
        } else if !bits.is_set(183) {
          HORIZONTAL
        } else {
          GRADIENT
        };

        bits.check()?;

        let around = (&mut has_coefficients_above[x], &mut has_coefficients_left);

        if is_empty {
          // The averages of luma stay as they are for a unit without them.
          let kept = usize::from(unit.has_small_blocks);

          around.0[kept..].fill(0);
          around.1[kept..].fill(0);
        } else {
          let bits = &mut self.partitions[partition];
          let steps = &self.segments[usize::from(unit.segment)].steps;

          unit.has_residue = read_residue(
            bits,
            &self.probabilities,
            steps,
            unit.has_small_blocks,
            around,
            &mut residue,
          );
          bits.check()?;
        }

        let [luma, chroma @ ..] = &mut self.planes;

        if unit.has_small_blocks {
          luma.read_small_blocks((x, y), across, &modes, &residue);
        } else {
          luma.predict((x, y), 16, luma_mode);
          luma.add_blocks((x, y), 4, &residue);
        }
        for (plane, residue) in chroma.iter_mut().zip(residue[16..].chunks(4)) {
          plane.predict((x, y), 8, chroma_mode);
          plane.add_blocks((x, y), 2, residue);
        }
        self.read_units.push(unit);
      }

      for plane in &mut self.planes {
        plane.prepare_filter();
      }

      if w >= width * 3 / 4 || h >= height * 3 / 4 {
        self.smooth(y);
      }
      self.read_units.clear();

      // The next edge can change three chroma samples. Interpolation needs one more.
      let [luma, blue, red] = &self.planes;
      let end = if y + 1 == down { height } else { y * 16 + 8 };

      for row_index in written..end {
        if let Some(scalers) = &mut scalers {
          for (channel, (scaler, plane)) in scalers.iter_mut().zip(&self.planes).enumerate() {
            if channel != 0 && row_index % 2 != 0 {
              continue;
            }
            let (y, n) = if channel == 0 {
              (row_index, width)
            } else {
              (row_index / 2, chroma_width)
            };
            scaler.push(&plane.samples[plane.at(0, y)..][..n], |i, value| {
              pixels[i][channel] = value
            });
          }
          continue;
        }
        let pixels = &mut pixels[row_index * width..][..width];
        let near = row_index / 2;
        let far = if row_index % 2 == 0 {
          near.saturating_sub(1)
        } else {
          (near + 1).min(chroma_height - 1)
        };

        for (line, plane) in lines.iter_mut().zip([blue, red]) {
          let row = |y| &plane.samples[plane.at(0, y)..][..chroma_width];

          widen(row(near), row(far), &mut sums, line);
        }
        convert(
          &luma.samples[luma.at(0, row_index)..][..width],
          &lines,
          pixels,
        );
      }

      written = end;

      if y + 1 < down {
        for plane in &mut self.planes {
          plane.advance();
        }
      }
    }

    if target.is_some() {
      for pixel in &mut pixels {
        *pixel = color(pixel[0], pixel[1], pixel[2]);
      }
    }
    Ok(pixels)
  }

  /// Smooths the current row, including its shared edge with the preceding row.
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  fn smooth(&mut self, y: usize) {
    if self.filter_level == 0 {
      return;
    }

    for (x, unit) in self.read_units.iter().enumerate() {
      let segment = &self.segments[usize::from(unit.segment)];
      let mut level = segment.filter_level + self.filter_moves[0];

      if unit.has_small_blocks {
        level += self.filter_moves[1];
      }
      level = level.clamp(0, 63);
      if level == 0 {
        continue;
      }

      let mut inner = level;

      if self.sharpness > 0 {
        inner = (inner >> if self.sharpness > 4 { 2 } else { 1 }).min(9 - self.sharpness);
      }

      let filter = Filter {
        is_simple: self.has_simple_filter,
        is_wide: false,
        outer: 0,
        inner: inner.max(1),
        steep: if level >= 40 {
          2
        } else {
          i32::from(level >= 15)
        },
      };
      let unit_filter = Filter {
        is_wide: true,
        outer: (level + 2) * 2 + filter.inner,
        ..filter
      };
      let block_filter = Filter {
        outer: level * 2 + filter.inner,
        ..filter
      };
      let has_block_edges = unit.has_small_blocks || unit.has_residue;
      let groups = if self.has_simple_filter { 1 } else { 2 };

      let (luma, chroma) = self.planes.split_at_mut(1);
      for group in [luma, chroma].into_iter().take(groups) {
        let size = 16 / group.len();
        let start = group[0].at(x * size, y * size);
        for (exists, vertical, step) in [(x > 0, true, 1), (y > 0, false, group[0].stride)] {
          if exists {
            unit_filter.edge(group, start, vertical);
          }
          if has_block_edges {
            for offset in (4..size).step_by(4) {
              block_filter.edge(group, start + offset * step, vertical);
            }
          }
        }
      }
    }
  }
}

/// Reads the mode of a unit in one piece, past the first choice.
#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
fn read_unit_mode(bits: &mut Bits<'_>, [first, low, high]: [u8; 3]) -> u8 {
  if bits.is_set(first) {
    if bits.is_set(high) {
      GRADIENT
    } else {
      HORIZONTAL
    }
  } else if bits.is_set(low) {
    VERTICAL
  } else {
    DC
  }
}

/// Reads the mode of a small block.
#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
fn read_mode(bits: &mut Bits<'_>, probabilities: &[u8; 9]) -> u8 {
  /// Two for each choice. Those from 16 on are modes, the others the next choice.
  const CHOICES: [[u8; 2]; 9] = [
    [16, 1],
    [17, 2],
    [18, 3],
    [4, 6],
    [19, 5],
    [21, 22],
    [20, 7],
    [23, 8],
    [24, 25],
  ];
  let mut choice = 0;

  while choice < 16 {
    let index = usize::from(choice);

    choice = CHOICES[index][usize::from(bits.is_set(probabilities[index]))];
  }
  choice - 16
}

/// Reads the coefficients of a unit and turns them into what its blocks add. The flags around say
/// which blocks above and to the left have coefficients, first luma's averages, then the edges of
/// luma and of both chroma.
#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
fn read_residue(
  bits: &mut Bits<'_>,
  probabilities: &Probabilities,
  steps: &[[i32; 2]; 3],
  has_small_blocks: bool,
  (above, left): (&mut [u8; 9], &mut [u8; 9]),
  residue: &mut [Residue; 24],
) -> bool {
  let mut has_residue = false;
  let mut kind = 3;
  let mut dc = [0_i16; 16];

  if !has_small_blocks {
    let around = usize::from(above[0] + left[0]);
    let end = read_coefficients(bits, &probabilities[1], around, 0, steps[1], &mut dc);

    above[0] = u8::from(end != 0);
    left[0] = above[0];
    dc = block_averages(dc);
    kind = 0;
  }

  // The blocks of luma, then those of each chroma.
  for (first_block, first_flag, size) in [(0, 1, 4), (16, 5, 2), (20, 7, 2)] {
    let (kind, steps) = if size == 4 {
      (kind, steps[0])
    } else {
      (2, steps[2])
    };

    for y in 0..size {
      for x in 0..size {
        let (above, left) = (&mut above[first_flag + x], &mut left[first_flag + y]);
        let index = y * size + x;
        let mut coefficients = [0_i16; 16];
        if kind == 0 {
          coefficients[0] = dc[index];
        }
        let around = usize::from(*above + *left);
        let end = read_coefficients(
          bits,
          &probabilities[kind],
          around,
          usize::from(kind == 0),
          steps,
          &mut coefficients,
        );

        *above = u8::from(end != 0);
        *left = *above;

        if end != 0 || coefficients[0] != 0 {
          has_residue = true;
          residue[first_block + index] = if end <= 1 {
            Residue::Dc((i32::from(coefficients[0]) + 4) >> 3)
          } else {
            Residue::Ac(coefficients)
          };
        }
      }
    }
  }
  has_residue
}

/// Reads a block's coefficients from `place` on, and returns their end, or zero for none.
#[optimize(speed)]
fn read_coefficients(
  reader: &mut Bits<'_>,
  probabilities: &[[[u8; 11]; 3]; 8],
  around: usize,
  mut place: usize,
  steps: [i32; 2],
  block: &mut [i16; 16],
) -> usize {
  let bits = reader;
  let of = |place: usize, last: usize| &probabilities[usize::from(BANDS[place])][last];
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
    block[usize::from(ZIGZAG[place])] =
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

/// Turns a block's coefficients into the samples they add.
#[optimize(speed)]
fn transform(block: &mut [i32; 16]) {
  let cosine = |value: i32| value + (value.wrapping_mul(20091) >> 16);
  let sine = |value: i32| value.wrapping_mul(35468) >> 16;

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
}

impl Plane {
  /// Keeps half a unit above the current row plus a line for the chroma blend.
  fn new(across: usize, size: usize) -> Self {
    let stride = across * size + 1;
    let mut samples = vec![0; stride * (size + size / 2 + 1)];

    for row in samples.chunks_exact_mut(stride) {
      row[0] = LEFT;
    }

    samples[size / 2 * stride..][..stride].fill(ABOVE);
    Self {
      samples,
      stride,
      size,
      top: 0,
      above: vec![ABOVE; stride],
    }
  }

  fn at(&self, x: usize, y: usize) -> usize {
    (y + self.size / 2 + 1 - self.top) * self.stride + x + 1
  }

  /// Restores the filtered edge and saves this row's last line for prediction.
  fn prepare_filter(&mut self) {
    let start = self.size / 2 * self.stride;
    let last = self.samples.len() - self.stride;

    self.samples[start..][..self.stride].copy_from_slice(&self.above);
    self.above.copy_from_slice(&self.samples[last..]);
  }

  /// Brings the overlap forward and exposes the unfiltered line to the predictor.
  fn advance(&mut self) {
    let start = self.size / 2 * self.stride;

    self.samples.copy_within(self.size * self.stride.., 0);
    self.samples[start..][..self.stride].swap_with_slice(&mut self.above);
    self.top += self.size;
  }

  /// Predicts a unit of `size` samples across and down from those around.
  fn predict(&mut self, (x, y): (usize, usize), size: usize, mode: u8) {
    let start = self.at(x * size, y * size);
    let stride = self.stride;

    if mode == DC {
      let above = (y > 0).then(|| (0..size).map(|index| start - stride + index));
      let left = (x > 0).then(|| (0..size).map(|index| start - 1 + index * stride));
      let count = size * (usize::from(y > 0) + usize::from(x > 0));
      let sum: usize = above
        .into_iter()
        .flatten()
        .chain(left.into_iter().flatten())
        .map(|at| usize::from(self.samples[at]))
        .sum();
      let level = (sum + count / 2).checked_div(count).unwrap_or(128);

      for y in 0..size {
        self.samples[start + y * stride..][..size].fill(level as u8);
      }
      return;
    }
    self.predict_edge(start, size, mode);
  }

  /// Predicts `size` samples across and down from the row above, the column to the left, or both.
  #[optimize(speed)]
  fn predict_edge(&mut self, start: usize, size: usize, mode: u8) {
    let (before, rows) = self.samples.split_at_mut(start - 1);
    let above = &before[start - self.stride..][..size];
    let corner = i32::from(before[start - self.stride - 1]);

    for row in rows.chunks_mut(self.stride).take(size) {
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
  #[cfg_attr(target_arch = "wasm32", optimize(speed), inline(never))]
  fn read_small_blocks(
    &mut self,
    (x, y): (usize, usize),
    across: usize,
    modes: &[u8; 16],
    residue: &[Residue; 24],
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

    for (index, (&mode, residue)) in modes.iter().zip(residue).enumerate() {
      let (column, row) = (index % 4, index / 4);
      let start = start + (row * self.stride + column) * 4;

      if mode == GRADIENT {
        self.predict_edge(start, 4, mode);
      } else {
        let edge = self.edge(start, (column == 3).then_some(beyond));

        self.predict_small_block(start, mode, &edge);
      }
      self.add(start, residue);
    }
  }

  /// The samples around a small block, from the lowest to the left, which comes three times, over
  /// the corner to the last of eight above, which comes twice.
  #[cfg_attr(target_arch = "wasm32", optimize(speed), inline(never))]
  fn edge(&self, start: usize, beyond: Option<[u8; 4]>) -> [u8; 16] {
    let above = start - self.stride;
    let mut edge = [0; 16];

    for (index, sample) in edge[2..6].iter_mut().enumerate() {
      *sample = self.samples[start - 1 + (3 - index) * self.stride];
    }
    edge[0] = edge[2];
    edge[1] = edge[2];
    edge[6..11].copy_from_slice(&self.samples[above - 1..above + 4]);
    match beyond {
      Some(beyond) => edge[11..15].copy_from_slice(&beyond),
      None => edge[11..15].copy_from_slice(&self.samples[above + 4..above + 8]),
    }
    edge[15] = edge[14];
    edge
  }

  #[cfg_attr(target_arch = "wasm32", optimize(speed), inline(never))]
  fn predict_small_block(&mut self, start: usize, mode: u8, edge: &[u8; 16]) {
    let sample = |index: u8| u32::from(edge[usize::from(index)]);

    if mode == DC {
      let sum: u32 = (2..6).chain(7..11).map(sample).sum();

      for y in 0..4 {
        self.samples[start + y * self.stride..][..4].fill(((sum + 4) >> 3) as u8);
      }
      return;
    }

    for (y, averages) in AVERAGES[usize::from(mode - VERTICAL)]
      .as_chunks::<4>()
      .0
      .iter()
      .enumerate()
    {
      let row = &mut self.samples[start + y * self.stride..][..4];

      for (output, &average) in row.iter_mut().zip(averages) {
        let first = average & 15;

        *output = if average >= 16 {
          (sample(first) + sample(first + 1) + 1) >> 1
        } else {
          (sample(first) + 2 * sample(first + 1) + sample(first + 2) + 2) >> 2
        } as u8;
      }
    }
  }

  /// Adds the residue of the small blocks of a unit, `count` across and down.
  #[cfg_attr(target_arch = "wasm32", optimize(speed), inline(never))]
  fn add_blocks(&mut self, (x, y): (usize, usize), count: usize, residue: &[Residue]) {
    let start = self.at(x * count * 4, y * count * 4);

    for (index, residue) in residue.iter().take(count * count).enumerate() {
      self.add(
        start + (index / count * self.stride + index % count) * 4,
        residue,
      );
    }
  }

  #[optimize(speed)]
  fn add(&mut self, start: usize, residue: &Residue) {
    let values = match residue {
      Residue::Empty => return,
      Residue::Dc(v) => [*v; 16],
      Residue::Ac(block) => {
        #[cfg(any(
          all(target_arch = "x86_64", target_feature = "sse2"),
          all(target_arch = "aarch64", target_feature = "neon"),
          all(target_arch = "wasm32", target_feature = "simd128")
        ))]
        if inverse::add(&mut self.samples[start..], self.stride, block) {
          return;
        }
        let mut b = block.map(i32::from);
        transform(&mut b);
        b
      }
    };
    self.add_pixels(start, &values);
  }
  fn add_pixels(&mut self, start: usize, residue: &[i32; 16]) {
    for (row, residue) in self.samples[start..]
      .chunks_mut(self.stride)
      .zip(residue.as_chunks::<4>().0)
    {
      if let Some(row) = row.first_chunk_mut::<4>() {
        *row = array::from_fn(|x| (i32::from(row[x]) + residue[x]).clamp(0, 255) as u8);
      }
    }
  }
}

/// How the samples over an edge between blocks move toward each other.
#[derive(Clone, Copy)]
struct Filter {
  is_simple: bool,
  /// Whether the edge lies between units, where more samples move.
  is_wide: bool,
  /// The greatest difference over the edge, and between its neighbors, that is smoothed.
  outer: i32,
  inner: i32,
  /// The difference beyond which only the samples at the edge move.
  steep: i32,
}

impl Filter {
  /// The simple and macroblock filters use signed intermediates up to 16 bits.
  #[inline(never)]
  #[optimize(speed)]
  fn apply<const N: usize>(&self, rows: &mut [[u8; N]; 8]) {
    let [p3, p2, p1, p0, q0, q1, q2, q3] = rows;

    if p0 == q0 && p1 == q1 {
      return;
    }

    for lane in 0..N {
      let left3 = i16::from(p3[lane]);
      let left2 = i16::from(p2[lane]);
      let left1 = i16::from(p1[lane]);
      let left = i16::from(p0[lane]);
      let right = i16::from(q0[lane]);
      let right1 = i16::from(q1[lane]);
      let right2 = i16::from(q2[lane]);
      let right3 = i16::from(q3[lane]);
      let inner = (left3 - left2)
        .abs()
        .max((left2 - left1).abs())
        .max((left1 - left).abs())
        .max((right - right1).abs())
        .max((right1 - right2).abs())
        .max((right2 - right3).abs());
      let enabled = (2 * (left - right).abs() + (left1 - right1).abs() / 2 <= self.outer as i16)
        & (self.is_simple | (inner <= self.inner as i16));
      let steep =
        self.is_simple | ((left1 - left).abs().max((right1 - right).abs()) > self.steep as i16);
      let wide = self.is_wide & !steep;
      let limit = |x: i16| x.clamp(-128, 127);
      let slope = limit(
        (if steep | wide {
          limit(left1 - right1)
        } else {
          0
        }) + 3 * (right - left),
      );
      let slope = if enabled { slope } else { 0 };
      let half = limit(slope + 4) >> 3;
      let narrow = if steep { 0 } else { (half + 1) >> 1 };
      let outer = if wide { (slope * 9 + 63) >> 7 } else { 0 };
      let mid = if wide { (slope * 18 + 63) >> 7 } else { narrow };
      let center = (slope * 27 + 63) >> 7;
      let plus = if wide { center } else { limit(slope + 3) >> 3 };
      let minus = if wide { center } else { half };
      let pixel = |v: i16| v.clamp(0, 255) as u8;

      p2[lane] = pixel(left2 + outer);
      p1[lane] = pixel(left1 + mid);
      p0[lane] = pixel(left + plus);
      q0[lane] = pixel(right - minus);
      q1[lane] = pixel(right1 - mid);
      q2[lane] = pixel(right2 - outer);
    }
  }

  #[cfg(any(
    all(target_arch = "x86_64", target_feature = "sse2"),
    all(target_arch = "aarch64", target_feature = "neon"),
    all(target_arch = "wasm32", target_feature = "simd128")
  ))]
  #[cfg_attr(target_arch = "wasm32", inline(never), optimize(speed))]
  #[cfg_attr(not(target_arch = "wasm32"), inline)]
  fn packed_edge(&self, planes: &mut [Plane], start: usize, vertical: bool) {
    let Some((first, rest)) = planes.split_first_mut() else {
      return;
    };
    let stride = first.stride;
    let origin = start - if vertical { 4 } else { 4 * stride };
    let first = &mut first.samples[origin..];
    let second = rest.first_mut().map(|p| &mut p.samples[origin..]);
    // Vertical luma spans two sets of eight rows. Chroma pairs U and V instead.
    let (first, mut second) = if vertical && second.is_none() {
      let (a, b) = first.split_at_mut(8 * stride);
      (a, Some(b))
    } else {
      (first, second)
    };
    let mut rows = [[0u8; 16]; 8];
    for (i, row) in rows.iter_mut().enumerate() {
      let at = i * stride;
      if let Some(plane) = second.as_ref() {
        row[..8].copy_from_slice(&first[at..][..8]);
        row[8..].copy_from_slice(&plane[at..][..8]);
      } else {
        row.copy_from_slice(&first[at..][..16]);
      }
    }
    if vertical {
      rows = edges::transpose(rows);
    }
    if self.is_wide || self.is_simple {
      self.apply(&mut rows);
    } else {
      let [a, b, c, d, e, f, g, h] = &mut rows;
      for i in 0..16 {
        let close = b[i].abs_diff(c[i]).max(f[i].abs_diff(g[i]));
        let steep = c[i].abs_diff(d[i]).max(e[i].abs_diff(f[i]));
        let inner = steep
          .max(close)
          .max(a[i].abs_diff(b[i]))
          .max(g[i].abs_diff(h[i]));
        let delta = d[i].abs_diff(e[i]);
        let outer = delta
          .saturating_add(delta)
          .saturating_add(c[i].abs_diff(f[i]) >> 1);
        let enabled = (inner <= self.inner as u8) & (outer <= self.outer as u8);
        let high = steep > self.steep as u8;
        let sign = |x: u8| (x ^ 128) as i8;
        let step = sign(e[i]).saturating_sub(sign(d[i]));
        let extra = if high {
          sign(c[i]).saturating_sub(sign(f[i]))
        } else {
          0
        };
        let slope = extra
          .saturating_add(step)
          .saturating_add(step)
          .saturating_add(step);
        let slope = if enabled { slope } else { 0 };
        let plus = slope.saturating_add(3) >> 3;
        let minus = slope.saturating_add(4) >> 3;
        let mid = if high { 0 } else { (minus + 1) >> 1 };
        let add = |x, y| sign(x).saturating_add(y) as u8 ^ 128;
        let sub = |x, y| sign(x).saturating_sub(y) as u8 ^ 128;
        c[i] = add(c[i], mid);
        d[i] = add(d[i], plus);
        e[i] = sub(e[i], minus);
        f[i] = sub(f[i], mid);
      }
    }

    if vertical {
      rows = edges::transpose(rows);
    }
    let range = if vertical {
      0..8
    } else if self.is_wide {
      1..7
    } else {
      2..6
    };
    for i in range {
      let row = &rows[i];
      let at = i * stride;
      if let Some(plane) = second.as_mut() {
        first[at..][..8].copy_from_slice(&row[..8]);
        plane[at..][..8].copy_from_slice(&row[8..]);
      } else {
        first[at..][..16].copy_from_slice(row);
      }
    }
  }

  /// Transposes vertical edges so both directions use the same filter.
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  fn edge(&self, planes: &mut [Plane], start: usize, vertical: bool) {
    #[cfg(any(
      all(target_arch = "x86_64", target_feature = "sse2"),
      all(target_arch = "aarch64", target_feature = "neon"),
      all(target_arch = "wasm32", target_feature = "simd128")
    ))]
    {
      self.packed_edge(planes, start, vertical);
    }
    #[cfg(not(any(
      all(target_arch = "x86_64", target_feature = "sse2"),
      all(target_arch = "aarch64", target_feature = "neon"),
      all(target_arch = "wasm32", target_feature = "simd128")
    )))]
    self.reference_edge(planes, start, vertical);
  }
  #[cfg(any(
    test,
    not(any(
      all(target_arch = "x86_64", target_feature = "sse2"),
      all(target_arch = "aarch64", target_feature = "neon"),
      all(target_arch = "wasm32", target_feature = "simd128")
    ))
  ))]
  fn reference_edge(&self, planes: &mut [Plane], start: usize, vertical: bool) {
    let count = 16 / planes.len();

    for plane in planes {
      let stride = plane.stride;

      for offset in (0..count).step_by(8) {
        let start = if vertical {
          start + offset * stride - 4
        } else {
          start + offset - 4 * stride
        };

        let samples = &mut plane.samples[start..][..7 * stride + 8];
        let mut rows: [[u8; 8]; 8] = array::from_fn(|y| {
          let mut bytes = [0; 8];
          bytes.copy_from_slice(&samples[y * stride..][..8]);
          bytes
        });
        if vertical {
          rows = transpose(rows);
        }
        self.apply(&mut rows);
        if vertical {
          rows = transpose(rows);
        }
        for (row, bytes) in samples.chunks_mut(stride).zip(rows) {
          row[..8].copy_from_slice(&bytes);
        }
      }
    }
  }
}

#[cfg(any(
  test,
  not(any(
    all(target_arch = "x86_64", target_feature = "sse2"),
    all(target_arch = "aarch64", target_feature = "neon"),
    all(target_arch = "wasm32", target_feature = "simd128")
  ))
))]
#[inline(always)]
fn transpose(rows: [[u8; 8]; 8]) -> [[u8; 8]; 8] {
  array::from_fn(|x| array::from_fn(|y| rows[y][x]))
}

/// Writes two samples for each of a row, blended with those beside it and in the row `far`.
#[optimize(speed)]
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

#[optimize(speed)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn convert(luma: &[u8], [blue, red]: &[Vec<u8>; 2], pixels: &mut [Pixel]) {
  for (pixel, ((&luma, &blue), &red)) in pixels.iter_mut().zip(luma.iter().zip(blue).zip(red)) {
    *pixel = color(luma, blue, red);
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

#[derive(Clone, Copy)]
enum Residue {
  Empty,
  Dc(i32),
  Ac([i16; 16]),
}
#[cfg(any(
  all(target_arch = "x86_64", target_feature = "sse2"),
  all(target_arch = "aarch64", target_feature = "neon"),
  all(target_arch = "wasm32", target_feature = "simd128")
))]
#[cfg(test)]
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
    let mut values = block.map(i32::from);
    transform(&mut values);
    p.add_pixels(start, &values);
    std::mem::swap(&mut p.samples, &mut expected);
    p.add(start, &Residue::Ac(block));
    assert_eq!(p.samples, expected, "case {case}");
  }
}
#[cfg(any(
  all(target_arch = "x86_64", target_feature = "sse2"),
  all(target_arch = "aarch64", target_feature = "neon"),
  all(target_arch = "wasm32", target_feature = "simd128")
))]
#[cfg(test)]
#[test]
fn edges_match_scalar() {
  let mut seed = 123u32;
  for n in [1, 2] {
    let mut planes = (0..n).map(|_| Plane::new(3, 16 / n)).collect::<Vec<_>>();
    for i in 0..2048 {
      let mut sample = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as u8
      };
      let level = i % 63 + 1;
      let filter = Filter {
        is_simple: i % 5 == 0,
        is_wide: i % 3 == 0,
        outer: 3 * level,
        inner: level,
        steep: i % 3,
      };
      for plane in &mut planes {
        for x in &mut plane.samples {
          *x = sample() >> (i / 2 % 8);
        }
      }
      let start = planes[0].at(8, if i % 2 == 0 { 0 } else { 4 });
      let mut original = planes.iter().map(|p| p.samples.clone()).collect::<Vec<_>>();
      filter.reference_edge(&mut planes, start, i % 2 == 0);
      for (p, values) in planes.iter_mut().zip(&mut original) {
        std::mem::swap(&mut p.samples, values);
      }
      filter.edge(&mut planes, start, i % 2 == 0);
      for (p, values) in planes.iter().zip(original) {
        assert_eq!(p.samples, values, "case {i}");
      }
    }
  }
}
