//! The file around the pictures: ISO/IEC 23008-12 items, as the AVIF specification uses them.

use super::Error;

/// Reads big-endian numbers from the front of a box.
#[derive(Clone, Copy)]
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
  fn take(&mut self, count: usize) -> Result<&'a [u8], Error> {
    let (taken, rest) = self.0.split_at_checked(count).ok_or(Error::Truncated)?;
    self.0 = rest;
    Ok(taken)
  }

  fn number(&mut self, bytes: usize) -> Result<usize, Error> {
    let value = self
      .take(bytes)?
      .iter()
      .fold(0u64, |value, &byte| value << 8 | u64::from(byte));
    usize::try_from(value).map_err(|_| Error::Malformed)
  }

  fn text(&mut self) -> Result<&'a [u8], Error> {
    let end = self
      .0
      .iter()
      .position(|&byte| byte == 0)
      .ok_or(Error::Truncated)?;
    let text = self.take(end)?;
    self.take(1)?;
    Ok(text)
  }

  /// The version and the flags of a full box.
  fn version(&mut self) -> Result<(usize, usize), Error> {
    Ok((self.number(1)?, self.number(3)?))
  }

  fn next_box(&mut self) -> Result<Option<(&'a [u8], Reader<'a>)>, Error> {
    if self.0.is_empty() {
      return Ok(None);
    }
    let size = self.number(4)?;
    let kind = self.take(4)?;
    let body = match size {
      0 => self.take(self.0.len())?,
      1 => {
        let size = self.number(8)?;
        self.take(size.checked_sub(16).ok_or(Error::Malformed)?)?
      }
      _ => self.take(size.checked_sub(8).ok_or(Error::Malformed)?)?,
    };
    Ok(Some((kind, Reader(body))))
  }
}

/// How the picture is turned after decoding, in the order of the file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Turn {
  /// Keeps this rectangle, as left, top, width and height.
  Crop([usize; 4]),
  /// Quarter turns against the clock.
  Rotate(u8),
  /// Swaps top and bottom, or left and right.
  Mirror { left_right: bool },
}

#[derive(Clone, Default)]
pub struct Item<'a> {
  pub id: usize,
  pub kind: [u8; 4],
  pub size: (usize, usize),
  pub config: &'a [u8],
  /// Primaries, transfer curve, matrix and full range, when the file states them.
  pub color: Option<([u32; 3], bool)>,
  pub turns: Vec<Turn>,
  alpha: bool,
  unknown: bool,
  extents: Vec<&'a [u8]>,
}

impl Item<'_> {
  /// The extents in a row. `most` bytes are enough for any file that does not repeat its own bytes.
  pub fn data(&self, most: usize) -> Result<Vec<u8>, Error> {
    let size = self
      .extents
      .iter()
      .try_fold(0usize, |size, extent| size.checked_add(extent.len()));
    if size.is_none_or(|size| size > most) {
      return Err(Error::TooLarge);
    }
    Ok(self.extents.concat())
  }
}

/// A picture stored in parts of one size.
pub struct Grid<'c, 'a> {
  /// From left to right and top to bottom.
  pub tiles: Vec<&'c Item<'a>>,
  pub cols: usize,
  pub size: (usize, usize),
}

struct Reference {
  kind: [u8; 4],
  from: usize,
  to: Vec<usize>,
}

pub struct Container<'a> {
  /// In the order of their numbers.
  items: Vec<Item<'a>>,
  references: Vec<Reference>,
  primary: usize,
  /// No picture has more bytes than its file.
  pub(crate) file_size: usize,
}

enum Property<'a> {
  Size(usize, usize),
  Config(&'a [u8]),
  Color([u32; 3], bool),
  Alpha,
  /// Width, height and the offsets of the centre, each as a fraction.
  Aperture([(i64, i64); 4]),
  Turn(Turn),
  Known,
  Other,
}

impl<'a> Container<'a> {
  pub fn read(file: &'a [u8]) -> Result<Self, Error> {
    let mut reader = Reader(file);
    let mut found = None;
    // A file that ends early may still hold the whole picture.
    while let Ok(Some((kind, body))) = reader.next_box() {
      if kind == b"meta" {
        found = Some(body);
        break;
      }
    }
    let mut meta = found.ok_or(Error::Unsupported)?;
    meta.version()?;
    let mut container = Self {
      items: Vec::new(),
      references: Vec::new(),
      primary: 0,
      file_size: file.len(),
    };
    let (mut places, mut stored, mut properties) = (None, &[][..], None);
    while let Some((kind, mut body)) = meta.next_box()? {
      match kind {
        b"pitm" => {
          let (version, _) = body.version()?;
          container.primary = body.number(if version == 0 { 2 } else { 4 })?;
        }
        b"iinf" => container.infos(body)?,
        b"iloc" => places = Some(body),
        b"idat" => stored = body.0,
        b"iref" => container.references(body)?,
        b"iprp" => properties = Some(body),
        _ => {}
      }
    }
    container.items.sort_unstable_by_key(|item| item.id);
    if let Some(places) = places {
      container.places(places, file, stored)?;
    }
    if let Some(properties) = properties {
      container.properties(properties)?;
    }
    Ok(container)
  }

