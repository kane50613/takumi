//! Style sheets: their selectors, at-rules, and the rule objects that stand for them.

/// The default block limit of cssparser, shared by stylesheet text and rule objects.
const MAX_RULE_DEPTH: u8 = 75;

mod css_source;
#[cfg(feature = "font-face")]
pub(crate) mod font_face_rule;
pub(crate) mod layer;
pub(crate) mod media_query;
#[cfg(feature = "fragmentation")]
pub mod page_rule;
pub(crate) mod parser;
mod preflight;
pub(crate) mod property_rule;
mod property_syntax;
mod raw_declaration;
pub(crate) mod selector;
pub(crate) mod stylesheet;
pub(super) mod supports;
#[cfg(test)]
mod tests;

pub use css_source::{CssRule, CssSource, CssSourceError};
pub(crate) use media_query::ContainerQuery;
pub use media_query::MediaQueryList;
pub use property_rule::PropertyRule;
pub use property_syntax::PropertySyntax;
pub(crate) use raw_declaration::{RawDeclaration, RawDeclarationParser};
pub use stylesheet::StyleSheet;
