/// A CSS function's name, argument grammar and optional neutral argument.
/// URL tokens also accept the unquoted form, which has no nested block.
macro_rules! css_functions {
  (
    $(#[$attr:meta])*
    pub enum $name:ident {
      $($(#[$doc:meta])* $variant:ident($ty:ty) => $css:literal, $parse:expr $(, $(@cfg($anim_cfg:meta))? $neutral:expr)?;)+
      ;
      url => $url:expr, $invalid:expr;
      $($(#[$extra_doc:meta])* $extra:ident($extra_ty:ty) $(if $condition:meta)?,)+
    }
    $($list:item)*
  ) => {
    $(#[$attr])*
    pub enum $name {
      $($(#[$doc])* $variant($ty),)+
      $($(#[$extra_doc])* $(#[cfg($condition)])? $extra($extra_ty),)+
    }

    impl<'i> FromCss<'i> for $name {
      const VALID_TOKENS: &'static [&'static str] = &[$(concat!("<", $css, "()>"),)+ "<url()>"];

      fn from_css_in(parser: &mut crate::style::ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
        enum Function {
          Url,
          $($variant,)+
        }

        let token = parser.next()?;
        let kind = match token {
          Token::UnquotedUrl(url) => return ($url)(url.as_ref()),
          Token::Function(function) => match_ignore_ascii_case! {function,
            "url" => Function::Url,
            $($css => Function::$variant,)+
            _ => return Err(unexpected_token!(token)),
          },
          _ => return Err(($invalid)(token)),
        };
        parser.nested(|input| match kind {
          Function::Url => ($url)(input.expect_string()?.as_ref()),
          $(Function::$variant => ($parse)(input).map(Self::$variant),)+
        })
      }
    }

    impl ToCss for $name {
      $($list)*
      fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        match self {
          $(Self::$variant(value) => {
            dest.write_str(concat!($css, "("))?;
            value.to_css(dest)?;
            dest.write_char(')')
          })+
          $($(#[cfg($condition)])? Self::$extra(value) => value.to_css(dest),)+
        }
      }
    }

    impl ComputedValue for $name {
      fn make_computed(&mut self, sizing: &SizingContext) {
        match self {
          $(Self::$variant(value) => value.make_computed(sizing),)+
          _ => {}
        }
      }

      fn list_bytes(&self, held: &mut $crate::style::Holds) -> usize {
        match self {
          $(Self::$variant(value) => value.list_bytes(held),)+
          $($(#[cfg($condition)])? Self::$extra(value) => value.list_bytes(held),)+
        }
      }
      $crate::style::css_functions!(@animate $($($(@cfg($anim_cfg))? $variant => $neutral,)?)+);
    }
  };
  (@animate) => {};
  (@animate @cfg($anim_cfg:meta) $variant:ident => $neutral:expr,) => {
    #[cfg($anim_cfg)]
    const LIST_INTERPOLATION: ListInterpolationStrategy =
      ListInterpolationStrategy::PadToLongestWithNeutral;
    #[cfg($anim_cfg)]
    fn neutral_value_like(other: &Self) -> Option<Self> {
      match other {
        Self::$variant(value) => ($neutral)(value).map(Self::$variant),
        _ => None,
      }
    }
    #[cfg($anim_cfg)]
    const IS_DISCRETE: bool = false;
    #[cfg($anim_cfg)]
    fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
      match (from, to) {
        (Self::$variant(a), Self::$variant(b)) => Self::$variant(at.between(a, b)),
        _ => discrete(from, to, at.progress),
      }
    }
  };
  (@animate $($variant:ident => $neutral:expr,)+) => {
    const LIST_INTERPOLATION: ListInterpolationStrategy =
      ListInterpolationStrategy::PadToLongestWithNeutral;
    fn neutral_value_like(other: &Self) -> Option<Self> {
      match other {
        $(Self::$variant(value) => ($neutral)(value).map(Self::$variant),)+
        _ => None,
      }
    }
    const IS_DISCRETE: bool = false;

    fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
      match (from, to) {
        $((Self::$variant(a), Self::$variant(b)) => Self::$variant(at.between(a, b)),)+
        _ => discrete(from, to, at.progress),
      }
    }
  };
}

pub(crate) use css_functions;
