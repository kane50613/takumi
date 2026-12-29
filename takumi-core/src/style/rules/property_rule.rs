use cssparser::{ParseError, Parser, RuleBodyParser, match_ignore_ascii_case};

use crate::{
  error::{StyleSheetParseError, StyleSheetParseErrorKind},
  style::{
    PropertySyntax, RawDeclaration, RawDeclarationParser, rules::media_query::MediaQueryList,
  },
};

/// A registered custom property from an `@property` rule.
#[derive(Debug, Clone, PartialEq)]
pub struct PropertyRule {
  /// Custom property name, including the leading `--`.
  pub name: String,
  /// The values the property takes.
  pub syntax: PropertySyntax,
  /// Whether the property inherits.
  pub inherits: bool,
  /// Declared `initial-value`, if any.
  pub initial_value: Option<String>,
  /// Media queries this rule is gated behind.
  pub media_queries: Vec<MediaQueryList>,
}

pub(super) fn parse_property_rule<'i>(
  property_name: String,
  input: &mut Parser<'i>,
) -> Result<PropertyRule, ParseError<StyleSheetParseError>> {
  let mut parser = RawDeclarationParser;
  let mut syntax = None;
  let mut inherits = None;
  let mut initial_value = None;
  let mut invalid_inherits = false;

  for descriptor in RuleBodyParser::new(input, &mut parser) {
    let RawDeclaration {
      name,
      value,
      important,
    } = descriptor.map_err(|(error, ..)| error)?;

    // Blink parses descriptors without the `!important` annotation, so one that has it is invalid.
    if important {
      continue;
    }

    match_ignore_ascii_case! { &name,
      "syntax" => syntax = Some(value.to_owned()),
      "inherits" => match_ignore_ascii_case! { &value,
        "true" => inherits = Some(true),
        "false" => inherits = Some(false),
        _ => invalid_inherits = true,
      },
      "initial-value" => initial_value = Some(value.to_owned()),
      _ => {},
    }
  }

  if invalid_inherits {
    return Err(ParseError::custom(
      StyleSheetParseErrorKind::PropertyInheritsMustBeBoolean,
    ));
  }

  let Some(syntax) = syntax else {
    return Err(ParseError::custom(
      StyleSheetParseErrorKind::MissingPropertySyntax,
    ));
  };
  let Some(inherits) = inherits else {
    return Err(ParseError::custom(
      StyleSheetParseErrorKind::MissingPropertyInherits,
    ));
  };

  // The descriptor is one CSS string, which the syntax is read from once decoded.
  let mut syntax_input = Parser::new(&syntax);
  let decoded = syntax_input.expect_string().map(ToString::to_string).ok();
  let syntax = decoded
    .filter(|_| syntax_input.is_exhausted())
    .and_then(|decoded| decoded.parse::<PropertySyntax>().ok())
    .ok_or_else(|| ParseError::custom(StyleSheetParseErrorKind::InvalidPropertySyntax))?;

  // css-properties-values-api-1 2.1: only the universal syntax may leave the initial value out,
  // and any other must take it and compute it without an element.
  let initial_value = match (&syntax, initial_value) {
    (PropertySyntax::Universal, initial_value) => initial_value,
    (_, None) => {
      return Err(ParseError::custom(
        StyleSheetParseErrorKind::MissingPropertyInitialValue,
      ));
    }
    (_, Some(value)) if syntax.is_computationally_independent(&value) => {
      syntax.compute(&value, None)
    }
    _ => {
      return Err(ParseError::custom(
        StyleSheetParseErrorKind::InvalidPropertyInitialValue,
      ));
    }
  };

  Ok(PropertyRule {
    name: property_name,
    syntax,
    inherits,
    initial_value,
    media_queries: Vec::new(),
  })
}
