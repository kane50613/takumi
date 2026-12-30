use cssparser::{Parser, Token};

use super::{NamedGridAreas, at_value_end, parse_line_names};
use crate::style::{
  FromCss, GridLength, GridTemplateAreas, GridTemplateComponent, GridTemplateComponents,
  GridTrackSize, Length, ParseResult, ValueParser, unexpected_token,
};

/// Represents the `grid-template` shorthand.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GridTemplate {
  /// The `grid-template-rows` value, `None` for `none`.
  pub rows: Option<GridTemplateComponents>,
  /// The `grid-template-columns` value, `None` for `none`.
  pub columns: Option<GridTemplateComponents>,
  /// The `grid-template-areas` value, `None` for `none`.
  pub areas: Option<GridTemplateAreas>,
}

impl GridTemplate {
  /// Blink's `ConsumeGridTemplateRowsAndAreasAndColumns`:
  /// `[ <line-names>? <string> <track-size>? <line-names>? ]+ [ / <explicit-track-list> ]?`.
  fn from_areas<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let mut areas = NamedGridAreas::default();
    let mut rows = Vec::new();
    let mut columns = None;

    loop {
      if input.try_parse(Parser::expect_square_bracket_block).is_ok() {
        let names = parse_line_names(input)?;

        match rows.last_mut() {
          Some(GridTemplateComponent::LineNames(trailing)) => trailing.extend(names),
          _ => rows.push(GridTemplateComponent::LineNames(names)),
        }
      }

      let token = input.next()?;
      let Token::QuotedString(text) = token else {
        return Err(unexpected_token!(token));
      };

      if !areas.push_row(text) {
        return Err(unexpected_token!(token));
      }
      rows.push(GridTemplateComponent::Single(
        input
          .try_value(GridTrackSize::from_css_in)
          .unwrap_or(GridTrackSize::Fixed(GridLength::Unit(Length::Auto))),
      ));
      if input.try_parse(Parser::expect_square_bracket_block).is_ok() {
        rows.push(GridTemplateComponent::LineNames(parse_line_names(input)?));
      }
      if at_value_end(input) {
        break;
      }
      if input.try_parse(|input| input.expect_delim('/')).is_ok() {
        columns = Some(track_list(input, false)?);
        break;
      }
    }

    Ok(Self {
      rows: Some(rows),
      columns,
      areas: Some(areas.finish()),
    })
  }
}

impl<'i> FromCss<'i> for GridTemplate {
  /// Blink's `ConsumeGridTemplateShorthand`.
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    if let Ok(template) = input.try_value(|input| -> ParseResult<'i, Self> {
      let rows = track_listing(input)?;

      input.expect_delim('/')?;
      Ok(Self {
        rows,
        columns: track_listing(input)?,
        areas: None,
      })
    }) {
      return Ok(template);
    }
    if let Ok(template) = input.try_value(Self::from_areas) {
      return Ok(template);
    }

    input.expect_ident_matching("none")?;
    Ok(Self::default())
  }

  const VALID_TOKENS: &'static [&'static str] = &["none", "<track-list>", "<string>"];
}

/// Blink's `ConsumeGridTemplatesRowsOrColumns`: `none`, as `None`, or a track list.
pub(super) fn track_listing<'i>(
  input: &mut ValueParser<'_, 'i>,
) -> ParseResult<'i, Option<GridTemplateComponents>> {
  if input
    .try_parse(|input| input.expect_ident_matching("none"))
    .is_ok()
  {
    return Ok(None);
  }

  track_list(input, true).map(Some)
}

/// A `grid-template-rows` or `grid-template-columns` track list holding at least one track, and
/// no `repeat()` or `subgrid` unless `allows_repeat`.
fn track_list<'i>(
  input: &mut ValueParser<'_, 'i>,
  allows_repeat: bool,
) -> ParseResult<'i, GridTemplateComponents> {
  let components = GridTemplateComponents::from_css_in(input)?;

  if components.first() == Some(&GridTemplateComponent::Subgrid) {
    if !allows_repeat {
      return Err(input.new_error_for_next_token());
    }
    return Ok(components);
  }

  let has_track = components
    .iter()
    .any(|component| !matches!(component, GridTemplateComponent::LineNames(_)));
  let has_repeat = components
    .iter()
    .any(|component| matches!(component, GridTemplateComponent::Repeat(..)));

  if !has_track || (has_repeat && !allows_repeat) {
    return Err(input.new_error_for_next_token());
  }
  Ok(components)
}
