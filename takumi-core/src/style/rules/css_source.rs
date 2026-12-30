//! The two shapes a caller can hand the `css` render option: stylesheet text,
//! or a rule written as an object.

use std::{
  borrow::Cow,
  fmt::{self, Write},
};

use cssparser::{ParseError, Parser};
use selectors::parser::ParseRelative;
use serde::{
  Deserialize, Deserializer,
  de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor},
};

use crate::{
  error::StyleSheetParseError,
  input::{Nesting, Optional},
  style::{
    CssInput, CssValueSeed, ParseMode, PropertyId,
    rules::{
      MAX_RULE_DEPTH, layer::parse_layer_name, media_query::MediaQueryList,
      selector::parse_selectors, supports::parse_supports_condition,
    },
  },
};

/// A declaration as written. Kept in source order, because a shorthand and the
/// longhand it expands into read differently either way round.
#[derive(Debug, Clone, PartialEq)]
struct Declaration {
  name: String,
  value: String,
}

/// Declarations in the order the object listed them.
#[derive(Debug, Clone, Default, PartialEq)]
struct Declarations(Vec<Declaration>);

impl<'de> Deserialize<'de> for Declarations {
  fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
  where
    D: serde::Deserializer<'de>,
  {
    struct DeclarationsVisitor;

    impl<'de> Visitor<'de> for DeclarationsVisitor {
      type Value = Declarations;

      fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a style object")
      }

      fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
      where
        A: MapAccess<'de>,
      {
        let mut declarations = Vec::new();

        while let Some(name) = map.next_key::<String>()? {
          let value = map.next_value_seed(CssValueSeed)?;

          let value = match value {
            CssInput::Nothing => continue,
            CssInput::Number(number) => Declaration::property(&name).number_css(number),
            value => value.to_string(),
          };

          declarations.push(Declaration { name, value });
        }

        Ok(Declarations(declarations))
      }
    }

    deserializer.deserialize_map(DeclarationsVisitor)
  }
}

/// One entry of the `css` render option.
#[derive(Debug, Clone, PartialEq)]
pub enum CssSource {
  /// Stylesheet text, parsed with error recovery.
  Text(String),
  /// A rule object, validated before it reaches the parser.
  Rule(CssRule),
}

/// A rule written as an object, so values that come from application data never need string
/// concatenation.
#[derive(Debug, Clone, PartialEq)]
pub struct CssRule {
  kind: RuleKind,
  /// What stands before the rule's block: its selector, name, query, or keyframe offset.
  prelude: String,
  style: Declarations,
  /// The rules inside it. A layer without them declares its order alone.
  rules: Option<Vec<CssSource>>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum RuleKind {
  Style,
  Keyframes,
  KeyframeStep,
  Media,
  Supports,
  Layer,
}

/// Why a rule object could not become CSS.
#[derive(Debug, Clone, PartialEq)]
pub enum CssSourceError {
  /// A rule's prelude is not what that rule takes.
  Prelude {
    /// What the prelude was read as, e.g. `selector` or `@media`.
    rule: &'static str,
    /// The prelude as written.
    value: String,
  },
  /// A declaration value is not a value for its property.
  Declaration {
    /// The property the value was written for.
    name: String,
    /// The value as written.
    value: String,
  },
}

impl fmt::Display for CssSourceError {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Self::Prelude { rule, value } => {
        write!(formatter, "invalid {rule} \"{}\"", value.escape_debug())
      }
      Self::Declaration { name, value } => {
        write!(
          formatter,
          "invalid value for {name}: \"{}\"",
          value.escape_debug()
        )
      }
    }
  }
}

impl std::error::Error for CssSourceError {}

impl<'de> Deserialize<'de> for CssSource {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    RuleSeed {
      nesting: Nesting::new("CSS rule objects", usize::from(MAX_RULE_DEPTH)),
      step: false,
    }
    .deserialize(deserializer)
  }
}

/// Only the top-level source starts a new count. Both kinds of child list inherit it.
#[derive(Clone, Copy)]
struct RuleSeed {
  nesting: Nesting,
  step: bool,
}

impl<'de> DeserializeSeed<'de> for RuleSeed {
  type Value = CssSource;

  fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<CssSource, D::Error> {
    if self.step {
      deserializer.deserialize_map(self)
    } else {
      deserializer.deserialize_any(self)
    }
  }
}

