//! What rasterizing one SVG may spend, since a few bytes of nested groups, `use` or patterns can
//! ask for whole layers of pixels.

use std::{
  cell::{Cell, RefCell},
  collections::HashSet,
  rc::Rc,
  sync::Arc,
};

use takumi_core::{
  geometry::Size,
  resources::{
    image::{MAX_RASTER_PIXELS, SvgImageData},
    image_buffer::ImageBuffer,
  },
};

/// The pixels the layers, masks and tiles of a document may hold at once.
const MAX_LIVE_PIXELS: u64 = 4 * MAX_RASTER_PIXELS;
/// The pixels a document may allocate, decode and filter in total.
const MAX_DRAWN_PIXELS: u64 = 32 * MAX_RASTER_PIXELS;
/// How many pixels of a path's bounds cost as much as one of a layer.
const PATH_PIXELS: u64 = 16;

fn area(size: Size<u32>) -> u64 {
  u64::from(size.width) * u64::from(size.height)
}

/// The limits of one document, shared by its layers, masks and tiles.
pub(super) struct Budget {
  live: Cell<u64>,
  drawn: Cell<u64>,
  exhausted: Cell<bool>,
  /// The encoded bitmap decoded last, by the address of its bytes, which the ops keep in place.
  decoded: RefCell<Option<(*const Vec<u8>, Rc<ImageBuffer>)>>,
  undecodable: RefCell<HashSet<*const Vec<u8>>>,
}

impl Default for Budget {
  fn default() -> Self {
    Self::new(MAX_DRAWN_PIXELS)
  }
}

impl Budget {
  /// A budget that ends after `drawn` pixels in total.
  pub(super) fn new(drawn: u64) -> Self {
    Self {
      live: Cell::new(MAX_LIVE_PIXELS),
      drawn: Cell::new(drawn),
      exhausted: Cell::new(false),
      decoded: RefCell::default(),
      undecodable: RefCell::default(),
    }
  }

  /// The pixels left to draw.
  pub(super) fn left(&self) -> u64 {
    if self.exhausted.get() {
      0
    } else {
      self.drawn.get()
    }
  }

  /// Whether the document asked for more than it may spend, which leaves nothing to draw.
  pub(super) fn is_exhausted(&self) -> bool {
    self.exhausted.get()
  }

  fn take(&self, remaining: &Cell<u64>, pixels: u64) -> bool {
    match remaining.get().checked_sub(pixels) {
      Some(left) if !self.exhausted.get() => {
        remaining.set(left);
        true
      }
      _ => {
        self.exhausted.set(true);
        false
      }
    }
  }

  /// Takes the pixels of a layer of `size` until the reservation drops, `None` once they are spent.
  pub(super) fn reserve(&self, size: Size<u32>) -> Option<Reservation<'_>> {
    let pixels = area(size);

    if !self.take(&self.drawn, pixels) || !self.take(&self.live, pixels) {
      return None;
    }

    Some(Reservation {
      budget: self,
      pixels,
    })
  }

  /// Takes one pass over `size`, false once they are spent.
  pub(super) fn spend(&self, size: Size<u32>) -> bool {
    self.take(&self.drawn, area(size))
  }

  /// Takes the drawing of a path whose bounds cover `size`, false once it is spent.
  pub(super) fn spend_path(&self, size: Size<u32>) -> bool {
    self.take(&self.drawn, area(size) / PATH_PIXELS)
  }

  /// The pixels of the encoded bitmap `bytes`, kept until another one is decoded.
  pub(super) fn decode(&self, bytes: &Arc<Vec<u8>>) -> Option<Rc<ImageBuffer>> {
    let key = Arc::as_ptr(bytes);

    if let Some((_, image)) = self
      .decoded
      .borrow()
      .as_ref()
      .filter(|(decoded, _)| *decoded == key)
    {
      return Some(Rc::clone(image));
    }

    if self.undecodable.borrow().contains(&key) {
      return None;
    }

    self.decoded.take();

    let Some(image) = SvgImageData::Encoded(Arc::clone(bytes)).decode() else {
      self.undecodable.borrow_mut().insert(key);
      return None;
    };

    if !self.spend(Size::new(image.width(), image.height())) {
      return None;
    }

    let image = Rc::new(image);

    self.decoded.replace(Some((key, Rc::clone(&image))));
    Some(image)
  }
}

/// Pixels held out of a [`Budget`] while a layer lives.
pub(super) struct Reservation<'b> {
  budget: &'b Budget,
  pixels: u64,
}

impl Drop for Reservation<'_> {
  fn drop(&mut self) {
    let live = &self.budget.live;

    live.set(live.get() + self.pixels);
  }
}
