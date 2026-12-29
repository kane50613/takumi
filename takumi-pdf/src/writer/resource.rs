use std::fmt::NumBuffer;

use pdf_writer::{Dict, Finish, Name, Ref, types::ProcSet, writers};
use rustc_hash::FxHashMap;

use crate::writer::{serialize::SerializeContext, util::NameExt};

#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub(crate) enum Resource {
  ColorSpace,
  ExtGState,
  Pattern,
  XObject,
  Shading,
  Font,
}

impl Resource {
  const ALL: [Self; 6] = [
    Self::ColorSpace,
    Self::ExtGState,
    Self::Pattern,
    Self::XObject,
    Self::Shading,
    Self::Font,
  ];

  fn name(self, index: u32) -> ResourceName {
    let prefix = match self {
      Self::ColorSpace => "c",
      Self::ExtGState => "g",
      Self::Pattern => "p",
      Self::XObject => "x",
      Self::Shading => "s",
      Self::Font => "f",
    };
    ResourceName::from_prefix_and_number(prefix, index)
  }
}

#[derive(Default, Debug)]
pub(crate) struct ResourceDictionaryBuilder {
  names: FxHashMap<(Resource, Ref), u32>,
  dictionary: ResourceDictionary,
}

impl ResourceDictionaryBuilder {
  pub(crate) fn register(&mut self, kind: Resource, reference: Ref) -> ResourceName {
    let index = self.names.entry((kind, reference)).or_insert_with(|| {
      let entries = &mut self.dictionary.0[kind as usize];
      let index = entries.len() as u32;
      entries.push(reference);
      index
    });
    kind.name(*index)
  }
  pub(crate) fn finish(self) -> ResourceDictionary {
    self.dictionary
  }
}

#[derive(Debug, Default, Eq, PartialEq, Hash, Clone)]
pub(crate) struct ResourceDictionary([Vec<Ref>; Resource::ALL.len()]);

/// Stack-allocated PDF resource name such as `f0` or `x12`, avoiding heap allocations
/// on every draw operator.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ResourceName {
  buf: [u8; 16],
  len: u8,
}

impl ResourceName {
  pub(crate) fn from_prefix_and_number(prefix: &str, num: u32) -> Self {
    let mut number = NumBuffer::new();
    let digits = num.format_into(&mut number).as_bytes();
    let mut buf = [0u8; 16];
    let len = prefix.len() + digits.len();

    buf[..prefix.len()].copy_from_slice(prefix.as_bytes());
    buf[prefix.len()..len].copy_from_slice(digits);

    Self {
      buf,
      len: len as u8,
    }
  }
}

impl NameExt for ResourceName {
  #[inline]
  fn to_pdf_name(&self) -> Name<'_> {
    Name(&self.buf[..self.len as usize])
  }
}

impl ResourceDictionary {
  pub(crate) fn to_pdf_resources(&self, parent: &mut Dict, sc: &mut SerializeContext, page: bool) {
    let write_proc_sets = !sc.serialize_settings().pdf_version().deprecates_proc_sets();
    if !write_proc_sets && self.0.iter().all(Vec::is_empty) {
      parent.insert(Name(b"Resources")).dict().finish();
      return;
    }

    let resources_ref = sc.new_ref();
    let mut chunk = sc.new_chunk();
    let object = if page {
      chunk.indirect(resources_ref)
    } else {
      sc.shared.indirect(resources_ref)
    };
    let mut resources = object.start::<writers::Resources>();
    if write_proc_sets {
      resources.proc_sets([
        ProcSet::Pdf,
        ProcSet::Text,
        ProcSet::ImageColor,
        ProcSet::ImageGrayscale,
      ]);
    }
    for kind in Resource::ALL {
      let entries = &self.0[kind as usize];
      if entries.is_empty() {
        continue;
      }
      let mut dict = match kind {
        Resource::ColorSpace => resources.color_spaces(),
        Resource::ExtGState => resources.ext_g_states(),
        Resource::Pattern => resources.patterns(),
        Resource::XObject => resources.x_objects(),
        Resource::Shading => resources.shadings(),
        Resource::Font => resources.fonts(),
      };
      for (index, reference) in entries.iter().enumerate() {
        dict.pair(kind.name(index as u32).to_pdf_name(), *reference);
      }
    }
    resources.finish();
    if page {
      sc.output.object(chunk);
    }
    parent.pair(Name(b"Resources"), resources_ref);
  }
}
