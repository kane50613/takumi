#![no_std]
#![deny(missing_docs)]
#![cfg_attr(
  not(test),
  deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
  )
)]
//! Pixel operations shared by Takumi's image codecs and resampler.

pub mod alpha;
pub mod png;
pub mod resampling;
