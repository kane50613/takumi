//! What a utility writes: the row of Tailwind's table its name finds, with the class's value and
//! modifier put in.

use std::{borrow::Cow, iter, slice, sync::Arc};

use smallvec::SmallVec;

use super::{
  decode_arbitrary_value,
  table::{self, UtilityRow, theme_variable},
  value::{LENGTH, Reading, Value, find_top_level, negated, unquoted},
};
use crate::{
  sort_key::sort_by_key,
  style::{
    ColorInput, DeferredDeclaration, FromCssStr, ParseMode, ParsedDeclarations, PropertyId,
    StyleDeclaration, StyleDeclarationBlock, TwVarRef, values::number,
  },
};

/// The utilities whose colours a `--tw-*-color` variable replaces.
const SHADOWS: [&str; 4] = ["shadow", "inset-shadow", "text-shadow", "drop-shadow"];
/// The variables beside a `--text-*` one, with the property each sets and the state it gives way to.
const TEXT_COMPANIONS: [(&str, &str); 3] = [
  ("line-height", "--tw-leading"),
  ("letter-spacing", "--tw-tracking"),
  ("font-weight", "--tw-font-weight"),
];

/// A utility's declarations and what Tailwind sorts them by.
#[derive(Default)]
pub(super) struct Utility {
  pub(super) declarations: StyleDeclarationBlock,
  /// Whether they apply to every child but the last, as `space-x-2` does.
  pub(super) between_children: bool,
  /// Where the properties sort, in the order they are written.
  pub(super) properties: SmallVec<[u16; 4]>,
  /// The theme variables it has no value without, any one of which will do.
  pub(super) needs: Vec<String>,
  /// Whether a property does not take the value it was given.
  invalid: bool,
  /// How many declarations Tailwind writes.
  pub(super) count: usize,
}

/// The `/…` after a utility.
#[derive(Clone, Copy)]
struct Modifier<'c>(&'c str);

impl<'c> Modifier<'c> {
  /// `token` and the modifier after it.
  fn split(token: &'c str) -> (&'c str, Option<Self>) {
    match find_top_level(token, '/') {
      Some(slash) => (&token[..slash], Some(Self(&token[slash + 1..]))),
      None => (token, None),
    }
  }

  /// The CSS in brackets, or the variable in parentheses.
  fn arbitrary(self) -> Option<Cow<'c, str>> {
    match Value::parse(self.0)? {
      Value::Arbitrary { css, .. } => Some(css),
      Value::Named(_) => None,
    }
  }

  /// The opacity it spells, as Tailwind's `asColor` reads one.
  fn alpha(self) -> Option<String> {
    let Some(css) = self.arbitrary() else {
      return match Value::Named(self.0).named("#%")? {
        Reading::Known(css) => Some(css),
        Reading::Themed(_) => None,
      };
    };

    Some(match number::parse(&css) {
      Some(alpha) => format!("{}%", alpha * 100.0),
      None => css.into_owned(),
    })
  }

  /// The line height it gives a font size.
  fn line_height(self) -> Option<Reading> {
    if let Some(css) = self.arbitrary() {
      return Some(Reading::Known(css.into_owned()));
    }
    if self.0 == "none" {
      return Some(Reading::Known("1".to_owned()));
    }

    let name = Value::Named(self.0);

    name.named("s").or_else(|| name.named("--leading"))
  }

  /// The interpolation it gives a gradient, as Tailwind's `resolveInterpolationModifier` does.
  fn interpolation(self) -> Option<String> {
    if let Some(css) = self.arbitrary() {
      return Some(format!("in {css}"));
    }

    Some(match self.0 {
      "longer" | "shorter" | "increasing" | "decreasing" => format!("in oklch {} hue", self.0),
      space => format!("in {space}"),
    })
  }
}

impl Utility {
  /// The utility `token` names, its variants and `!` taken off, or `None` when Tailwind has none.
  pub(super) fn parse(token: &str) -> Option<Self> {
    if token.starts_with('[') {
      return Self::arbitrary_property(token);
    }

    // A fraction is part of the value.
    Self::read(token, None).or_else(|| match Modifier::split(token) {
      (token, Some(modifier)) if !modifier.0.is_empty() => Self::read(token, Some(modifier)),
      _ => None,
    })
  }