impl<'de> Visitor<'de> for RuleSeed {
  type Value = CssSource;

  fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter.write_str(if self.step {
      "a keyframe step"
    } else {
      "stylesheet text or a rule object"
    })
  }

  fn visit_str<E: de::Error>(self, text: &str) -> Result<CssSource, E> {
    self.visit_string(text.to_owned())
  }

  fn visit_string<E: de::Error>(self, text: String) -> Result<CssSource, E> {
    if self.step {
      return Err(E::custom("not a keyframe step"));
    }
    Ok(CssSource::Text(text))
  }

  fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<CssSource, A::Error> {
    let nesting = self.nesting.descend().map_err(de::Error::custom)?;
    CssRule::read(map, nesting, self.step).map(CssSource::Rule)
  }
}

struct RuleList(RuleSeed);

impl<'de> DeserializeSeed<'de> for RuleList {
  type Value = Vec<CssSource>;

  fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
    deserializer.deserialize_seq(self)
  }
}

impl<'de> Visitor<'de> for RuleList {
  type Value = Vec<CssSource>;

  fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter.write_str("a list of CSS rules")
  }

  fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
    let mut rules = Vec::new();
    while let Some(rule) = seq.next_element_seed(self.0)? {
      rules.push(rule);
    }
    Ok(rules)
  }
}

impl CssSource {
  /// The CSS this source stands for, with a rule object validated on the way.
  pub fn into_css(self) -> Result<String, CssSourceError> {
    let mut css = String::new();
    self.write_css(&mut css)?;
    Ok(css)
  }

  fn is_style_rule(&self) -> bool {
    matches!(self, Self::Rule(rule) if rule.kind == RuleKind::Style)
  }

  fn write_css(&self, css: &mut String) -> Result<(), CssSourceError> {
    match self {
      Self::Text(text) => {
        css.push_str(text);
        Ok(())
      }
      Self::Rule(rule) => rule.write_css(css),
    }
  }
}

impl RuleKind {
  /// The kind of rule whose prelude an object holds under `key`.
  fn from_key(key: &str) -> Option<Self> {
    Some(match key {
      "selector" => Self::Style,
      "keyframes" => Self::Keyframes,
      "offset" => Self::KeyframeStep,
      "media" => Self::Media,
      "supports" => Self::Supports,
      "layer" => Self::Layer,
      _ => return None,
    })
  }

  /// What an error calls the prelude.
  fn prelude_name(self) -> &'static str {
    match self {
      Self::Style => "selector",
      Self::Keyframes => "@keyframes name",
      Self::KeyframeStep => "keyframe offset",
      Self::Media => "@media",
      Self::Supports => "@supports",
      Self::Layer => "@layer",
    }
  }

  /// What stands before the prelude.
  fn at_keyword(self) -> &'static str {
    match self {
      Self::Style | Self::KeyframeStep => "",
      Self::Keyframes => "@keyframes ",
      Self::Media => "@media ",
      Self::Supports => "@supports ",
      Self::Layer => "@layer ",
    }
  }

  fn parse_prelude(self, input: &mut Parser<'_>) -> Result<(), ParseError<StyleSheetParseError>> {
    match self {
      Self::Style => parse_selectors(input, ParseRelative::ForNesting).map(|_| ()),
      Self::Keyframes => input.expect_ident().map(|_| ()).map_err(Into::into),
      Self::KeyframeStep => input.parse_comma_separated(parse_offset).map(|_| ()),
      Self::Media => MediaQueryList::parse(input).map(|_| ()),
      Self::Supports => parse_supports_condition(input).map(|_| ()),
      Self::Layer => parse_layer_name(input).map(|_| ()),
    }
  }
}

/// `from`, `to`, or a percentage.
fn parse_offset(input: &mut Parser<'_>) -> Result<(), ParseError<StyleSheetParseError>> {
  if input.try_parse(Parser::expect_percentage).is_ok() {
    return Ok(());
  }

  let ident = input.expect_ident()?;

  if ident.eq_ignore_ascii_case("from") || ident.eq_ignore_ascii_case("to") {
    Ok(())
  } else {
    Err(ParseError::unexpected_token())
  }
}

