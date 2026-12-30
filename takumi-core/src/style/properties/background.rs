use cssparser::{ParseError as CssParseError, Parser};

use crate::style::{impl_comma_list_from_css, unexpected_token, *};

/// Parsed `background` shorthand value.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Background {
  /// Background color.
  pub color: Option<ColorInput>,
  /// Background image.
  pub image: BackgroundImage,
  /// Background position.
  pub position: PositionValue,
  /// Background size.
  pub size: BackgroundSize,
  /// Background repeat.
  pub repeat: BackgroundRepeat,
  /// Background clip.
  pub clip: BackgroundClip,
  /// Background origin.
  pub origin: BackgroundOrigin,
}

impl ComputedValue for Background {
  fn make_computed(&mut self, sizing: &SizingContext) {
    self.image.make_computed(sizing);
    self.position.make_computed(sizing);
    self.size.make_computed(sizing);
  }
}

/// Blink's `ConsumeBackgroundAttachment`: `scroll`, `fixed`, or `local`.
fn parse_attachment<'i>(input: &mut Parser<'i>) -> ParseResult<'i, ()> {
  let ident = input.expect_ident()?;

  if ["scroll", "fixed", "local"]
    .iter()
    .any(|keyword| ident.eq_ignore_ascii_case(keyword))
  {
    return Ok(());
  }

  Err(CssParseError::unexpected_token())
}

/// The values one layer of the `background` or `mask` shorthand names.
pub(super) struct LayerValues {
  pub color: Option<ColorInput>,
  pub image: Option<BackgroundImage>,
  pub position: Option<PositionValue>,
  pub size: Option<BackgroundSize>,
  pub repeat: Option<BackgroundRepeat>,
  pub origin: Option<BackgroundOrigin>,
  pub clip: Option<BackgroundClip>,
  pub composite: Option<CompositeOperator>,
}

/// Blink's `EFillLayerType`: which shorthand a layer belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FillLayerType {
  Background,
  Mask,
}

/// Parses a layer of either shorthand. A mask layer takes `mask-composite` and no color or
/// attachment.
// One copy for both shorthands, which keeps the wasm small.
#[inline(never)]
pub(super) fn parse_layer<'i>(
  input: &mut crate::style::ValueParser<'_, 'i>,
  kind: FillLayerType,
) -> ParseResult<'i, LayerValues> {
  let mut color = None;
  let mut image = None;
  let mut position = None;
  let mut size = None;
  let mut repeat = None;
  let mut origin = None;
  let mut clip = None;
  let mut box_count = 0u8;
  let mut has_attachment = false;
  let mut composite = None;
  let is_mask = matches!(kind, FillLayerType::Mask);

  while !input.is_exhausted() && !next_is_comma(input) {
    if !is_mask
      && color.is_none()
      && let Ok(value) = input.try_parse(ColorInput::from_css)
    {
      color = Some(value);
      continue;
    }

    if position.is_none()
      && let Ok(value) =
        input.try_value(|input| PositionValue::parse(input, PositionSyntax::Background))
    {
      position = Some(value);

      size = input
        .try_value(|input| {
          input.expect_delim('/')?;
          BackgroundSize::from_css_in(input)
        })
        .ok();

      continue;
    }

    if image.is_none()
      && let Ok(value) = input.try_value(BackgroundImage::from_css_in)
    {
      image = Some(value);
      continue;
    }

    if repeat.is_none()
      && let Ok(value) = input.try_parse(BackgroundRepeat::from_css)
    {
      repeat = Some(value);
      continue;
    }

    // Approximate: takumi never scrolls, so `scroll` and `local` paint alike, and `fixed`, which
    // positions against the viewport, paints like them too.
    if !is_mask && !has_attachment && input.try_parse(parse_attachment).is_ok() {
      has_attachment = true;
      continue;
    }

    // A `<box>` value: the first sets origin (and clip), a second overrides
    // clip only. https://drafts.csswg.org/css-backgrounds/#background
    if box_count < 2
      && let Ok(value) = input.try_parse(|input| match kind {
        FillLayerType::Background => BackgroundClip::from_css(input),
        FillLayerType::Mask => MaskBox::from_css(input).map(BackgroundClip::from),
      })
    {
      if box_count == 0 {
        origin = Option::<BackgroundOrigin>::from(value);
      }
      clip = Some(value);
      box_count += 1;
      continue;
    }

    if is_mask
      && composite.is_none()
      && let Ok(value) = input.try_parse(CompositeOperator::from_css)
    {
      composite = Some(value);
      continue;
    }

    let token = input.next()?;

    return Err(match kind {
      FillLayerType::Background => unexpected_token!(Background, token),
      FillLayerType::Mask => unexpected_token!(MaskLayer, token),
    });
  }

  Ok(LayerValues {
    color,
    image,
    position,
    size,
    repeat,
    origin,
    clip,
    composite,
  })
}

impl<'i> FromCss<'i> for Background {
  fn from_css_in(input: &mut crate::style::ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let values = parse_layer(input, FillLayerType::Background)?;

    Ok(Background {
      color: values.color,
      image: values.image.unwrap_or_default(),
      position: values.position.unwrap_or_default(),
      size: values.size.unwrap_or_default(),
      repeat: values.repeat.unwrap_or_default(),
      clip: values.clip.unwrap_or_default(),
      origin: values.origin.unwrap_or_default(),
    })
  }

  const VALID_TOKENS: &'static [&'static str] =
    &["<color>", "<image>", "<position>", "<repeat>", "<clip>"];
}