  /// One declaration.
  pub(super) fn property(name: &str, css: &str) -> Self {
    let mut utility = Self::default();

    utility.sort_by([name]);
    utility.declare(name, css, &[]);
    utility
  }

  /// `[mask-type:alpha]`.
  fn arbitrary_property(token: &str) -> Option<Self> {
    let (token, modifier) = Modifier::split(token);
    let (name, css) = token
      .strip_prefix('[')?
      .strip_suffix(']')?
      .split_once(':')?;

    if name.is_empty() || !name.bytes().all(super::is_ident_byte) {
      return None;
    }

    let css = decode_arbitrary_value(css);
    let css = match modifier {
      Some(modifier) => mixed(&css, &modifier.alpha()?),
      None => css.into_owned(),
    };

    (!css.trim().is_empty()).then(|| Self::property(name, &css))
  }

  fn read(token: &str, modifier: Option<Modifier<'_>>) -> Option<Self> {
    let (token, negative) = match token.strip_prefix('-') {
      Some(token) => (token, true),
      None => (token, false),
    };
    let bracket = token
      .ends_with([']', ')'])
      .then(|| token.find("-[").or_else(|| token.find("-(")))
      .flatten();
    // One the default theme has a value for goes before one only the document's theme could.
    let mut themed = None;

    for (length, mut rows) in table::utilities(&token[..bracket.unwrap_or(token.len())]) {
      let Some(value) = token[length..].strip_prefix('-') else {
        match rows.find(|row| row.values.is_empty() && !negative) {
          Some(row) => return Self::literal(row, modifier),
          None => continue,
        }
      };
      let rows: SmallVec<[UtilityRow; 4]> = rows
        .filter(|row| !row.values.is_empty())
        .filter(|row| !negative || row.negates())
        .collect();

      match Self::functional(&token[..length], &rows, value, negative, modifier) {
        Some(utility) if utility.needs.is_empty() => return Some(utility),
        Some(utility) => {
          themed.get_or_insert(utility);
        }
        // What stands in brackets has one name before it.
        None if bracket.is_some() => return None,
        None => {}
      }
    }
    themed
  }

  /// A utility whose whole name has a row.
  fn literal(row: UtilityRow, modifier: Option<Modifier<'_>>) -> Option<Self> {
    let mut utility = Self::from_row(row);

    match modifier {
      Some(modifier) => utility
        .write_modified(row, "", &[], modifier)
        .then_some(utility),
      None => {
        utility.write_with(row, "", &[]);
        Some(utility)
      }
    }
  }

  /// The utility `root`, which `rows` write, with `value`.
  fn functional(
    root: &str,
    rows: &[UtilityRow],
    value: &str,
    negative: bool,
    modifier: Option<Modifier<'_>>,
  ) -> Option<Self> {
    let rows = || rows.iter().copied();
    let value = Value::parse(value)?;

    if let Value::Named(name) = value
      && let Some(utility) = rows().find_map(|row| {
        let raw = row.keyword_unsigned(name, negative)?;
        let mut variables: SmallVec<[String; 2]> = SmallVec::new();

        for kind in row.kinds().chain(None) {
          if let Some(Reading::Themed(variable)) = value.named(kind) {
            variables.push(variable);
          }
        }
        let css = signed(reads(&variables, &raw), negative);
        let mut utility = Self::from_row(row);

        utility
          .write_value(row, &css, &variables, modifier)
          .then_some(utility)
      })
    {
      return Some(utility);
    }

    if let Value::Arbitrary { data_type, css } = &value {
      let read = |row| Self::arbitrary(root, row, &value, negative, modifier);
      let has = |wanted: &str| rows().find(|row| row.kinds().any(|kind| kind == wanted));
      let row = match data_type {
        Some(data_type) => has(data_type),
        None if css.starts_with("var(") => None,
        // A position reads what a size does, so the last row that takes the value has it.
        None => rows().rev().find(|row| row.takes(&value)),
      };

      return match row.or_else(|| has("*")) {
        Some(row) => read(row),
        // Tailwind has no `justify-[start]`, but the property it sets takes the value.
        None if data_type.is_none() && !negative => {
          rows().filter(|row| row.property().is_some()).find_map(read)
        }
        None => None,
      };
    }

    let mut themed: SmallVec<[(UtilityRow, SmallVec<[String; 2]>); 2]> = SmallVec::new();

    for row in rows() {
      let mut variables: SmallVec<[String; 2]> = SmallVec::new();
      let sizes = row.kinds().any(|kind| kind == "s").then_some(LENGTH);

      for kind in row.kinds().chain(sizes) {
        match value.named(kind) {
          Some(Reading::Known(css)) => {
            // A length of that name in the document's theme goes before the one built in.
            let css = if kind == LENGTH {
              reads(&variables, &css)
            } else {
              css
            };
            if let Some(utility) = Self::finish_row(root, row, css, negative, modifier) {
              return Some(utility);
            }
          }
          Some(Reading::Themed(variable)) => variables.push(variable),
          None => {}
        }
      }

      if !variables.is_empty() {
        themed.push((row, variables));
      }
    }

    let mut utility = Self::from_row(themed.first()?.0);

    for (row, variables) in themed {
      utility.write_value(
        row,
        &signed(reads(&variables, ""), negative),
        &variables,
        modifier,
      );
      utility.needs.extend(variables);
    }
    (!utility.declarations.is_empty()).then_some(utility)
  }