impl CssRule {
  /// A key set to `null` is present. Only a layer's `rules` may be `null`.
  fn read<'de, A: MapAccess<'de>>(
    mut map: A,
    nesting: Nesting,
    step: bool,
  ) -> Result<Self, A::Error> {
    let invalid = || {
      de::Error::custom(if step {
        "not a keyframe step"
      } else {
        "invalid CSS rule object"
      })
    };
    let mut rule = None;
    let mut style = None;
    let mut steps = None;
    let mut rules = None;

    while let Some(key) = map.next_key::<String>()? {
      match key.as_str() {
        "style" => style = Some(map.next_value()?),
        "steps" => {
          steps = Some(map.next_value_seed(RuleList(RuleSeed {
            nesting,
            step: true,
          }))?)
        }
        "rules" => {
          rules = Some(map.next_value_seed(Optional(RuleList(RuleSeed {
            nesting,
            step: false,
          })))?)
        }
        key => {
          let kind = RuleKind::from_key(key).ok_or_else(invalid)?;
          if rule.replace((kind, map.next_value()?)).is_some() {
            return Err(invalid());
          }
        }
      }
    }

    let (kind, prelude) = rule.ok_or_else(invalid)?;
    if (kind == RuleKind::KeyframeStep) != step
      || (style.is_some() && !matches!(kind, RuleKind::Style | RuleKind::KeyframeStep))
    {
      return Err(invalid());
    }

    let rules = match (kind, steps, rules) {
      (RuleKind::Style | RuleKind::KeyframeStep, None, None) => None,
      (RuleKind::Style, None, Some(Some(rules))) if rules.iter().all(CssSource::is_style_rule) => {
        Some(rules)
      }
      (RuleKind::Keyframes, steps, None) => Some(steps.unwrap_or_default()),
      (RuleKind::Media | RuleKind::Supports, None, Some(Some(rules))) => Some(rules),
      (RuleKind::Layer, None, rules) => rules.flatten(),
      _ => return Err(invalid()),
    };

    Ok(Self {
      kind,
      prelude,
      style: style.unwrap_or_default(),
      rules,
    })
  }

  /// Writes the rule. The prelude and every value are checked before they are written, so the
  /// text cannot carry a declaration or a rule the object did not name.
  fn write_css(&self, css: &mut String) -> Result<(), CssSourceError> {
    let Self {
      kind,
      prelude,
      style,
      rules,
    } = self;

    validate_prelude(kind.prelude_name(), prelude, |input| {
      kind.parse_prelude(input)
    })?;
    css.push_str(kind.at_keyword());
    css.push_str(prelude);

    if *kind == RuleKind::Layer && rules.is_none() {
      css.push(';');
      return Ok(());
    }

    css.push('{');
    style.write_css(css)?;

    for rule in rules.iter().flatten() {
      rule.write_css(css)?;
    }

    css.push('}');
    Ok(())
  }
}

/// Reads a prelude with the grammar its rule takes, leaving nothing over, so it
/// cannot close the rule and open another.
fn validate_prelude(
  rule: &'static str,
  prelude: &str,
  parse: impl for<'i> FnOnce(&mut Parser<'i>) -> Result<(), ParseError<StyleSheetParseError>>,
) -> Result<(), CssSourceError> {
  let mut parser = Parser::new(prelude);

  parser
    .parse_entirely(parse)
    .map_err(|_| CssSourceError::Prelude {
      rule,
      value: prelude.to_owned(),
    })
}

impl Declarations {
  fn write_css(&self, css: &mut String) -> Result<(), CssSourceError> {
    for declaration in &self.0 {
      declaration.write_css(css)?;
    }

    Ok(())
  }
}

impl Declaration {
  fn write_css(&self, css: &mut String) -> Result<(), CssSourceError> {
    let property = Self::property(&self.name);

    if !matches!(property, PropertyId::Ignored | PropertyId::Custom) {
      property
        .parse_text(&self.value, ParseMode::Css)
        .map_err(|_| CssSourceError::Declaration {
          name: self.name.clone(),
          value: self.value.clone(),
        })?;
    }

    let _ = write!(css, "{}:{};", self.css_name(), self.value);
    Ok(())
  }

  /// The property `name` names, in camelCase or, as `css_name` keeps it, in kebab-case.
  fn property(name: &str) -> PropertyId {
    if name.contains('-') {
      return PropertyId::from_kebab_case(name);
    }

    PropertyId::from_camel_case(name)
  }

