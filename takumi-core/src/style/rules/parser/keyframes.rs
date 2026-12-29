use std::mem::take;

use cssparser::{
  AtRuleParser, ParseError, Parser, ParserState, QualifiedRuleParser, StyleSheetParser,
};

use super::{NestingContext, StyleDeclarationParser, StyleSheetFragment, recover};
use crate::{
  diagnostics::Warnings,
  error::StyleSheetParseError,
  keyframes::parse_keyframe_prelude,
  style::{DeclarationOrigin, DroppedValues, KeyframeRule, KeyframesRule, PropertyMask},
};

struct KeyframeRuleParser<'a> {
  warnings: &'a Warnings,
  lossy: bool,
}

impl<'i> QualifiedRuleParser<'i> for KeyframeRuleParser<'_> {
  type Prelude = Vec<f32>;
  type QualifiedRule = KeyframeRule;
  type Error = StyleSheetParseError;

  fn parse_prelude(
    &mut self,
    input: &mut Parser<'i>,
  ) -> Result<Self::Prelude, ParseError<Self::Error>> {
    parse_keyframe_prelude(input)
  }

  fn parse_block(
    &mut self,
    offsets: Self::Prelude,
    _location: &ParserState,
    input: &mut Parser<'i>,
  ) -> Result<Self::QualifiedRule, ParseError<Self::Error>> {
    let declarations = StyleDeclarationParser {
      warnings: self.warnings,
      origin: DeclarationOrigin::StyleSheet,
      takes_important: false,
    }
    .parse_list(input, self.lossy)
    .map_err(|(error, _)| error)?;

    Ok(KeyframeRule {
      offsets,
      declarations,
    })
  }
}

impl<'i> AtRuleParser<'i> for KeyframeRuleParser<'_> {
  type Prelude = ();
  type AtRule = KeyframeRule;
  type Error = StyleSheetParseError;
}

impl NestingContext<'_> {
  pub(super) fn parse_keyframes_block<'i>(
    self,
    name: String,
    input: &mut Parser<'i>,
  ) -> Result<StyleSheetFragment, ParseError<StyleSheetParseError>> {
    let mut parser = KeyframeRuleParser {
      warnings: self.warnings,
      lossy: self.lossy,
    };
    let mut keyframes = Vec::new();
    let mut dropped = DroppedValues::default();

    for keyframe in recover(
      StyleSheetParser::new(input, &mut parser),
      self.lossy,
      &mut dropped,
    ) {
      keyframes.push(keyframe?);
    }
    let mut ignored = Vec::new();

    self
      .warnings
      .replay(&dropped.report(&PropertyMask::new(), &mut ignored));
    for keyframe in &mut keyframes {
      ignored.extend(take(&mut keyframe.declarations.ignored));
    }

    let mut rule = KeyframesRule::builder()
      .name(name)
      .keyframes(keyframes)
      .build();
    rule.media_queries = super::Condition::list(self.media_queries);

    Ok(StyleSheetFragment {
      keyframes: vec![rule],
      ignored,
      ..StyleSheetFragment::default()
    })
  }
}