/// A list of background properties (one per layer).
pub(crate) type Backgrounds = Box<[Background]>;

impl_comma_list_from_css!(Backgrounds, Background);

#[cfg(test)]
mod tests {
  use super::*;

  /// The shorthand takes the three-value `<bg-position>` that `background-position` does.
  #[test]
  fn a_three_value_position_parses_in_the_shorthand() {
    let background =
      Background::from_css_str("red right 10px top no-repeat").expect("the shorthand parses");

    assert_eq!(background.position.to_css_string(), "calc(100% - 10px) top");
  }

  #[test]
  fn test_parse_background_color_only() {
    assert_eq!(
      Background::from_css_str("red"),
      Ok(Background {
        color: Some(ColorInput::named("red")),
        ..Default::default()
      })
    );
  }

  #[test]
  fn test_parse_background_color_and_clip() {
    // A single `<box>` sets both origin and clip.
    assert_eq!(
      Background::from_css_str("red border-box"),
      Ok(Background {
        color: Some(ColorInput::named("red")),
        clip: BackgroundClip::BorderBox,
        origin: BackgroundOrigin::BorderBox,
        ..Default::default()
      })
    );
  }

  #[test]
  fn test_parse_background_two_boxes_origin_then_clip() {
    assert_eq!(
      Background::from_css_str("content-box border-box"),
      Ok(Background {
        origin: BackgroundOrigin::ContentBox,
        clip: BackgroundClip::BorderBox,
        ..Default::default()
      })
    );
  }

  #[test]
  fn test_parse_background_default_origin_is_padding_box() {
    assert_eq!(Background::default().origin, BackgroundOrigin::PaddingBox);
    assert_eq!(
      Background::from_css_str("red").unwrap().origin,
      BackgroundOrigin::PaddingBox
    );
  }

  #[test]
  fn test_parse_background_with_position_and_size() {
    assert_eq!(
      Background::from_css_str("center/cover"),
      Ok(Background {
        position: PositionValue(SpacePair::from_pair(
          PositionComponent::KeywordX(PositionKeywordX::Center),
          PositionComponent::KeywordY(PositionKeywordY::Center),
        )),
        size: BackgroundSize::Cover,
        ..Default::default()
      })
    );
  }

  #[test]
  fn test_parse_background_full() {
    assert_eq!(
      Background::from_css_str("no-repeat center/80% url(../img/image.png)"),
      Ok(Background {
        image: BackgroundImage::Url("../img/image.png".into()),
        position: PositionValue(SpacePair::from_pair(
          PositionComponent::KeywordX(PositionKeywordX::Center),
          PositionComponent::KeywordY(PositionKeywordY::Center),
        )),
        size: BackgroundSize::Explicit {
          width: Length::Percentage(80.0),
          height: Length::Auto,
        },
        repeat: BackgroundRepeat(
          BackgroundRepeatStyle::NoRepeat,
          BackgroundRepeatStyle::NoRepeat
        ),
        ..Default::default()
      })
    );
  }

  #[test]
  fn test_parse_background_empty() {
    assert_eq!(Background::from_css_str(""), Ok(Background::default()));
  }

  #[test]
  fn test_parse_background_invalid() {
    assert!(Background::from_css_str("invalid-value").is_err());
  }

  /// An attachment keyword is part of the shorthand, so the rest of the layer still applies.
  #[test]
  fn an_attachment_keeps_the_rest_of_the_layer() {
    for attachment in ["scroll", "fixed", "local"] {
      assert_eq!(
        Background::from_css_str(&format!("red {attachment}")),
        Background::from_css_str("red"),
        "{attachment}"
      );
    }

    assert!(Background::from_css_str("red fixed scroll").is_err());
  }

  #[test]
  fn test_parse_backgrounds_multiple_gradients() {
    assert_eq!(
      Backgrounds::from_css_str(
        "radial-gradient(circle at 80% 20%, #FF3D00 0%, transparent 40%), radial-gradient(circle at 20% 80%, #00E5FF 0%, transparent 40%)",
      ),
      Ok(
        vec![
          Background {
            image: BackgroundImage::Radial(
              RadialGradient::builder()
                .shape(RadialShape::Circle)
                .center(PositionValue(SpacePair::from_pair(
                  Length::Percentage(80.0).into(),
                  Length::Percentage(20.0).into(),
                )))
                .stops([
                  GradientStop::ColorHint {
                    color: Color([255, 61, 0, 255]).into(),
                    hint: Some(StopPosition(Length::Percentage(0.0))),
                  },
                  GradientStop::ColorHint {
                    color: ColorInput::named("transparent"),
                    hint: Some(StopPosition(Length::Percentage(40.0))),
                  },
                ])
                .build(),
            ),
            ..Default::default()
          },
          Background {
            image: BackgroundImage::Radial(
              RadialGradient::builder()
                .shape(RadialShape::Circle)
                .center(PositionValue(SpacePair::from_pair(
                  Length::Percentage(20.0).into(),
                  Length::Percentage(80.0).into(),
                )))
                .stops([
                  GradientStop::ColorHint {
                    color: Color([0, 229, 255, 255]).into(),
                    hint: Some(StopPosition(Length::Percentage(0.0))),
                  },
                  GradientStop::ColorHint {
                    color: ColorInput::named("transparent"),
                    hint: Some(StopPosition(Length::Percentage(40.0))),
                  },
                ])
                .build(),
            ),
            ..Default::default()
          },
        ]
        .into_boxed_slice()
      )
    );
  }
}