  /// The CSS spelling of a property name written in camelCase.
  fn css_name(&self) -> Cow<'_, str> {
    if self.name.starts_with("--") || self.name.contains('-') {
      return Cow::Borrowed(&self.name);
    }

    let mut css = String::with_capacity(self.name.len() + 4);
    for character in self.name.chars() {
      if character.is_ascii_uppercase() {
        css.push('-');
        css.push(character.to_ascii_lowercase());
      } else {
        css.push(character);
      }
    }

    Cow::Owned(css)
  }
}

#[cfg(test)]
mod tests {
  use serde_json::{Value, from_value, json};

  use super::*;

  fn css(source: Value) -> Result<String, CssSourceError> {
    from_value::<CssSource>(source)
      .expect("source should deserialize")
      .into_css()
  }

  #[test]
  fn rule_groups_and_keyframe_steps_share_the_same_depth() {
    let mut source = json!({ "keyframes": "fade", "steps": [{ "offset": "to" }] });
    for _ in 2..MAX_RULE_DEPTH {
      source = json!({ "supports": "(display: block)", "rules": [source] });
    }
    assert!(from_value::<CssSource>(source.clone()).is_ok());
    let too_deep = json!({ "layer": "base", "rules": [source] });
    let error = from_value::<CssSource>(too_deep).unwrap_err();
    assert!(
      error
        .to_string()
        .contains("CSS rule objects nest deeper than 75 levels")
    );
  }

  #[test]
  fn text_passes_through() {
    assert_eq!(css(json!(".a{color:red}")), Ok(".a{color:red}".into()));
  }

  /// Declarations follow the order the deserializer visits them, which for a JS
  /// object is the order it was written. `json!` sorts its keys, so this only
  /// pins the names and values.
  #[test]
  fn a_rule_writes_its_declarations() {
    assert_eq!(
      css(json!({
        "selector": ".card",
        "style": { "margin": "1px", "marginTop": "2px", "--brand": "#5b21b6", "width": 55 },
      })),
      Ok(".card{--brand:#5b21b6;margin:1px;margin-top:2px;width:55px;}".into())
    );
  }

  #[test]
  fn a_number_takes_px_under_a_kebab_case_name() {
    assert_eq!(
      css(json!({ "selector": ".a", "style": { "margin-top": 2, "flex-grow": 1, "--gap": 3 } })),
      Ok(".a{--gap:3;flex-grow:1;margin-top:2px;}".into())
    );
  }

  #[test]
  fn nesting_writes_nested_rules() {
    assert_eq!(
      css(json!({
        "selector": ".card",
        "style": { "color": "red" },
        "rules": [{ "selector": "&:hover", "style": { "color": "blue" } }],
      })),
      Ok(".card{color:red;&:hover{color:blue;}}".into())
    );
  }

  /// A value cannot close its declaration and open another, because it has to
  /// parse entirely as a value for its own property first.
  #[test]
  fn a_value_cannot_carry_a_second_declaration() {
    assert_eq!(
      css(json!({ "selector": ".card", "style": { "color": "red; width: 999px" } })),
      Err(CssSourceError::Declaration {
        name: "color".into(),
        value: "red; width: 999px".into(),
      })
    );
  }

  /// A selector cannot close its rule and open another.
  #[test]
  fn a_selector_cannot_carry_a_second_rule() {
    assert!(matches!(
      css(json!({ "selector": ".a{color:red}.b" })),
      Err(CssSourceError::Prelude {
        rule: "selector",
        ..
      })
    ));
    assert!(matches!(
      css(json!({ "selector": "}" })),
      Err(CssSourceError::Prelude {
        rule: "selector",
        ..
      })
    ));
    assert!(matches!(
      css(json!({ "selector": "@media print" })),
      Err(CssSourceError::Prelude {
        rule: "selector",
        ..
      })
    ));
  }

  #[test]
  fn keyframes_write_their_steps() {
    assert_eq!(
      css(json!({
        "keyframes": "spin",
        "steps": [
          { "offset": "from", "style": { "transform": "rotate(0deg)" } },
          { "offset": "50%, 75%", "style": { "opacity": "0.5" } },
          { "offset": "to", "style": { "transform": "rotate(360deg)" } },
        ],
      })),
      Ok(
        "@keyframes spin{from{transform:rotate(0deg);}50%, 75%{opacity:0.5;}to{transform:rotate(360deg);}}"
          .into()
      )
    );
  }

