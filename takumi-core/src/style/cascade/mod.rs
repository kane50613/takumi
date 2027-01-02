//! How the declarations that match an element become its [`ComputedStyle`](super::ComputedStyle).

mod animation;
mod apply;
pub(super) mod computed_style;
mod custom_properties;
mod hash_trie;
mod interpolation;
#[cfg(feature = "animation")]
mod transition;
#[cfg(feature = "animation")]
pub(crate) use transition::{
  TransitionSpan, apply_starting_transitions, collect_starting_mask, has_active_transition_spec,
};
mod matched_style_cache;
mod origin;
mod stamp;
mod variables;

pub use animation::{AnimationSpan, KeyframeRule, KeyframesRule};
pub(crate) use animation::{
  ElementAnimations, KeyframesRules, find_keyframes, resolved_animation_spans,
};
pub(crate) use apply::*;
pub use custom_properties::CustomProperties;
pub(crate) use custom_properties::CustomPropertyValue;
pub(crate) use custom_properties::{RegistrationSet, Registrations};
pub(crate) use matched_style_cache::{MatchedStyle, MatchedStyleCache, MatchedStyleKey};
pub(crate) use origin::*;
pub use stamp::Stamped;
pub(crate) use variables::{
  contains_token, contains_var_references, resolve_declared_custom_properties,
  resolve_var_references,
};
