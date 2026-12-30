use std::{
  alloc::{GlobalAlloc, Layout, System},
  sync::atomic::{AtomicIsize, Ordering},
};

struct CountingAllocator;

pub(super) static LIVE_BYTES: AtomicIsize = AtomicIsize::new(0);
/// The most [`LIVE_BYTES`] has been since a test last set it.
pub(super) static PEAK_BYTES: AtomicIsize = AtomicIsize::new(0);

/// Every byte allocated, freed ones too.
pub(super) static TOTAL_BYTES: AtomicIsize = AtomicIsize::new(0);

/// Counts `bytes` more as live, or fewer when negative.
fn count(bytes: isize) {
  let live = LIVE_BYTES.fetch_add(bytes, Ordering::Relaxed) + bytes;

  PEAK_BYTES.fetch_max(live, Ordering::Relaxed);
  TOTAL_BYTES.fetch_add(bytes.max(0), Ordering::Relaxed);
}

// SAFETY: every method forwards to `System` with the caller's arguments, only counting bytes.
unsafe impl GlobalAlloc for CountingAllocator {
  unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
    count(layout.size() as isize);
    // SAFETY: the caller meets `GlobalAlloc::alloc`'s contract, which `System` shares.
    unsafe { System.alloc(layout) }
  }

  unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
    count(-(layout.size() as isize));
    // SAFETY: `ptr` came from `System` through this allocator, with the same `layout`.
    unsafe { System.dealloc(ptr, layout) }
  }

  unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
    count(new_size as isize - layout.size() as isize);
    // SAFETY: `ptr` came from `System` with `layout`, and the caller meets `realloc`'s contract.
    unsafe { System.realloc(ptr, layout, new_size) }
  }

  unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
    count(layout.size() as isize);
    // SAFETY: the caller meets `GlobalAlloc::alloc_zeroed`'s contract, which `System` shares.
    unsafe { System.alloc_zeroed(layout) }
  }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;