  #[test]
  fn a_keyframes_name_and_offset_cannot_carry_a_second_rule() {
    assert!(matches!(
      css(json!({ "keyframes": "a{}.b", "steps": [] })),
      Err(CssSourceError::Prelude {
        rule: "@keyframes name",
        ..
      })
    ));
    assert!(matches!(
      css(json!({ "keyframes": "spin", "steps": [{ "offset": "from{}.b" }] })),
      Err(CssSourceError::Prelude {
        rule: "keyframe offset",
        ..
      })
    ));
  }

  #[test]
  fn a_group_wraps_the_entries_it_holds() {
    assert_eq!(
      css(json!({
        "media": "(min-width: 800px)",
        "rules": [
          ".a{color:red}",
          { "selector": ".b", "style": { "width": "1px" } },
        ],
      })),
      Ok("@media (min-width: 800px){.a{color:red}.b{width:1px;}}".into())
    );
    assert_eq!(
      css(json!({ "supports": "(display: grid)", "rules": [{ "selector": ".a" }] })),
      Ok("@supports (display: grid){.a{}}".into())
    );
  }

  /// A layer with no entries declares its order alone.
  #[test]
  fn a_layer_writes_a_statement_without_entries() {
    assert_eq!(css(json!({ "layer": "base" })), Ok("@layer base;".into()));
    assert_eq!(
      css(json!({ "layer": "base.default", "rules": [{ "selector": ".a" }] })),
      Ok("@layer base.default{.a{}}".into())
    );
  }

  #[test]
  fn a_group_prelude_cannot_carry_a_second_rule() {
    assert!(matches!(
      css(json!({ "media": "print){} .b{color:red}(", "rules": [] })),
      Err(CssSourceError::Prelude { rule: "@media", .. })
    ));
    assert!(matches!(
      css(json!({ "supports": "(display:grid){} .b", "rules": [] })),
      Err(CssSourceError::Prelude {
        rule: "@supports",
        ..
      })
    ));
    assert!(matches!(
      css(json!({ "layer": "a{}.b" })),
      Err(CssSourceError::Prelude { rule: "@layer", .. })
    ));
  }

  /// A layer name is dot-separated identifiers alone: no quoted strings, and no
  /// reserved keywords, which would write CSS that means something else.
  #[test]
  fn a_layer_name_takes_identifiers_alone() {
    assert!(matches!(
      css(json!({ "layer": "\"base\"" })),
      Err(CssSourceError::Prelude { rule: "@layer", .. })
    ));
    assert!(matches!(
      css(json!({ "layer": "revert-layer" })),
      Err(CssSourceError::Prelude { rule: "@layer", .. })
    ));
    assert!(matches!(
      css(json!({ "layer": "base.revert-layer" })),
      Err(CssSourceError::Prelude { rule: "@layer", .. })
    ));
  }

  /// Only a layer has a statement form; a media or support group without its
  /// entries is a typo, not an empty block.
  #[test]
  fn a_media_or_supports_group_needs_its_rules() {
    assert!(from_value::<CssSource>(json!({ "media": "print" })).is_err());
    assert!(from_value::<CssSource>(json!({ "supports": "(display: grid)" })).is_err());
  }

  #[test]
  fn a_null_value_is_no_declaration() {
    assert_eq!(
      css(json!({ "selector": ".a", "style": { "color": null, "width": "1px" } })),
      Ok(".a{width:1px;}".into())
    );
  }

  /// A key set to `null` is rejected as the derived rule types rejected it, except a layer's
  /// `rules`, which they read as optional.
  #[test]
  fn a_null_key_is_not_a_missing_one() {
    let rejects = |source: Value| from_value::<CssSource>(source).is_err();

    assert!(rejects(json!({ "selector": ".a", "style": null })));
    assert!(rejects(json!({ "selector": ".a", "rules": null })));
    assert!(rejects(
      json!({ "media": "print", "rules": [], "style": null })
    ));
    assert!(rejects(json!({ "media": "print", "rules": null })));
    assert!(rejects(json!({ "keyframes": "spin", "steps": null })));
    assert!(rejects(
      json!({ "media": "print", "selector": null, "rules": [] })
    ));
    assert_eq!(
      css(json!({ "layer": "base", "rules": null })),
      Ok("@layer base;".into())
    );
  }
}
