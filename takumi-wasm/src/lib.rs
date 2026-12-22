//! WebAssembly bindings for Takumi: images, PDFs, and paint trees from one renderer.

#![cfg_attr(takumi_wasm_release, feature(abi_unadjusted))]
#![deny(
  clippy::unwrap_used,
  clippy::expect_used,
  clippy::panic,
  clippy::unreachable,
  clippy::todo,
  clippy::unimplemented
)]
#![cfg_attr(
  test,
  allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
  )
)]
#![deny(missing_docs)]

mod helper;
#[cfg(feature = "raster")]
mod image;
mod job;
mod model;
#[cfg(feature = "paint")]
mod paint;
#[cfg(feature = "pdf")]
mod pdf;
mod renderer;
#[cfg(any(takumi_wasm_release, test))]
mod runtime;

pub use helper::*;
pub use model::*;
pub use renderer::*;
use wasm_bindgen::prelude::wasm_bindgen;

/// The heap, grown a part of the memory at a time.
#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
#[global_allocator]
static HEAP: takumi_bindings_common::heap::Heap = takumi_bindings_common::heap::Heap::new();

#[wasm_bindgen(typescript_custom_section)]
const TS_APPEND_CONTENT: &'static str = include_str!("./dts-header.d.ts");