  /// `row` with the CSS in brackets, or `None` when a property it sets does not take that.
  fn arbitrary(
    root: &str,
    row: UtilityRow,
    value: &Value<'_>,
    negative: bool,
    modifier: Option<Modifier<'_>>,
  ) -> Option<Self> {
    Self::finish_row(root, row, row.bracketed(value)?, negative, modifier)
  }

  fn finish_row(
    root: &str,
    row: UtilityRow,
    css: String,
    negative: bool,
    modifier: Option<Modifier<'_>>,
  ) -> Option<Self> {
    let css = signed(css, negative);
    let mut utility = Self::from_row(row);
    let is_written = match shadow_of(root, row) {
      Some(shadow) => utility.write_shadow(shadow, row, &css, modifier),
      None => utility.write_value(row, &css, &[], modifier),
    };

    (is_written && !utility.invalid).then_some(utility)
  }

  fn from_row(row: UtilityRow) -> Self {
    let mut utility = match row.sort {
      Some(sort) => Self::with_sort(sort),
      None => {
        let mut utility = Self::default();

        utility.sort_by(row.properties());
        utility
      }
    };

    utility.between_children = row.is_between_children();
    utility
  }

  fn with_sort(sort: &str) -> Self {
    let mut key = sort.split_ascii_whitespace();
    let count = key.next().and_then(|n| n.parse().ok()).unwrap_or_default();

    Self {
      count,
      properties: key.filter_map(|n| n.parse().ok()).collect(),
      ..Self::default()
    }
  }

