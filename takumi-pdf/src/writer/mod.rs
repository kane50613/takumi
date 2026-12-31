// Vendored from krilla 0.8.2 (https://github.com/LaurenzV/krilla, MIT OR
// Apache-2.0), stripped of the `pdf`, `simple-text`, `comemo` and `rayon`
// features and of everything takumi-pdf does not call.

//! The PDF writer under takumi-pdf: documents, pages, a drawing surface, fonts, images, and
//! the tag tree, serialized through pdf-writer. Only what takumi draws is kept.

#![deny(missing_docs)]
#![forbid(unsafe_code)]

mod graphics;
mod interactive;
mod interchange;
mod object_stream;
mod output;
mod resource;
mod serialize;
mod util;
mod xref;

pub(crate) mod content;
pub(crate) mod data;

pub(crate) mod configure;
pub(crate) mod error;
pub(crate) mod geom;
pub(crate) mod num;
pub(crate) mod page;
pub(crate) mod stream;
pub(crate) use content as surface;
pub(crate) mod text;

pub(crate) use data::*;
pub(crate) use graphics::*;
pub(crate) use interactive::*;
pub(crate) use interchange::*;
pub(crate) use serialize::{SerializeContext as Document, SerializeSettings};
