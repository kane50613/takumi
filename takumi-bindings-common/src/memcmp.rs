//! The `memcmp` a wasm binding compares bytes with. The standard library's reads one byte at a time
//! there, at 1 to 2 GB/s in V8, and is a weak symbol, so this one replaces it.

use core::{
  arch::wasm32::{u8x16_bitmask, u8x16_eq, v128, v128_load},
  ffi::{c_int, c_void},
};

/// The bytes of a vector.
const LANES: usize = size_of::<v128>();

/// Compares two ranges of `len` bytes as unsigned numbers, the first difference deciding.
///
/// # Safety
///
/// `left` and `right` each point to `len` readable bytes.
#[unsafe(no_mangle)]
unsafe extern "C" fn memcmp(left: *const c_void, right: *const c_void, len: usize) -> c_int {
  let (left, right) = (left.cast::<u8>(), right.cast::<u8>());
  let mut at = 0;

  while len - at >= LANES {
    // SAFETY: `at + LANES` is at most `len`, and `v128.load` takes any alignment.
    let equal = unsafe {
      u8x16_bitmask(u8x16_eq(
        v128_load(left.add(at).cast()),
        v128_load(right.add(at).cast()),
      ))
    };

    if equal != u16::MAX {
      at += equal.trailing_ones() as usize;
      break;
    }
    at += LANES;
  }

  while at < len {
    // SAFETY: `at` is below `len`.
    let (left, right) = unsafe { (*left.add(at), *right.add(at)) };

    if left != right {
      return c_int::from(left) - c_int::from(right);
    }
    at += 1;
  }

  0
}