  /// Sorts by the properties `names`, one for each declaration.
  fn sort_by<'n>(&mut self, names: impl IntoIterator<Item = &'n str>) {
    for name in names {
      self.count += 1;
      self.properties.extend(table::property_order(name));
    }
    sort_by_key(&mut self.properties, |&index| index);
    self.properties.dedup();
  }

  /// Writes `row` with `css` as its value, and says whether it takes `modifier`.
  fn write_value(
    &mut self,
    row: UtilityRow,
    css: &str,
    themed: &[String],
    modifier: Option<Modifier<'_>>,
  ) -> bool {
    let Some(modifier) = modifier else {
      self.write_with(row, css, themed);
      if let Some(variable) = themed
        .iter()
        .find(|variable| variable.starts_with("--text-"))
        && row.css.starts_with("font-size:")
      {
        for (property, state) in TEXT_COMPANIONS {
          let companion = format!("{variable}--{property}");

          self.declare(
            property,
            &format!("var({state}, var({companion}))"),
            slice::from_ref(&companion),
          );
        }
      }
      return true;
    };

    if !row.is_color() {
      return self.write_modified(row, css, themed, modifier);
    }
    let Some(alpha) = modifier.alpha() else {
      return false;
    };

    self.write_with(row, &mixed(css, &alpha), themed);
    true
  }

  /// Writes a font size with its line height, or a gradient with its interpolation, and says
  /// whether `row` is either.
  fn write_modified(
    &mut self,
    row: UtilityRow,
    css: &str,
    themed: &[String],
    modifier: Modifier<'_>,
  ) -> bool {
    if row.css.starts_with("container-type:") {
      let name = modifier.arbitrary().unwrap_or_else(|| modifier.0.into());
      self.write_with(row, css, themed);
      self.declare("container-name", &name, &[]);
      self.count += 1;
      return true;
    }
    if row.css.starts_with("font-size:") {
      let Some(line_height) = modifier.line_height() else {
        return false;
      };
      let size = row
        .declarations()
        .next()
        .map(|(_, size)| size)
        .unwrap_or_default();

      self.declare("font-size", &size.replace("{}", css), themed);
      match line_height {
        Reading::Known(css) => self.declare("line-height", &css, &[]),
        Reading::Themed(variable) => {
          let variables = [variable];

          self.declare("line-height", &reads(&variables, ""), &variables);
        }
      }
      return true;
    }

    if !row.css.starts_with("$gradient-position:") {
      return false;
    }
    let Some(interpolation) = modifier.interpolation() else {
      return false;
    };

    for (name, value) in row.declarations() {
      let value = value.replace("in oklab", &interpolation).replace("{}", css);

      self.declare(&name, &value, themed);
    }
    true
  }

  /// Writes the shadow `css`, or the one its theme variable holds, with colours `--tw-*-color`
  /// replaces, and says whether it takes `modifier`.
  fn write_shadow(
    &mut self,
    shadow: &str,
    row: UtilityRow,
    css: &str,
    modifier: Option<Modifier<'_>>,
  ) -> bool {
    let alpha = modifier.and_then(Modifier::alpha);

    if modifier.is_some() && alpha.is_none() {
      return false;
    }
    if let Some(alpha) = &alpha {
      self.declare(&format!("--tw-{shadow}-alpha"), alpha, &[]);
    }

    let variable = css
      .strip_prefix("var(")
      .and_then(|css| css.strip_suffix(')'));
    let theme = variable.and_then(theme_variable);
    let mut layers = recolored(shadow, theme.as_deref().unwrap_or(css), alpha.as_deref());

    if shadow == "drop-shadow" {
      // The row has the brackets around the whole.
      layers = vec![layers.join(") drop-shadow(")];
    }

    let mut value = layers.join(", ");

    if shadow == "inset-shadow" {
      // The row has the keyword the theme's have too.
      value = value.trim_start_matches("inset ").to_owned();
    }

    if let (Some(variable), Some(_)) = (variable, theme) {
      value = format!("var({variable}, {value})");
    }
    self.write_with(row, &value, &[]);
    true
  }

  fn write_with(&mut self, row: UtilityRow, value: &str, themed: &[String]) {
    for (name, css) in row.declarations() {
      if css == "{}" {
        self.declare(&name, value, themed);
      } else if css.contains("{}") {
        self.declare(&name, &css.replace("{}", value), themed);
      } else {
        self.declare(&name, &css, themed);
      }
    }
  }

  /// The declarations `css` gives `property`, noting when there are none.
  fn parse_property(&mut self, property: PropertyId, css: &str) -> ParsedDeclarations {
    let declarations = property.parse_text(css, ParseMode::Css).unwrap_or_default();

    self.invalid |= declarations.is_empty();
    declarations
  }

  /// Declares `name`, which holds only where the document defines one of `themed`, if any.
  fn declare(&mut self, name: &str, css: &str, themed: &[String]) {
    let property = PropertyId::from_kebab_case(name);

    if property == PropertyId::Ignored {
      return;
    }

    let mut variables = Vec::new();
    let css = with_defaults(css, &mut variables, 0);

    if property == PropertyId::Custom {
      // Another row may be the one the document defines, so an undefined value leaves no trace.
      let css = if !themed.is_empty() && css == reads(themed, "") {
        reads(themed, "revert-rule")
      } else {
        css.into_owned()
      };
      if table::registered_variable(name).is_some() {
        self.declarations.push_element_state(name);
      }
      let declaration = StyleDeclaration::CustomProperty(name.to_owned(), css);

      return self.declarations.push(declaration, false);
    }

    if !css.contains("var(") {
      let declarations = self.parse_property(property, &css);

      for declaration in declarations {
        self.declarations.push_raw(declaration, false);
      }
      return;
    }

    let default = with_theme(&css, &variables, themed, 0)
      .map(|css| self.parse_property(property, &css).into_vec());
    let deferred = DeferredDeclaration {
      property,
      specified_value: css.into_owned(),
    };

    if default.is_none() {
      variables.clear();
    }
    for name in themed {
      variables.push(name.as_str().into());
    }

    let declaration = if variables.is_empty() {
      StyleDeclaration::Deferred(deferred)
    } else {
      StyleDeclaration::VarRef(Arc::new(TwVarRef {
        variables: variables.into(),
        deferred,
        default,
      }))
    };

    self.declarations.push_raw(declaration, false);
  }
}

