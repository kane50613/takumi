use std::{
  fmt,
  iter::successors,
  sync::{Arc, OnceLock},
};

use bitflags::bitflags;
use cssparser::{Parser, Token};
use typed_builder::TypedBuilder;

use crate::{
  context::ResolvedStyle,
  style::{
    AbsoluteColor, BoxDecorationBreak, Color, ColorInput, ComputedStyle, ComputedValue, Float,
    FromCss, Holds, InterpolationContext, Length, ParseResult, SizingContext, ToCss, ValueParser,
    discrete, impl_computed_fields, impl_css_enum, unexpected_token, write_keywords,
  },
};

bitflags! {
  /// Represents a collection of text decoration lines.
  #[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
  #[non_exhaustive]
  pub struct TextDecorationLines: u8 {
    /// Underline text decoration.
    const UNDERLINE = 0b001;
    /// Line-through text decoration.
    const LINE_THROUGH = 0b010;
    /// Overline text decoration.
    const OVERLINE = 0b100;
  }
}

impl TextDecorationLines {
  const KEYWORDS: [(Self, &'static str); 3] = [
    (Self::UNDERLINE, "underline"),
    (Self::LINE_THROUGH, "line-through"),
    (Self::OVERLINE, "overline"),
  ];

  fn from_keyword(ident: &str) -> Option<Self> {
    Self::KEYWORDS
      .into_iter()
      .find(|(_, keyword)| ident.eq_ignore_ascii_case(keyword))
      .map(|(line, _)| line)
  }
}

impl<'i> FromCss<'i> for TextDecorationLines {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let parse_one = |input: &mut Parser<'i>, allow_none: bool| -> ParseResult<'i, Self> {
      let token = input.next()?;
      let Token::Ident(ident) = token else {
        return Err(unexpected_token!(token));
      };
      if allow_none && ident.eq_ignore_ascii_case("none") {
        return Ok(Self::empty());
      }
      Self::from_keyword(ident).ok_or_else(|| unexpected_token!(token))
    };
    let mut lines = parse_one(input, true)?;
    if !lines.is_empty() {
      while let Ok(line) = input.try_parse(|input| parse_one(input, false)) {
        lines |= line;
      }
    }
    Ok(lines)
  }

  const VALID_TOKENS: &'static [&'static str] = &["underline", "line-through", "overline"];
}

impl ComputedValue for TextDecorationLines {}

crate::style::impl_css_enum! {
  /// Represents text decoration thickness options.
  #[derive(Debug, Clone, PartialEq)]
  #[non_exhaustive]
  pub enum TextDecorationThickness {
    /// Use the font's default thickness, fallback to `auto` if not available.
    FromFont => "from-font",
    ;
    /// Use a specific length.
    Length(Length) => &["<length>", "<percentage>"],
  }
}

impl Default for TextDecorationThickness {
  fn default() -> Self {
    Self::Length(Length::Auto)
  }
}

/// `text-decoration-inset`: how far each end of a decoration line pulls in from its text.
/// <https://drafts.csswg.org/css-text-decor-4/#text-decoration-inset-property>
#[derive(Debug, Clone, PartialEq)]
pub enum TextDecorationInset {
  /// A small inset from the line's thickness that keeps adjacent lines apart.
  Auto,
  /// The insets of the start and the end.
  Edges(Length, Length),
}

impl Default for TextDecorationInset {
  fn default() -> Self {
    Self::Edges(Length::zero(), Length::zero())
  }
}

impl ComputedValue for TextDecorationInset {
  fn make_computed(&mut self, sizing: &SizingContext) {
    if let Self::Edges(start, end) = self {
      start.make_computed(sizing);
      end.make_computed(sizing);
    }
  }

  fn list_bytes(&self, held: &mut Holds) -> usize {
    match self {
      Self::Edges(start, end) => start.list_bytes(held) + end.list_bytes(held),
      Self::Auto => 0,
    }
  }

  const IS_DISCRETE: bool = false;

  fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
    match (from, to) {
      (Self::Edges(from_start, from_end), Self::Edges(to_start, to_end)) => Self::Edges(
        at.between(from_start, to_start),
        at.between(from_end, to_end),
      ),
      _ => discrete(from, to, at.progress),
    }
  }
}

