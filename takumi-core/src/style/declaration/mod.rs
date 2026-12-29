//! Every property, and the declarations that set them.

mod css_input;
mod ignored;
mod parsed_values;
mod property_id;
mod property_mask;
mod property_table;
mod property_value;
#[cfg(test)]
mod tests;

pub(crate) use css_input::{CssInput, CssValueSeed};
pub use ignored::{DeclarationOrigin, IgnoredDeclaration, IgnoredReason};
pub(crate) use ignored::{DroppedValues, HeldWarning, drop_shows};
pub(crate) use parsed_values::ParsedValues;
pub(crate) use property_id::*;
pub(crate) use property_mask::PropertyMask;
pub use property_table::*;