/// `css`, times -1 when `negative`.
fn signed(css: String, negative: bool) -> String {
  if negative { negated(&css) } else { css }
}

/// The first of `variables` that is defined, in the order Tailwind tries them, or `otherwise`.
fn reads(variables: &[String], otherwise: &str) -> String {
  let mut css = otherwise.to_owned();

  for variable in variables.iter().rev() {
    css = if css.is_empty() {
      format!("var({variable})")
    } else {
      format!("var({variable}, {css})")
    };
  }
  css
}

impl UtilityRow {
  /// The kinds of value it takes, in the order they are tried. Its keywords follow them.
  fn kinds(self) -> impl Iterator<Item = &'static str> + Clone {
    self
      .values
      .split(' ')
      .take_while(|kind| !kind.starts_with('='))
      .filter(|kind| *kind != "-")
  }

  /// The unsigned CSS its keyword `name` stands for, a length alone when `negative`.
  fn keyword_unsigned(self, name: &str, negative: bool) -> Option<String> {
    // Some utilities have dozens, so this compares them in place.
    let after = self.values.bytes().enumerate().find_map(|(at, byte)| {
      let end = at + 1 + name.len();

      (byte == b'='
        && self.values.as_bytes().get(at + 1..end) == Some(name.as_bytes())
        && matches!(self.values.as_bytes().get(end), None | Some(b' ' | b':')))
      .then_some(end)
    })?;
    let css = match self.values[after..].strip_prefix(':') {
      Some(css) => css.split(' ').next()?,
      None => &self.values[after - name.len()..after],
    };

    (!negative || css.starts_with(|first: char| first.is_ascii_digit()))
      .then(|| css.replace('_', " "))
  }

  /// The property of CSS itself that holds the value, if one does.
  fn property(self) -> Option<&'static str> {
    self
      .texts()
      .filter_map(|text| text.strip_suffix(":{}"))
      .find(|name| !name.starts_with('$'))
  }

  /// The CSS `value` has in brackets, a number with the unit the row gives one.
  fn bracketed(self, value: &Value<'_>) -> Option<String> {
    let Value::Arbitrary { css, .. } = value else {
      return None;
    };
    let unit = self
      .kinds()
      .find_map(|kind| kind.strip_prefix('#').filter(|unit| *unit != "%"));

    Some(
      unit
        .and_then(|unit| value.with_unit(unit))
        .unwrap_or_else(|| css.clone().into_owned()),
    )
  }

  /// Whether `value`, in brackets, is of the one type the row takes, which the property tells that
  /// holds it, or `color` or `width` for a variable of Tailwind's own.
  fn takes(self, value: &Value<'_>) -> bool {
    let is_typed = self
      .kinds()
      .any(|kind| kind.len() > 1 && !kind.starts_with(['-', '#']));
    let holder = self
      .property()
      .unwrap_or(if self.is_color() { "color" } else { "width" });
    let mut variables = Vec::new();

    is_typed
      && self.bracketed(value).is_some_and(|css| {
        let css = with_defaults(&css, &mut variables, 0);

        with_theme(&css, &variables, &[], 0).is_some_and(|css| {
          PropertyId::from_kebab_case(holder)
            .parse_text(&css, ParseMode::Css)
            .is_ok()
        })
      })
  }

  fn negates(self) -> bool {
    self.values.starts_with("- ")
  }

  fn is_color(self) -> bool {
    self.kinds().any(|kind| matches!(kind, "--color" | "color"))
  }

  fn is_between_children(self) -> bool {
    self.css.starts_with("> ")
  }

  /// The text of each declaration.
  fn texts(self) -> impl Iterator<Item = &'static str> {
    self.css.trim_start_matches("> ").split(';')
  }

  /// The property of each declaration, as the table writes it.
  fn properties(self) -> impl Iterator<Item = &'static str> {
    self
      .texts()
      .filter_map(|text| text.trim_start_matches('=').split(':').next())
  }

  /// The name and value of each declaration.
  fn declarations(self) -> impl Iterator<Item = (Cow<'static, str>, Cow<'static, str>)> {
    self.texts().filter_map(table::declaration)
  }
}

