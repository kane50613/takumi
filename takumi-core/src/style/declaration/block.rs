use crate::resources::cache::Allocation;
use std::{borrow::Cow, str::FromStr};

use crate::diagnostics::{Warning, WarningKind, Warnings};
use crate::error::StyleDeclarationBlockParseError;
use cssparser::{Delimiter, Parser};
use smallvec::SmallVec;
use thin_vec::ThinVec;

use crate::style::{
  BackgroundImage, ContentItem, ContentValue, CssInput, DeclarationOrigin, IgnoredDeclaration,
  IgnoredReason, LonghandId, ParseMode, ParseResult, ParsedDeclarations, PropertyId, PropertyMask,
  RejectedValue, Style, StyleDeclaration, drop_shows, is_inert_style_key, is_vendor_style_key,
  rules::parser::StyleDeclarationParser, skip_to_bang, split_important,
};

/// React writes nothing for `condition && value` when false, or for an empty string.
fn writes_nothing(input: &CssInput<'_>) -> bool {
  match input {
    CssInput::Bool(value) => !value,
    CssInput::Text(value) => value.is_empty(),
    _ => false,
  }
}

impl<'de> serde::Deserialize<'de> for StyleDeclarationBlock {
  fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
  where
    D: serde::Deserializer<'de>,
  {
    Style::deserialize(deserializer).map(Into::into)
  }
}

impl From<Style> for StyleDeclarationBlock {
  fn from(style: Style) -> Self {
    style.declarations
  }
}

/// Which declarations in a block carry `!important`, one bit per position.
/// Stays unallocated while nothing is important, which is the common block.
#[derive(Debug, Clone, Default, PartialEq)]
pub(in crate::style) struct ImportantBits(ThinVec<u64>);

impl ImportantBits {
  fn is_empty(&self) -> bool {
    self.0.is_empty()
  }

  fn get(&self, index: usize) -> bool {
    self
      .0
      .get(index / 64)
      .is_some_and(|word| word & (1 << (index % 64)) != 0)
  }

  fn set(&mut self, index: usize) {
    let word = index / 64;

    if word >= self.0.len() {
      self.0.resize(word + 1, 0);
    }

    self.0[word] |= 1 << (index % 64);
  }

  fn push(&mut self, index: usize, important: bool) {
    if important {
      self.set(index);
    }
  }

  fn set_all(&mut self, len: usize) {
    for index in 0..len {
      self.set(index);
    }
  }

  fn append(&mut self, offset: usize, other: &Self) {
    for index in 0..other.0.len() * 64 {
      if other.get(index) {
        self.set(offset + index);
      }
    }
  }
}

/// The length of the text, and of one separator each, a block's values with memory of their own were read from, which bounds
/// that memory. How a value was written makes no two blocks differ.
#[derive(Debug, Clone, Copy, Default)]
struct ValueText(usize);

impl PartialEq for ValueText {
  fn eq(&self, _: &Self) -> bool {
    true
  }
}

/// Ordered specified declarations plus the set of important properties.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StyleDeclarationBlock {
  /// Ordered declarations in source order.
  pub(crate) declarations: ThinVec<StyleDeclaration>,
  /// Custom property names a utility engine wrote as the element's own
  /// composition state, which stops at the element that set it.
  pub(crate) element_state: SmallVec<[Box<str>; 2]>,
  /// Which of `declarations` are `!important`.
  important: ImportantBits,
  /// The declarations parsing dropped from this block.
  pub(crate) ignored: ThinVec<IgnoredDeclaration>,
  /// What to warn of when a style sheet's rule first matches, or a sheet takes its keyframe.
  pub(crate) warnings: ThinVec<Warning>,
  value_text: ValueText,
}

/// A style object's value that did not parse.
pub(in crate::style) struct DroppedObjectValue {
  key: String,
  property: PropertyId,
  value: String,
  message: String,
}

impl StyleDeclarationBlock {
  /// The most a value holds on the heap for each byte of its text: `mask: 0,0,…`, whose layers of two
  /// bytes take over 100 each and leave a list half empty. `takumi/tests/cache_weights.rs` tries every
  /// kind of value against it.
  pub(crate) const HEAP_PER_TEXT_BYTE: usize = 112;