  /// The picture to show.
  pub fn primary(&self) -> Result<&Item<'a>, Error> {
    self.item(self.primary)
  }

  /// The picture that holds the alpha of `of`.
  pub fn alpha(&self, of: &Item) -> Option<&Item<'a>> {
    let mut links = self
      .references
      .iter()
      .filter(|link| &link.kind == b"auxl" && link.to.contains(&of.id));
    links.find_map(|link| self.item(link.from).ok().filter(|item| item.alpha))
  }

  /// Whether the colors of `item` are already multiplied by its alpha.
  pub(crate) fn is_premultiplied(&self, item: &Item) -> bool {
    self
      .references
      .iter()
      .any(|link| &link.kind == b"prem" && link.from == item.id)
  }

  /// The pictures that `of` puts together.
  pub fn grid(&self, of: &Item) -> Result<Grid<'_, 'a>, Error> {
    // A version, flags, two counts and two sizes.
    let data = of.data(12)?;
    let mut body = Reader(&data);
    body.number(1)?;
    let bytes = if body.number(1)? & 1 == 1 { 4 } else { 2 };
    let (rows, cols) = (body.number(1)? + 1, body.number(1)? + 1);
    let size = (body.number(bytes)?, body.number(bytes)?);
    let link = self
      .references
      .iter()
      .find(|link| &link.kind == b"dimg" && link.from == of.id);
    let link = link.ok_or(Error::Malformed)?;
    if link.to.len() != rows * cols {
      return Err(Error::Malformed);
    }
    let tiles = link
      .to
      .iter()
      .map(|&id| self.item(id))
      .collect::<Result<_, _>>()?;
    Ok(Grid { tiles, cols, size })
  }

  fn find(&self, id: usize) -> Option<usize> {
    let at = self.items.partition_point(|item| item.id < id);
    self.items.get(at).filter(|item| item.id == id).map(|_| at)
  }

  fn item(&self, id: usize) -> Result<&Item<'a>, Error> {
    let item = self
      .find(id)
      .map(|at| &self.items[at])
      .ok_or(Error::Malformed)?;
    if item.unknown {
      Err(Error::Unsupported)
    } else {
      Ok(item)
    }
  }

  fn infos(&mut self, mut body: Reader<'a>) -> Result<(), Error> {
    let (version, _) = body.version()?;
    body.number(if version == 0 { 2 } else { 4 })?;
    while let Some((kind, mut body)) = body.next_box()? {
      let (version, _) = body.version()?;
      if kind != b"infe" || version < 2 {
        continue;
      }
      let id = body.number(if version == 2 { 2 } else { 4 })?;
      body.number(2)?;
      let mut kind = [0; 4];
      kind.copy_from_slice(body.take(4)?);
      self.items.push(Item {
        id,
        kind,
        ..Item::default()
      });
    }
    Ok(())
  }

  fn references(&mut self, mut body: Reader<'a>) -> Result<(), Error> {
    let (version, _) = body.version()?;
    let bytes = if version == 0 { 2 } else { 4 };
    while let Some((name, mut body)) = body.next_box()? {
      let mut kind = [0; 4];
      kind.copy_from_slice(name);
      let from = body.number(bytes)?;
      let to = (0..body.number(2)?)
        .map(|_| body.number(bytes))
        .collect::<Result<_, _>>()?;
      self.references.push(Reference { kind, from, to });
    }
    Ok(())
  }

  fn places(
    &mut self,
    mut body: Reader<'a>,
    file: &'a [u8],
    stored: &'a [u8],
  ) -> Result<(), Error> {
    let (version, _) = body.version()?;
    let sizes = body.number(2)?;
    let [offset_bytes, length_bytes, base_bytes, index_bytes] =
      [12, 8, 4, 0].map(|shift| sizes >> shift & 15);
    let index_bytes = if version == 0 { 0 } else { index_bytes };
    for _ in 0..body.number(if version < 2 { 2 } else { 4 })? {
      let id = body.number(if version < 2 { 2 } else { 4 })?;
      let method = if version == 0 {
        0
      } else {
        body.number(2)? & 15
      };
      body.number(2)?;
      let base = body.number(base_bytes)?;
      let source = if method == 1 { stored } else { file };
      let mut extents = Vec::new();
      let count = body.number(2)?;
      if count > 1 && index_bytes + offset_bytes + length_bytes == 0 {
        return Err(Error::Malformed);
      }
      for _ in 0..count {
        body.number(index_bytes)?;
        let start = base
          .saturating_add(body.number(offset_bytes)?)
          .min(source.len());
        let length = body.number(length_bytes)?;
        let rest = &source[start..];
        extents.push(if length == 0 {
          rest
        } else {
          &rest[..length.min(rest.len())]
        });
      }
      if let Some(item) = self.find(id).map(|at| &mut self.items[at]) {
        item.extents = extents;
        item.unknown |= method > 1;
      }
    }
    Ok(())
  }

  fn properties(&mut self, mut body: Reader<'a>) -> Result<(), Error> {
    let mut properties = Vec::new();
    while let Some((kind, mut body)) = body.next_box()? {
      if kind == b"ipco" {
        while let Some((kind, body)) = body.next_box()? {
          properties.push(property(kind, body)?);
        }
      } else if kind == b"ipma" {
        let (version, flags) = body.version()?;
        for _ in 0..body.number(4)? {
          let id = body.number(if version == 0 { 2 } else { 4 })?;
          let mut item = self.find(id).map(|at| &mut self.items[at]);
          let mut chosen = Vec::new();
          for _ in 0..body.number(1)? {
            let bytes = if flags & 1 == 1 { 2 } else { 1 };
            let entry = body.number(bytes)?;
            let essential = entry >> (8 * bytes - 1) == 1;
            let index = entry & ((1 << (8 * bytes - 1)) - 1);
            let property = index.checked_sub(1).and_then(|index| properties.get(index));
            chosen.extend(property.map(|property| (property, essential)));
          }
          // A crop needs the size, wherever the file lists it.
          let is_size = |property: &Property| matches!(property, Property::Size(..));
          let sizes = chosen.iter().filter(|(property, _)| is_size(property));
          if let Some(item) = &mut item {
            for &(property, essential) in
              sizes.chain(chosen.iter().filter(|(property, _)| !is_size(property)))
            {
              item.apply(property, essential)?;
            }
          }
        }
      }
    }
    Ok(())
  }
}