/// The one of [`SHADOWS`] that `row` of the utility `root` draws, and not colours.
fn shadow_of(root: &str, row: UtilityRow) -> Option<&str> {
  (SHADOWS.contains(&root) && !row.is_color()).then_some(root)
}

/// The layers of `css`, each with a colour that `shadow`'s variable replaces, as Tailwind's
/// [`replaceShadowColors`](https://github.com/tailwindlabs/tailwindcss/blob/main/packages/tailwindcss/src/utils/replace-shadow-colors.ts)
/// writes them.
fn recolored(shadow: &str, css: &str, alpha: Option<&str>) -> Vec<String> {
  segments(css, ',')
    .map(|layer| {
      let mut parts: Vec<&str> = segments(layer.trim(), ' ').collect();

      if parts.len() < 2 {
        return layer.to_owned();
      }

      let color = parts
        .iter()
        .position(|part| {
          let is_length = part.starts_with(|first: char| first.is_ascii_digit() || first == '-');

          !is_length && ColorInput::from_css_str(part).is_ok()
        })
        .or_else(|| parts.iter().position(|part| part.starts_with("var(")))
        .unwrap_or_else(|| {
          parts.push("currentcolor");
          parts.len() - 1
        });
      let written = alpha.map_or_else(
        || parts[color].to_owned(),
        |alpha| faded(parts[color], alpha),
      );
      let written = format!("var(--tw-{shadow}-color, {written})");

      parts[color] = &written;
      parts.join(" ")
    })
    .collect()
}

/// `css` split at each `separator` outside brackets and quotes.
fn segments(css: &str, separator: char) -> impl Iterator<Item = &str> {
  let mut rest = Some(css);

  iter::from_fn(move || {
    let text = rest?;
    let end = find_top_level(text, separator);

    rest = end.map(|end| &text[end + 1..]);
    Some(&text[..end.unwrap_or(text.len())])
  })
}

/// `color` at `alpha` of its opacity, as Tailwind's opacity modifier compiles.
fn mixed(color: &str, alpha: &str) -> String {
  format!("color-mix(in oklab, {color} {alpha}, transparent)")
}

/// A shadow's `color` with its opacity set to `alpha`.
fn faded(color: &str, alpha: &str) -> String {
  if color.starts_with("current") {
    mixed(color, alpha)
  } else {
    format!("oklab(from {color} l a b / {alpha})")
  }
}