impl<'i> FromCss<'i> for TextDecorationInset {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    if input
      .try_parse(|input| input.expect_ident_matching("auto"))
      .is_ok()
    {
      return Ok(Self::Auto);
    }

    let start = Length::from_css_in(input)?;
    let end = input
      .try_value(Length::from_css_in)
      .unwrap_or(start.clone());

    if matches!(start, Length::Auto) || matches!(end, Length::Auto) {
      return Err(input.new_error_for_next_token());
    }

    Ok(Self::Edges(start, end))
  }

  const VALID_TOKENS: &'static [&'static str] = &["auto", "<length>", "<percentage>"];
}

impl ToCss for TextDecorationInset {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::Auto => dest.write_str("auto"),
      Self::Edges(start, end) => {
        start.to_css(dest)?;

        if end != start {
          dest.write_char(' ')?;
          end.to_css(dest)?;
        }

        Ok(())
      }
    }
  }
}

/// A `text-decoration-inset` resolved for rendering: each edge a fixed length plus a fraction of
/// the length of the decorated run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SizedTextDecorationInset {
  /// A small inset from the line's thickness.
  Auto,
  /// The start and end insets.
  Edges(SizedInsetLength, SizedInsetLength),
}

/// A `<length-percentage>` resolved but for its percentage, which a run's length settles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SizedInsetLength {
  fixed: f32,
  fraction: f32,
}

impl SizedInsetLength {
  /// `length` resolved against `sizing`, its percentage kept.
  fn new(length: &Length, zoom: f32) -> Self {
    let fixed = length.used_px(zoom, 0.0);

    Self {
      fixed,
      fraction: length.used_px(zoom, 1.0) - fixed,
    }
  }

  /// The length against a run `reference` long.
  pub(crate) fn resolve(self, reference: f32) -> f32 {
    self.fixed + self.fraction * reference
  }

  /// Whether it is zero whatever the run.
  pub(crate) fn is_zero(self) -> bool {
    self.fixed == 0.0 && self.fraction == 0.0
  }
}

impl SizedTextDecorationInset {
  /// Blink's `TextDecorationInset::ResolveAutoInset`: half the thickness, from one to two pixels.
  pub(crate) fn auto_inset(thickness: f32) -> f32 {
    (thickness / 2.0).clamp(1.0, 2.0)
  }

  /// Whether it pulls no end in.
  pub(crate) fn is_zero(self) -> bool {
    matches!(self, Self::Edges(start, end) if start.is_zero() && end.is_zero())
  }
}

impl TextDecorationInset {
  /// The inset resolved against `sizing`.
  pub(crate) fn sized(&self, zoom: f32) -> SizedTextDecorationInset {
    match self {
      Self::Auto => SizedTextDecorationInset::Auto,
      Self::Edges(start, end) => SizedTextDecorationInset::Edges(
        SizedInsetLength::new(start, zoom),
        SizedInsetLength::new(end, zoom),
      ),
    }
  }
}

/// Decoration thickness resolved for rendering.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SizedTextDecorationThickness {
  /// A tenth of the font size.
  Auto,
  /// Use the font's own thickness.
  FromFont,
  /// A thickness in pixels.
  Value(f32),
}

/// A decoration a decorating box applies to the text inside it, as Blink's
/// `AppliedTextDecoration`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AppliedTextDecoration {
  /// Which lines it draws.
  pub line: TextDecorationLines,
  /// How it draws them.
  pub style: TextDecorationStyle,
  /// Their color.
  pub color: Color,
  /// Their thickness.
  pub thickness: SizedTextDecorationThickness,
  /// Extra offset of the underline away from the text, in pixels, or `None` for `auto`.
  pub underline_offset: Option<f32>,
  /// Which baseline the underline is measured from.
  pub underline_position: TextUnderlinePosition,
  /// How far each end of its lines pulls in.
  pub inset: SizedTextDecorationInset,
  /// Whether its insets apply to each fragment of the decorating box or to the box as a whole.
  pub box_decoration_break: BoxDecorationBreak,
}

