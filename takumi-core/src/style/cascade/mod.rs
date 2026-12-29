//! How the declarations that match an element become its [`ComputedStyle`](super::ComputedStyle).

mod animation;
mod computed_style;
mod custom_properties;
mod hash_trie;
mod matched_style_cache;
mod stamp;
mod variables;

pub(crate) use animation::{ElementAnimations, find_keyframes};
pub use animation::{KeyframeRule, KeyframesRule};
pub use custom_properties::CustomProperties;
pub(crate) use custom_properties::Registrations;
pub(crate) use matched_style_cache::{MatchedStyleCache, MatchedStyleKey};
pub use stamp::Stamped;
pub(crate) use variables::{
  contains_token, contains_var_references, resolve_declared_custom_properties,
  resolve_var_references,
};