/// `css` with the default theme's value as the fallback of each `var()` that reads one, whose names
/// go to `variables`, and Tailwind's own functions written out. Past [`MAX_DEPTH`] functions inside
/// each other it stays as it is.
fn with_defaults<'c>(css: &'c str, variables: &mut Vec<Box<str>>, depth: usize) -> Cow<'c, str> {
  let mut out = String::new();
  let mut rest = css;

  while depth < MAX_DEPTH
    && let Some((at, function)) = find_function(rest)
    && let inside = &rest[at + function.len()..]
    && let Some(end) = find_top_level(inside, ')')
  {
    let arguments = with_defaults(inside[..end].trim(), variables, depth + 1);

    out.push_str(&rest[..at]);
    rest = &inside[end + 1..];
    match function {
      SPACING => {
        let step = with_defaults("var(--spacing)", variables, depth + 1);

        out.extend(["calc(", &*step, " * ", &*arguments, ")"]);
      }
      ALPHA => {
        let (color, alpha) = match find_top_level(&arguments, '/') {
          Some(slash) => (arguments[..slash].trim(), arguments[slash + 1..].trim()),
          None => (&*arguments, "100%"),
        };

        out.push_str(&mixed(color, alpha));
      }
      _ => {
        let has_fallback = arguments.contains(',');
        let name = arguments.split(',').next().unwrap_or_default().trim();
        let theme = theme_variable(name);

        if theme.is_some() {
          variables.push(name.into());
        }
        out.extend([VAR, &*arguments]);

        let default = (!has_fallback)
          .then(|| theme.or_else(|| table::registered_variable(name)))
          .flatten()
          .filter(|default| !default.is_empty());

        if let Some(default) = default {
          out.extend([",", &*with_defaults(&default, variables, depth + 1)]);
        }
        out.push(')');
      }
    }
  }

  if out.is_empty() {
    css.into()
  } else {
    (out + rest).into()
  }
}

/// Tailwind's `--spacing()` and `--alpha()`, and `var()`.
const SPACING: &str = "--spacing(";
const ALPHA: &str = "--alpha(";
const VAR: &str = "var(";
/// How many functions [`with_defaults`] follows inside each other.
const MAX_DEPTH: usize = 32;

/// Where the first function `with_defaults` writes out stands in `css`.
fn find_function(css: &str) -> Option<(usize, &'static str)> {
  if !css.as_bytes().contains(&b'(') {
    return None;
  }

  unquoted(css)
    .filter(|&(_, byte, _)| byte == b'(')
    .find_map(|(at, ..)| {
      let before = &css[..=at];
      let function = [VAR, SPACING, ALPHA]
        .into_iter()
        .find(|function| before.ends_with(function))?;

      Some((before.len() - function.len(), function))
    })
}

/// What [`with_defaults`] wrote with the fallback in place of each `var()`, or `None` when one reads
/// none of `variables`, those of the theme.
fn with_theme(css: &str, variables: &[Box<str>], themed: &[String], depth: usize) -> Option<String> {
  if !css.contains("var(") {
    return Some(css.to_owned());
  }
  if depth == MAX_DEPTH || css.bytes().any(|byte| matches!(byte, b'"' | b'\'' | b'\\')) {
    return None;
  }

  let mut out = String::with_capacity(css.len());
  let mut rest = css;

  while let Some(at) = rest.find("var(") {
    let (before, inside) = (&rest[..at], &rest[at + 4..]);
    let end = find_top_level(inside, ')')?;
    let (name, default) = inside[..end].split_once(',')?;

    if !variables.iter().any(|variable| **variable == *name)
      && !themed.iter().any(|variable| variable == name)
    {
      return None;
    }
    out.push_str(before);
    out.push_str(&with_theme(default, variables, themed, depth + 1)?);
    rest = &inside[end + 1..];
  }
  Some(out + rest)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_long_chain_of_functions_expands_without_recursing() {
    for (open, close) in [
      ("var(--a,", ")"),
      ("--spacing(", ")"),
      ("--alpha(", "/50%)"),
    ] {
      let css = format!("{}1{}", open.repeat(100_000), close.repeat(100_000));

      assert!(with_defaults(&css, &mut Vec::new(), 0).len() >= css.len());
    }
  }

  #[test]
  fn tailwinds_functions_are_written_out() {
    for (css, expected) in [
      ("--spacing(4)", "calc(var(--spacing,0.25rem) * 4)"),
      (
        "--alpha(red / 50%)",
        "color-mix(in oklab, red 50%, transparent)",
      ),
      ("--alpha(red)", "color-mix(in oklab, red 100%, transparent)"),
      (
        "calc(--spacing(2) + var(--a, 1px))",
        "calc(calc(var(--spacing,0.25rem) * 2) + var(--a, 1px))",
      ),
      ("\"--spacing(4)\"", "\"--spacing(4)\""),
    ] {
      assert_eq!(with_defaults(css, &mut Vec::new(), 0), expected);
    }
  }
}