  /// Whether a value is of a type that can hold memory of its own.
  pub(crate) fn owns_heap(&self) -> bool {
    self.iter().any(StyleDeclaration::owns_heap)
  }

  /// The storage of its lists and at most what its values hold, without the text in them.
  pub(crate) fn list_bytes(&self) -> usize {
    self.declarations.allocated_bytes()
      + self.important.0.allocated_bytes()
      + self.element_state.allocated_bytes()
      + self.ignored.allocated_bytes()
      + Warning::list_bytes(&self.warnings)
      + self.value_text.0 * Self::HEAP_PER_TEXT_BYTE
  }

  /// What the block retains outside itself.
  pub(crate) fn heap_bytes(&self) -> usize {
    let declarations = self.declarations.iter().map(|value| match value {
      StyleDeclaration::CustomProperty(name, value) => name.capacity() + value.capacity(),
      StyleDeclaration::VarRef(themed) => themed.heap_bytes(),
      _ => value
        .deferred()
        .map_or(0, |deferred| deferred.specified_value.capacity()),
    });
    let element_state = self.element_state.iter().map(|name| name.len());
    let ignored = self
      .ignored
      .iter()
      .map(|ignored| ignored.property.capacity() + ignored.value.capacity());

    self.list_bytes()
      + declarations
        .chain(element_state)
        .chain(ignored)
        .sum::<usize>()
  }

  fn from_parsed_declarations(declarations: ParsedDeclarations, important: bool) -> Self {
    let mut block = Self::default();
    block.append_parsed_declarations(declarations, important);
    block
  }

  /// Records a name a utility engine wrote as this element's own state.
  pub(crate) fn push_element_state(&mut self, name: &str) {
    if self
      .element_state
      .iter()
      .all(|existing| existing.as_ref() != name)
    {
      self.element_state.push(name.into());
    }
  }

