use std::fmt;

use cssparser::Parser;

use super::{line_names_bytes, parse_line_names, write_space_separated};
use crate::style::{
  ComputedValue, FromCss, GridTrackSize, Holds, ParseResult, SizingContext, ToCss, ValueParser,
};

/// Represents a grid repeat track
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct GridRepeatTrack {
  /// The size of the grid track
  pub size: GridTrackSize,
  /// The names for the line preceding this track within the repeat() clause
  pub names: Vec<String>,
  /// The names for the final line after the last track within the repeat() clause
  /// Only set on the last track of the repeat fragment. For other tracks this is None.
  pub end_names: Option<Vec<String>>,
}

impl ComputedValue for GridRepeatTrack {
  fn make_computed(&mut self, sizing: &SizingContext) {
    self.size.make_computed(sizing);
  }

  fn list_bytes(&self, held: &mut Holds) -> usize {
    self.size.list_bytes(held)
      + line_names_bytes(&self.names)
      + self.end_names.as_deref().map_or(0, line_names_bytes)
  }
}

impl<'i> FromCss<'i> for GridRepeatTrack {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let mut names: Vec<String> = Vec::new();

    while input.try_parse(Parser::expect_square_bracket_block).is_ok() {
      names.extend(parse_line_names(input)?);
    }

    let size = GridTrackSize::from_css_in(input)?;

    while input.try_parse(Parser::expect_square_bracket_block).is_ok() {
      names.extend(parse_line_names(input)?);
    }

    Ok(GridRepeatTrack {
      size,
      names,
      end_names: None,
    })
  }

  const VALID_TOKENS: &'static [&'static str] = &["<line-names>", "<track-size>"];
}

impl ToCss for GridRepeatTrack {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    if !self.names.is_empty() {
      dest.write_str("[")?;
      write_space_separated(dest, &self.names)?;
      dest.write_str("] ")?;
    }
    self.size.to_css(dest)?;
    if let Some(end_names) = &self.end_names
      && !end_names.is_empty()
    {
      dest.write_str(" [")?;
      write_space_separated(dest, end_names)?;
      dest.write_str("]")?;
    }
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use cssparser::Parser;

  use super::*;
  use crate::style::GridLength;

  #[test]
  fn test_parse_repeat_track_with_names() {
    let mut parser = Parser::new("[a b] 1fr [c]");
    let track = GridRepeatTrack::from_css(&mut parser);

    assert_eq!(
      track,
      Ok(GridRepeatTrack {
        size: GridTrackSize::Fixed(GridLength::Fr(1.0)),
        names: vec!["a".to_string(), "b".to_string(), "c".to_string()],
        end_names: None,
      })
    );
  }
}
