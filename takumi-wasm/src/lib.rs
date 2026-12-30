//! The WebAssembly module of Takumi's bindings.
//!
//! Fat LTO runs at the level of the crate it links, which has to be 3 for vectorized loops, and that
//! level also applies to every generic the crate instantiates. So this one holds no code.

pub use takumi_wasm_bindings::*;

/// The heap, grown a part of the memory at a time.
#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
#[global_allocator]
static HEAP: takumi_bindings_common::heap::Heap = takumi_bindings_common::heap::Heap::new();