/// The decorations a box's text paints, outermost decorating box first, as Blink's
/// `AppliedTextDecorations`.
#[derive(Debug, Clone, Default)]
pub struct AppliedTextDecorations(Option<Arc<Innermost>>);

/// The innermost decoration, and the ones around it, which the boxes around share.
#[derive(Debug)]
struct Innermost {
  has_custom_inset: bool,
  outer: AppliedTextDecorations,
  own: AppliedTextDecoration,
  /// All of them as one list, made for the first box that paints them.
  list: OnceLock<Box<[AppliedTextDecoration]>>,
}

impl PartialEq for AppliedTextDecorations {
  fn eq(&self, other: &Self) -> bool {
    self.as_slice() == other.as_slice()
  }
}

impl AppliedTextDecorations {
  /// These decorations with `own` inside them.
  fn with(self, own: AppliedTextDecoration) -> Self {
    Self(Some(Arc::new(Innermost {
      has_custom_inset: self.has_custom_inset()
        || (matches!(own.inset, SizedTextDecorationInset::Edges(..)) && !own.inset.is_zero()),
      outer: self,
      own,
      list: OnceLock::new(),
    })))
  }

  /// These decorations propagated into a child box, as Blink's `StyleAdjuster` does.
  pub(crate) fn for_child(&self, parent: &ComputedStyle, child: &ResolvedStyle) -> Self {
    let (style, zoom, font_size) = (&child.style, child.zoom(), child.font_size());
    let display = if parent.base_data.display.should_blockify_children() {
      style.base_data.display.as_blockified()
    } else {
      style.base_data.display
    };
    let stops = style.base_data.float != Float::None
      || style.base_data.position.is_out_of_flow()
      || (display.is_inline_level() && !display.is_inline());
    let inherited = if stops { Self::default() } else { self.clone() };
    let Some(line) = style
      .visual_data
      .text_decoration_line
      .filter(|line| !line.is_empty())
    else {
      return inherited;
    };
    let own = AppliedTextDecoration {
      line,
      style: style.misc_data.text_decoration_style,
      color: decoration_color(child).to_rgba8(),
      thickness: style.resolved_text_decoration_thickness(zoom, font_size),
      underline_offset: style
        .misc_inherited1_data
        .text_underline_offset
        .resolve_px(zoom, font_size),
      underline_position: style.misc_inherited_data.text_underline_position,
      inset: style.misc3_data.text_decoration_inset.sized(zoom),
      box_decoration_break: style.box_data.box_decoration_break,
    };

    inherited.with(own)
  }

  /// Whether any decoration needs run widths, without flattening the inherited chain.
  pub(crate) fn has_custom_inset(&self) -> bool {
    self.0.as_ref().is_some_and(|inner| inner.has_custom_inset)
  }

  /// The decorations, outermost first.
  pub fn as_slice(&self) -> &[AppliedTextDecoration] {
    let Some(innermost) = &self.0 else {
      return &[];
    };

    innermost.list.get_or_init(|| {
      let chain = successors(Some(innermost), |inner| inner.outer.0.as_ref());
      let mut list: Vec<_> = chain.map(|inner| inner.own).collect();

      list.reverse();
      list.into()
    })
  }

  /// Whether no decoration applies.
  pub fn is_empty(&self) -> bool {
    self.0.is_none()
  }
}

/// Blink's `ComputedStyle::DecorationColorIncludingFallback`: a `currentColor` decoration takes the
/// text's stroke colour when it strokes with one that is neither `currentColor` nor transparent
/// with a transparent `currentColor`, and its fill colour otherwise.
fn decoration_color(resolved: &ResolvedStyle) -> AbsoluteColor {
  let (style, current_color) = (&resolved.style, resolved.current_color());
  let decoration = &style.misc3_data.text_decoration_color;

  if !matches!(decoration, ColorInput::CurrentColor) {
    return decoration.resolve(current_color);
  }

  let text = &style.misc_inherited1_data;
  let strokes = text
    .webkit_text_stroke_width
    .as_ref()
    .is_some_and(|width| width.used_px(resolved.zoom(), resolved.font_size()) > 0.0);

  if strokes
    && let Some(stroke) = text.webkit_text_stroke_color.as_ref().filter(|stroke| {
      !matches!(stroke, ColorInput::CurrentColor)
        && !stroke
          .resolve(AbsoluteColor::TRANSPARENT)
          .is_fully_transparent()
    })
  {
    return stroke.resolve(current_color);
  }
  text
    .webkit_text_fill_color
    .as_ref()
    .map_or(current_color, |fill| fill.resolve(current_color))
}