  pub(crate) fn extend_element_state<'n>(&mut self, names: impl IntoIterator<Item = &'n str>) {
    for name in names {
      self.push_element_state(name);
    }
  }

  /// Appends a declaration without synthesizing companion 3D resets (for parsers and internal
  /// block transforms that already preserve paired declarations).
  pub(crate) fn push_raw(&mut self, declaration: StyleDeclaration, important: bool) {
    self.important.push(self.declarations.len(), important);
    self.declarations.push(declaration);
  }

  /// Appends a declaration and records whether it was important.
  pub fn push(&mut self, declaration: StyleDeclaration, important: bool) {
    #[cfg(feature = "native-motion")]
    let companion = match &declaration {
      StyleDeclaration::TransformOrigin(_) => {
        Some(StyleDeclaration::TransformOriginZ(crate::style::Length::zero()))
      }
      StyleDeclaration::Translate(_) => {
        Some(StyleDeclaration::TranslateZ(crate::style::Length::zero()))
      }
      StyleDeclaration::Rotate(_) => Some(StyleDeclaration::RotateAxis(
        crate::style::RotateAxis::default(),
      )),
      StyleDeclaration::Scale(_) => Some(StyleDeclaration::ScaleZ(crate::style::ScaleZ::default())),
      StyleDeclaration::CssWideKeyword(LonghandId::TransformOrigin, keyword) => Some(
        StyleDeclaration::CssWideKeyword(LonghandId::TransformOriginZ, *keyword),
      ),
      StyleDeclaration::CssWideKeyword(LonghandId::Translate, keyword) => Some(
        StyleDeclaration::CssWideKeyword(LonghandId::TranslateZ, *keyword),
      ),
      StyleDeclaration::CssWideKeyword(LonghandId::Rotate, keyword) => Some(
        StyleDeclaration::CssWideKeyword(LonghandId::RotateAxis, *keyword),
      ),
      StyleDeclaration::CssWideKeyword(LonghandId::Scale, keyword) => Some(
        StyleDeclaration::CssWideKeyword(LonghandId::ScaleZ, *keyword),
      ),
      _ => None,
    };
    self.push_raw(declaration, important);
    #[cfg(feature = "native-motion")]
    if let Some(companion) = companion {
      self.push_raw(companion, important);
    }
  }

  /// Appends what the `key: value` entry of a style object declares, or records it as ignored,
  /// giving back a dropped value and its warning.
  pub(in crate::style) fn push_object_entry(
    &mut self,
    key: Cow<'_, str>,
    css_input: CssInput<'_>,
    mut parse: impl FnMut(PropertyId, &CssInput<'_>) -> Result<ParsedDeclarations, RejectedValue>,
  ) -> Option<DroppedObjectValue> {
    if matches!(css_input, CssInput::Nothing) {
      return None;
    }

    let property = PropertyId::from_camel_case(&key);

    if property == PropertyId::Ignored {
      let value = css_input.to_string();
      self.ignored.push(IgnoredDeclaration::new(
        key.as_ref(),
        &value,
        IgnoredReason::UnknownProperty,
        DeclarationOrigin::StyleObject,
      ));
      if !writes_nothing(&css_input) && !is_vendor_style_key(&key) && !is_inert_style_key(&key) {
        self.warnings.push(
          WarningKind::UnsupportedValue {
            message: format!(
              "ignored the property `{key}` in a `style` object, since takumi does not support it. Check its spelling."
            ),
          }
          .into(),
        );
      }
      return None;
    }

    let (css_input, important) = split_important(css_input);

    if matches!(property, PropertyId::Custom) {
      if matches!(css_input, CssInput::Text(_) | CssInput::Number(_)) {
        self.push(
          StyleDeclaration::CustomProperty(key.into_owned(), css_input.to_string()),
          important,
        );
      }
    } else {
      // An invalid value drops only its declaration, as CSS 2.2 4.2 rules for illegal values:
      // https://www.w3.org/TR/CSS22/syndata.html#parsing-errors
      match parse(property, &css_input) {
        Ok(declarations) => {
          self.append_parsed_declarations(declarations, important);
        }
        Err(error) => {
          let value = css_input.to_string();

          self.ignored.push(IgnoredDeclaration::new(
            key.as_ref(),
            &value,
            IgnoredReason::InvalidValue,
            DeclarationOrigin::StyleObject,
          ));

          if !writes_nothing(&css_input) {
            return Some(DroppedObjectValue {
              key: key.as_ref().to_owned(),
              property,
              value,
              message: error.message(&key, property, &css_input),
            });
          }
        }
      }
    }

    None
  }

  /// Holds the warning of each of `dropped` whose loss shows beside what the object did set.
  pub(in crate::style) fn hold_dropped(&mut self, dropped: Vec<DroppedObjectValue>) {
    if dropped.is_empty() {
      return;
    }

    let set = self.longhands();

    for DroppedObjectValue {
      key,
      property,
      value,
      message,
    } in dropped
    {
      if !is_vendor_style_key(&key) && drop_shows(&key, property, &value, &set) {
        self
          .warnings
          .push(WarningKind::InvalidCss { message }.into());
      }
    }
  }

  /// The longhands the block's declarations set.
  pub(crate) fn longhands(&self) -> PropertyMask {
    let mut longhands = PropertyMask::new();

    for declaration in &self.declarations {
      longhands.union(&declaration.affected_longhands());
    }

    longhands
  }

  fn append_parsed_declarations(&mut self, declarations: ParsedDeclarations, important: bool) {
    for declaration in declarations {
      self.push_raw(declaration, important);
    }
  }

  /// Whether a declaration is `!important`.
  pub fn has_important(&self) -> bool {
    !self.important.is_empty()
  }

  /// The longhands its `!important` declarations set.
  #[cfg(test)]
  pub(crate) fn important_longhands(&self) -> PropertyMask {
    let mut longhands = PropertyMask::new();

    for (index, declaration) in self.declarations.iter().enumerate() {
      if self.important.get(index) {
        longhands.union(&declaration.affected_longhands());
      }
    }
    longhands
  }

  /// Marks the block `!important`, the way a shorthand hands the marker to
  /// every longhand it expands into.
  pub(crate) fn mark_important(&mut self) {
    self.important.set_all(self.declarations.len());
  }

  /// Splits the block at the two ends of the cascade: a layer's important
  /// declarations beat the layers that beat its normal ones.
  pub(crate) fn split_importance(self) -> (Self, Self) {
    if self.important.is_empty() {
      return (self, Self::default());
    }

    let mut normal = Self {
      value_text: self.value_text,
      ignored: self.ignored,
      warnings: self.warnings,
      ..Self::default()
    };
    let mut important = Self::default();

    let flags = self.important;
    let element_state = self.element_state;

    for (index, declaration) in self.declarations.into_iter().enumerate() {
      let is_important = flags.get(index);
      let target = if is_important {
        &mut important
      } else {
        &mut normal
      };

      // The name belongs to whichever side kept the declaration that wrote it,
      // which can be both.
      if let StyleDeclaration::CustomProperty(name, _) = &declaration
        && element_state.iter().any(|state| state.as_ref() == name)
      {
        target.push_element_state(name);
      }

      target.push_raw(declaration, is_important);
    }

    (normal, important)
  }

  /// The declarations that are `!important`, or those that are not.
  pub(crate) fn with_importance(&self, important: bool) -> impl Iterator<Item = &StyleDeclaration> {
    self
      .iter()
      .enumerate()
      .filter(move |&(index, _)| self.important.get(index) == important)
      .map(|(_, declaration)| declaration)
  }

  /// Appends another block's declarations and importance.
  pub(crate) fn append(&mut self, other: Self) {
    self.value_text.0 += other.value_text.0;
    self.extend_element_state(other.element_state.iter().map(Box::as_ref));
    self
      .important
      .append(self.declarations.len(), &other.important);
    self.declarations.extend(other.declarations);
    self.ignored.extend(other.ignored);
    self.warnings.extend(other.warnings);
  }

  /// Iterates over the declarations in source order.
  pub fn iter(&self) -> std::slice::Iter<'_, StyleDeclaration> {
    self.declarations.iter()
  }

  /// Whether a declaration sets `longhand`.
  pub(crate) fn sets(&self, longhand: LonghandId) -> bool {
    self
      .declarations
      .iter()
      .any(|declaration| declaration.affects(longhand))
  }

  /// The number of declarations in this block.
  pub fn len(&self) -> usize {
    self.declarations.len()
  }

  /// Whether this block has no declarations.
  pub fn is_empty(&self) -> bool {
    self.declarations.is_empty()
  }

  /// Collects resource URLs referenced by declarations in this block.
  pub fn image_urls(&self) -> impl Iterator<Item = &str> {
    fn background_image_url(image: &BackgroundImage) -> Option<&str> {
      if let BackgroundImage::Url(url) = image {
        Some(url.as_ref())
      } else {
        None
      }
    }

    /// Those in a value `var()` has yet to be put in or is to give.
    fn urls(value: &str) -> impl Iterator<Item = &str> {
      value.split("url(").skip(1).filter_map(|rest| {
        let (url, _) = rest.split_once(')')?;

        Some(url.trim().trim_matches(['"', '\'']))
      })
    }

    self
      .iter()
      .flat_map(|declaration| -> Box<dyn Iterator<Item = &str> + '_> {
        match declaration {
          StyleDeclaration::BackgroundImage(Some(images))
          | StyleDeclaration::MaskImage(Some(images)) => {
            Box::new(images.iter().filter_map(background_image_url))
          }
          StyleDeclaration::ListStyleImage(image) => {
            Box::new(image.image().and_then(background_image_url).into_iter())
          }
          StyleDeclaration::Content(ContentValue::Items(items)) => {
            Box::new(items.iter().filter_map(|item| match item {
              ContentItem::Image(image) => background_image_url(image.as_ref()),
              _ => None,
            }))
          }
          StyleDeclaration::CustomProperty(_, value) => Box::new(urls(value)),
          declaration => Box::new(
            declaration
              .deferred()
              .into_iter()
              .flat_map(|deferred| urls(&deferred.specified_value)),
          ),
        }
      })
  }

  /// Parses one declaration block for the given property name.
  pub(crate) fn parse<'i>(
    name: &str,
    input: &mut Parser<'i>,
    origin: DeclarationOrigin,
  ) -> ParseResult<'i, Self> {
    Self::parse_property(PropertyId::from_kebab_case(name), name, input, origin)
  }

  /// Parses a declaration's value, which ends at its first top-level `!` unless the property is
  /// custom or unknown.
  pub(crate) fn parse_declaration_value<'i>(
    property: PropertyId,
    name: &str,
    input: &mut Parser<'i>,
    origin: DeclarationOrigin,
  ) -> ParseResult<'i, Self> {
    if matches!(property, PropertyId::Custom | PropertyId::Ignored) {
      return Self::parse_property(property, name, input, origin);
    }

    // CSS Syntax takes `!important` off a value before the property's grammar reads it, as Stylo
    // does with this delimiter.
    // <https://drafts.csswg.org/css-syntax-3/#consume-declaration>
    // <https://github.com/servo/stylo/blob/49b39a356d034efd7102f17b20e110aa008b7554/style/properties/declaration_block.rs#L1564-L1566>
    input.parse_until_before(Delimiter::Bang, |input| {
      Self::parse_property(property, name, input, origin)
    })
  }

  /// Parses one declaration block for `property`, which `name` names.
  pub(in crate::style) fn parse_property<'i>(
    property: PropertyId,
    name: &str,
    input: &mut Parser<'i>,
    origin: DeclarationOrigin,
  ) -> ParseResult<'i, Self> {
    let start = input.position();

    if property == PropertyId::Ignored {
      property.parse_declarations(name, &mut ParseMode::Css.parser(input))?;

      let mut block = Self::default();

      block.ignored.push(IgnoredDeclaration::new(
        name,
        input.slice_from(start),
        IgnoredReason::UnknownProperty,
        origin,
      ));
      return Ok(block);
    }

    // Detect var() up-front; otherwise a partial parse (e.g. `0 var(--y)`)
    // would commit before deferral. See #712.
    if property != PropertyId::Custom {
      let state = input.state();
      skip_to_bang(input);
      if let Some(deferred) = property.deferred(input.slice_from(start).trim()) {
        return Ok(Self::from_parsed_declarations(deferred, false));
      }
      input.reset(&state);
    }

    property
      .parse_declarations(name, &mut ParseMode::Css.parser(input))
      .map(|declarations| {
        let mut block = Self::from_parsed_declarations(declarations, false);

        if block.owns_heap() {
          block.value_text = ValueText(input.slice_from(start).len() + 1);
        }

        block
      })
  }

  /// Parses a declaration list as a `style` attribute is read, dropping only the declarations that fail.
  pub fn parse_loosy(input: &str) -> Self {
    Warnings::logged(|warnings| Self::parse_attribute(input, warnings))
  }

  pub(crate) fn parse_attribute(input: &str, warnings: &Warnings) -> Self {
    Self::parse_list(input, true, warnings).unwrap_or_default()
  }

  fn parse_list(
    input: &str,
    lossy: bool,
    warnings: &Warnings,
  ) -> Result<Self, StyleDeclarationBlockParseError> {
    StyleDeclarationParser {
      warnings,
      origin: DeclarationOrigin::StyleAttribute,
      takes_important: true,
    }
    .parse_list(&mut Parser::new(input), lossy)
    .map_err(
      |(error, context)| StyleDeclarationBlockParseError::InvalidDeclarationBlock {
        input: input.to_owned(),
        context: context.to_owned(),
        reason: error.to_string(),
      },
    )
  }
}

impl FromStr for StyleDeclarationBlock {
  type Err = StyleDeclarationBlockParseError;

  fn from_str(input: &str) -> Result<Self, Self::Err> {
    Warnings::logged(|warnings| Self::parse_list(input, false, warnings))
  }
}