impl<'a> Item<'a> {
  fn apply(&mut self, property: &Property<'a>, essential: bool) -> Result<(), Error> {
    match *property {
      Property::Size(width, height) => self.size = (width, height),
      Property::Config(config) => self.config = config,
      Property::Color(color, full_range) => self.color = Some((color, full_range)),
      Property::Alpha => self.alpha = true,
      Property::Turn(turn) => self.turns.push(turn),
      Property::Aperture(values) => self.turns.push(Turn::Crop(crop(values, self.size)?)),
      Property::Known => {}
      Property::Other => self.unknown |= essential,
    }
    Ok(())
  }
}

fn property<'a>(kind: &[u8], mut body: Reader<'a>) -> Result<Property<'a>, Error> {
  Ok(match kind {
    b"ispe" => {
      body.version()?;
      Property::Size(body.number(4)?, body.number(4)?)
    }
    b"av1C" => Property::Config(body.0),
    b"colr" if body.take(4)? == b"nclx" => {
      let color = [body.number(2)?, body.number(2)?, body.number(2)?].map(|value| value as u32);
      Property::Color(color, body.number(1)? >> 7 == 1)
    }
    b"auxC" => {
      body.version()?;
      match body.text()? {
        b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha" | b"urn:mpeg:hevc:2015:auxid:1" => {
          Property::Alpha
        }
        _ => Property::Other,
      }
    }
    b"clap" => {
      let mut values = [(0, 1); 4];
      for (index, value) in values.iter_mut().enumerate() {
        let (over, under) = (body.number(4)? as u32, body.number(4)? as u32);
        // Only the offsets can be negative.
        let over = if index < 2 {
          i64::from(over)
        } else {
          i64::from(over as i32)
        };
        *value = (over, i64::from(under));
      }
      Property::Aperture(values)
    }
    b"irot" => Property::Turn(Turn::Rotate((body.number(1)? & 3) as u8)),
    b"imir" => Property::Turn(Turn::Mirror {
      left_right: body.number(1)? & 1 == 1,
    }),
    // Said again inside the stream, or of no use for drawing.
    b"pixi" | b"pasp" | b"clli" | b"mdcv" | b"colr" => Property::Known,
    _ => Property::Other,
  })
}

fn crop(values: [(i64, i64); 4], size: (usize, usize)) -> Result<[usize; 4], Error> {
  let side = |length: (i64, i64), offset: (i64, i64), whole: usize| {
    if length.1 <= 0 || offset.1 <= 0 || length.0 % length.1 != 0 {
      return Err(Error::Malformed);
    }
    let (length, whole) = (i128::from(length.0 / length.1), whole as i128);
    let offset = (i128::from(offset.0), i128::from(offset.1));
    // The centre of what is kept is the centre of the picture plus the offset.
    let twice = (whole - length) * offset.1 + 2 * offset.0;
    let start = twice / (2 * offset.1);
    if twice % (2 * offset.1) != 0 || length <= 0 || start < 0 || start + length > whole {
      return Err(Error::Malformed);
    }
    Ok((start as usize, length as usize))
  };
  let (left, width) = side(values[0], values[2], size.0)?;
  let (top, height) = side(values[1], values[3], size.1)?;
  Ok([left, top, width, height])
}