impl FromIterator<AppliedTextDecoration> for AppliedTextDecorations {
  fn from_iter<I: IntoIterator<Item = AppliedTextDecoration>>(iter: I) -> Self {
    iter.into_iter().fold(Self::default(), Self::with)
  }
}

impl ToCss for TextDecorationLines {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    write_keywords(
      dest,
      Self::KEYWORDS
        .into_iter()
        .filter(|(line, _)| self.contains(*line))
        .map(|(_, keyword)| keyword),
      "none",
    )
  }
}

crate::style::impl_css_enum! {
  /// Represents the `text-underline-offset` value, shifting the underline away from
  /// the text. Positive lengths move it further from the text.
  #[derive(Debug, Clone, PartialEq, Default)]
  #[non_exhaustive]
  pub enum TextUnderlineOffset {
    /// Use the font's default underline position.
    #[default]
    Auto => "auto",
    ;
    /// Offset by a specific length; percentages resolve against `1em`.
    Length(Length) => &["<length>", "<percentage>"],
  }
}

impl TextUnderlineOffset {
  /// Resolves the offset to pixels, or `None` for `auto`.
  fn resolve_px(&self, zoom: f32, font_size: f32) -> Option<f32> {
    match self {
      Self::Auto => None,
      Self::Length(length) => Some(length.used_px(zoom, font_size)),
    }
  }
}

impl_css_enum! {
  /// The `text-underline-position` property, without the vertical `left` and `right`.
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  #[non_exhaustive]
  pub enum TextUnderlinePosition {
    /// Use the font's underline metrics.
    #[default]
    Auto => "auto",
    /// Use the font's underline metrics, falling back to `auto` when the font has none.
    FromFont => "from-font",
    /// Place the underline below the text's descenders.
    Under => "under",
  }
}

impl_css_enum! {
  /// How a text decoration line is drawn.
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  #[non_exhaustive]
  pub enum TextDecorationStyle {
    /// One solid line.
    #[default]
    Solid => "solid",
    /// Two solid lines.
    Double => "double",
    /// A line of dots.
    Dotted => "dotted",
    /// A line of dashes.
    Dashed => "dashed",
    /// A wavy line.
    Wavy => "wavy",
  }
}

/// Parsed `text-decoration` value.
#[derive(Debug, Default, Clone, PartialEq, TypedBuilder)]
#[builder(field_defaults(default))]
#[non_exhaustive]
pub struct TextDecoration {
  /// Text decoration line style.
  pub line: TextDecorationLines,
  /// Text decoration style.
  pub style: TextDecorationStyle,
  /// Optional text decoration color.
  pub color: ColorInput,
  /// Optional text decoration thickness.
  pub thickness: TextDecorationThickness,
}

impl_computed_fields!(make_only TextDecoration => color, thickness);

// <text-decoration-line> || <text-decoration-style> || <color> || <text-decoration-thickness>
crate::style::values::grammar::css_value! {
  unordered TextDecoration Repeated &[
    "none",
    "underline",
    "line-through",
    "overline",
    "solid",
    "double",
    "dotted",
    "dashed",
    "wavy",
    "from-font",
    "<color>",
    "<length>",
    "<percentage>",
  ], {
    line |= TextDecorationLines::from_css,
    style = TextDecorationStyle::from_css,
    color = ColorInput::from_css,
    thickness = TextDecorationThickness::from_css_in,
  }
}

