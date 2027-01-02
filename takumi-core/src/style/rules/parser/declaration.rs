use cssparser::{
  AtRuleParser, CowRcStr, DeclarationParser, ParseError, Parser, ParserState, QualifiedRuleParser,
  RuleBodyItemParser, RuleBodyParser, parse_important,
};

use super::log_ignored;
use crate::{
  diagnostics::Warnings,
  error::StyleSheetParseError,
  style::{
    DeclarationOrigin, DroppedValues, PropertyId, StyleDeclarationBlock, unsupported_property,
  },
};

/// Parses one declaration, recording a property takumi does not support as written in `origin`.
pub(crate) struct StyleDeclarationParser<'a> {
  pub(crate) warnings: &'a Warnings,
  pub(crate) origin: DeclarationOrigin,
  /// Whether a declaration may end in `!important`, which a keyframe's may not.
  /// <https://drafts.csswg.org/css-animations-1/#keyframes>
  pub(crate) takes_important: bool,
}

impl<'i> DeclarationParser<'i> for StyleDeclarationParser<'_> {
  type Declaration = StyleDeclarationBlock;
  type Error = StyleSheetParseError;

  fn parse_value(
    &mut self,
    name: CowRcStr<'i>,
    input: &mut Parser<'i>,
    _state: &ParserState,
  ) -> Result<Self::Declaration, ParseError<Self::Error>> {
    let property = PropertyId::from_kebab_case(&name);
    let location = (property == PropertyId::Ignored).then(|| input.current_source_location());

    let mut declarations = if self.takes_important {
      StyleDeclarationBlock::parse_declaration_value(property, &name, input, self.origin)
    } else {
      StyleDeclarationBlock::parse_property(property, &name, input, self.origin)
    }
    .map_err(ParseError::into)?;

    if let Some(location) = location
      && let Some(ignored) = declarations.ignored.first()
      && let Some(kind) = unsupported_property(&name, &ignored.value, location)
    {
      self.warnings.push(kind);
    }

    if self.takes_important && input.try_parse(parse_important).is_ok() {
      declarations.mark_important();
    }
    Ok(declarations)
  }
}

impl<'i> QualifiedRuleParser<'i> for StyleDeclarationParser<'_> {
  type Prelude = ();
  type QualifiedRule = StyleDeclarationBlock;
  type Error = StyleSheetParseError;
}

impl<'i> AtRuleParser<'i> for StyleDeclarationParser<'_> {
  type Prelude = ();
  type AtRule = StyleDeclarationBlock;
  type Error = StyleSheetParseError;
}

impl<'i> RuleBodyItemParser<'i, StyleDeclarationBlock, StyleSheetParseError>
  for StyleDeclarationParser<'_>
{
  fn parse_qualified(&self) -> bool {
    false
  }
  fn parse_declarations(&self) -> bool {
    true
  }
}

impl StyleDeclarationParser<'_> {
  pub(in crate::style) fn parse_list<'i>(
    mut self,
    input: &mut Parser<'i>,
    lossy: bool,
  ) -> Result<StyleDeclarationBlock, (ParseError<StyleSheetParseError>, &'i str)> {
    let origin = self.origin;
    let mut block = StyleDeclarationBlock::default();
    let mut dropped = DroppedValues::default();

    for result in RuleBodyParser::new(input, &mut self) {
      match result {
        Ok(declarations) => block.append(declarations),
        Err((_, source, location)) if lossy => {
          log_ignored(source, location);
          dropped.push(source, origin, location);
        }
        Err((error, context, _)) => return Err((error, context)),
      }
    }

    if !dropped.is_empty() {
      let set = block.longhands();
      self
        .warnings
        .replay(&dropped.report(&set, &mut block.ignored));
    }
    Ok(block)
  }
}