impl_css_enum! {
  /// Controls whether text decoration should skip descenders.
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  #[non_exhaustive]
  pub enum TextDecorationSkipInk {
    /// Skip descenders and glyph interiors when painting decorations.
    #[default]
    Auto => "auto",
    /// Do not skip ink; paint decoration continuously.
    None => "none",
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::FromCssStr;
  use crate::{
    context::BoxStyle,
    style::{Color, Style, StyleDeclarationBlock},
  };

  #[test]
  fn a_child_box_shares_the_decorations_around_it() {
    let own = AppliedTextDecoration {
      line: TextDecorationLines::UNDERLINE,
      style: TextDecorationStyle::default(),
      color: Color::black(),
      thickness: SizedTextDecorationThickness::Auto,
      underline_offset: None,
      underline_position: TextUnderlinePosition::Auto,
      inset: TextDecorationInset::default().sized(1.0),
      box_decoration_break: BoxDecorationBreak::Slice,
    };
    let parent: AppliedTextDecorations = [own; 2].into_iter().collect();
    let child = parent.clone().with(own);
    let outer = child.0.as_ref().and_then(|inner| inner.outer.0.as_ref());

    assert!(
      outer
        .zip(parent.0.as_ref())
        .is_some_and(|(a, b)| Arc::ptr_eq(a, b))
    );
    assert!(!child.has_custom_inset());
    let edge = SizedInsetLength {
      fixed: 1.0,
      fraction: 0.0,
    };
    let custom = child
      .clone()
      .with(AppliedTextDecoration {
        inset: SizedTextDecorationInset::Edges(edge, edge),
        ..own
      })
      .with(own);
    assert!(custom.has_custom_inset());
    assert!(
      successors(custom.0.as_ref(), |inner| inner.outer.0.as_ref())
        .all(|inner| inner.list.get().is_none())
    );
    assert_eq!(child.as_slice(), [own; 3]);
  }

  /// A `currentColor` decoration takes the stroke colour of stroked text, else its fill colour, as
  /// Blink's `DecorationColorIncludingFallback` falls back, and `thin` strokes 1px wide.
  #[test]
  fn a_current_color_decoration_falls_back_to_the_stroke_then_the_fill() {
    let (blue, red, green) = (
      Color([0, 0, 255, 255]),
      Color([255, 0, 0, 255]),
      Color([0, 128, 0, 255]),
    );
    let color = |css: &str| {
      let style = Style::from(StyleDeclarationBlock::parse_loosy(&format!(
        "-webkit-text-fill-color: rgb(255,0,0); {css}"
      )))
      .inherit(&ComputedStyle::default());

      decoration_color(&BoxStyle::with_current_color(Color::black().into()).with_style(style))
    };

    assert_eq!(
      color("-webkit-text-stroke-width: thin; -webkit-text-stroke-color: rgb(0,0,255)"),
      blue.into()
    );
    assert_eq!(color("-webkit-text-stroke-color: rgb(0,0,255)"), red.into());
    assert_eq!(
      color("-webkit-text-stroke-width: thin; -webkit-text-stroke-color: transparent"),
      red.into()
    );
    // Blink tests the stroke against a transparent `currentColor`, which this mix is.
    assert_eq!(
      color(
        "-webkit-text-stroke-width: thin; -webkit-text-stroke-color: color-mix(in srgb, currentColor, transparent)"
      ),
      red.into()
    );
    assert_eq!(
      color(
        "-webkit-text-stroke-width: thin; -webkit-text-stroke-color: rgb(0,0,255); text-decoration-color: green"
      ),
      green.into()
    );
  }

  /// `text-decoration-inset` takes `auto` or one or two lengths, a lone length for both ends.
  #[test]
  fn text_decoration_inset_parses_one_or_two_lengths() {
    assert_eq!(
      TextDecorationInset::from_css_str("auto"),
      Ok(TextDecorationInset::Auto)
    );
    assert_eq!(
      TextDecorationInset::from_css_str("10px"),
      Ok(TextDecorationInset::Edges(
        Length::Px(10.0),
        Length::Px(10.0)
      ))
    );
    assert_eq!(
      TextDecorationInset::from_css_str("10% -2px"),
      Ok(TextDecorationInset::Edges(
        Length::Percentage(10.0),
        Length::Px(-2.0)
      ))
    );
    assert!(TextDecorationInset::from_css_str("10px auto").is_err());
  }

  #[test]
  fn test_parse_text_decoration_none() {
    assert_eq!(
      TextDecoration::from_css_str("none"),
      Ok(TextDecoration::builder().build())
    );
    assert_eq!(
      TextDecorationLines::from_css_str("none"),
      Ok(TextDecorationLines::empty())
    );
  }

  #[test]
  fn test_parse_text_decoration_underline() {
    assert_eq!(
      TextDecoration::from_css_str("underline"),
      Ok(
        TextDecoration::builder()
          .line(TextDecorationLines::UNDERLINE)
          .build()
      )
    );
  }

  #[test]
  fn test_parse_text_decoration_line_through() {
    assert_eq!(
      TextDecoration::from_css_str("line-through"),
      Ok(
        TextDecoration::builder()
          .line(TextDecorationLines::LINE_THROUGH)
          .build()
      )
    );
  }

  #[test]
  fn test_parse_text_decoration_underline_solid() {
    assert_eq!(
      TextDecoration::from_css_str("underline solid"),
      Ok(
        TextDecoration::builder()
          .line(TextDecorationLines::UNDERLINE)
          .style(TextDecorationStyle::Solid)
          .build()
      )
    );
  }

  #[test]
  fn test_parse_text_decoration_line_through_solid_red() {
    assert_eq!(
      TextDecoration::from_css_str("line-through solid red"),
      Ok(
        TextDecoration::builder()
          .line(TextDecorationLines::LINE_THROUGH)
          .style(TextDecorationStyle::Solid)
          .color(ColorInput::named("red"))
          .build()
      )
    );
  }

  #[test]
  fn a_thickness_right_after_the_line_keeps_its_value() {
    assert_eq!(
      TextDecoration::from_css_str("overline 12px red"),
      Ok(
        TextDecoration::builder()
          .line(TextDecorationLines::OVERLINE)
          .color(ColorInput::named("red"))
          .thickness(TextDecorationThickness::Length(Length::Px(12.0)))
          .build()
      )
    );
  }

  #[test]
  fn test_parse_text_decoration_styles() {
    for (css, style) in [
      ("underline double", TextDecorationStyle::Double),
      ("underline dotted", TextDecorationStyle::Dotted),
      ("underline dashed", TextDecorationStyle::Dashed),
      ("underline wavy", TextDecorationStyle::Wavy),
    ] {
      assert_eq!(
        TextDecoration::from_css_str(css),
        Ok(
          TextDecoration::builder()
            .line(TextDecorationLines::UNDERLINE)
            .style(style)
            .build()
        )
      );
    }
  }

  #[test]
  fn test_parse_text_decoration_multiple_lines() {
    assert_eq!(
      TextDecoration::from_css_str("underline line-through solid red"),
      Ok(
        TextDecoration::builder()
          .line(TextDecorationLines::UNDERLINE | TextDecorationLines::LINE_THROUGH)
          .style(TextDecorationStyle::Solid)
          .color(ColorInput::named("red"))
          .build()
      )
    );
  }

  #[test]
  fn test_parse_text_decoration_invalid() {
    let result = TextDecoration::from_css_str("invalid");
    assert!(result.is_err());
  }

  #[test]
  fn test_parse_text_underline_offset_auto() {
    assert_eq!(
      TextUnderlineOffset::from_css_str("auto"),
      Ok(TextUnderlineOffset::Auto)
    );
  }

  #[test]
  fn test_parse_text_underline_offset_length() {
    assert_eq!(
      TextUnderlineOffset::from_css_str("3px"),
      Ok(TextUnderlineOffset::Length(Length::Px(3.0)))
    );
  }

  #[test]
  fn test_parse_text_underline_offset_invalid() {
    assert!(TextUnderlineOffset::from_css_str("solid").is_err());
  }

  #[test]
  fn test_parse_text_underline_position() {
    assert_eq!(
      TextUnderlinePosition::from_css_str("auto"),
      Ok(TextUnderlinePosition::Auto)
    );
    assert_eq!(
      TextUnderlinePosition::from_css_str("from-font"),
      Ok(TextUnderlinePosition::FromFont)
    );
    assert_eq!(
      TextUnderlinePosition::from_css_str("under"),
      Ok(TextUnderlinePosition::Under)
    );
  }

  #[test]
  fn test_parse_text_underline_position_invalid() {
    assert!(TextUnderlinePosition::from_css_str("left").is_err());
  }
}
