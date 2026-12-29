//! What a utility writes: the row of Tailwind's table its name finds, with the class's value and
//! modifier put in.

use std::{borrow::Cow, slice, sync::Arc};

use smallvec::SmallVec;

use super::{
  decode_arbitrary_value, is_ident,
  table::{self, UtilityRow, theme_variable},
  value::{
    LENGTH, Reading, Value, find_top_level, function, is_color_function, is_math, negated, segments,
  },
};
use crate::sort_key::sort_by_key;
use crate::style::{
  Color, DeferredDeclaration, FromCssStr, ParseMode, ParsedDeclarations, PropertyId,
  StyleDeclaration, StyleDeclarationBlock, TwVarRef,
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

    Some(match css.parse::<f64>() {
      Ok(alpha) => format!("{}%", alpha * 100.0),
      Err(_) => css.into_owned(),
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
    if let Some(row) = table::utility(token).find(|row| row.values.is_empty()) {
      return Self::literal(token, row, modifier);
    }

    let (token, negative) = match token.strip_prefix('-') {
      Some(token) => (token, true),
      None => (token, false),
    };
    let bracket = token
      .ends_with([']', ')'])
      .then(|| token.find("-[").or_else(|| token.find("-(")))
      .flatten();

    if let Some(dash) = bracket {
      return Self::functional(&token[..dash], &token[dash + 1..], negative, modifier);
    }

    // One the default theme has a value for goes before one only the document's theme could.
    let mut themed = None;

    for (dash, _) in token.rmatch_indices('-') {
      let utility = Self::functional(&token[..dash], &token[dash + 1..], negative, modifier);

      match utility {
        Some(utility) if utility.needs.is_empty() => return Some(utility),
        Some(utility) => {
          themed.get_or_insert(utility);
        }
        None => {}
      }
    }
    themed
  }

  /// A utility whose whole name has a row.
  fn literal(token: &str, row: UtilityRow, modifier: Option<Modifier<'_>>) -> Option<Self> {
    let mut utility = Self::from_row(row);
    let shadow = Shadow::of(token);

    if let Some(modifier) = modifier {
      if let Some(shadow) = &shadow {
        let alpha = modifier.alpha()?;

        utility.declare(&format!("--tw-{}-alpha", shadow.root), &alpha, &[]);

        for (name, css) in row.declarations() {
          utility.declare(&name, &shadow.with_alpha(&css, &alpha), &[]);
        }
        return Some(utility);
      }
      return utility
        .write_modified(row, "", &[], modifier)
        .then_some(utility);
    }

    for (name, css) in row.declarations() {
      match shadow
        .as_ref()
        .and_then(|shadow| shadow.themed(token, &name, &css))
      {
        Some(css) => utility.declare(&name, &css, &[]),
        None => utility.declare(&name, &css, &[]),
      }
    }
    Some(utility)
  }

  /// The utility `root` with `value`.
  fn functional(
    root: &str,
    value: &str,
    negative: bool,
    modifier: Option<Modifier<'_>>,
  ) -> Option<Self> {
    let rows: SmallVec<[UtilityRow; 4]> = table::utility(root)
      .filter(|row| !row.values.is_empty())
      .filter(|row| !negative || row.negates())
      .collect();
    let rows = || rows.iter().copied();
    let value = Value::parse(value)?;

    if let Value::Named(name) = value
      && let Some(utility) = rows().find_map(|row| {
        let css = row.keyword(name, negative)?;
        let mut utility = Self::from_row(row);

        utility
          .write_value(row, &css, &[], modifier)
          .then_some(utility)
      })
    {
      return Some(utility);
    }

    if let Value::Arbitrary { data_type, .. } = &value {
      let kinds: SmallVec<[&str; 16]> = rows().flat_map(UtilityRow::kinds).collect();
      let kind = value.arbitrary_kind(&kinds);
      let row = rows().find(|row| row.kinds().any(|other| Some(other) == kind));

      return match row {
        Some(row) => Self::arbitrary(root, row, &value, negative, modifier),
        // Tailwind has no `justify-[start]`, but the property it sets takes the value.
        None if data_type.is_none() && !negative => rows()
          .filter(|row| row.sets_value())
          .find_map(|row| Self::arbitrary(root, row, &value, negative, modifier)),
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
            let css = signed(css, negative);
            let mut utility = Self::from_row(row);

            if utility.write_value(row, &css, &[], modifier) && !utility.invalid {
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
    let Value::Arbitrary { css, .. } = value else {
      return None;
    };
    let css = row
      .kinds()
      .find_map(|kind| value.with_unit(kind.strip_prefix('#').filter(|unit| *unit != "%")?))
      .unwrap_or_else(|| css.clone().into_owned());
    let css = signed(css, negative);
    let mut utility = Self::from_row(row);

    if SHADOWS.contains(&root) && !row.is_color() {
      utility.write_shadow(Shadow { root }, row, &css, modifier)?;
      return Some(utility);
    }

    (utility.write_value(row, &css, &[], modifier) && !utility.invalid).then_some(utility)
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

  /// Writes a shadow whose colours `--tw-*-color` replaces.
  fn write_shadow(
    &mut self,
    shadow: Shadow<'_>,
    row: UtilityRow,
    css: &str,
    modifier: Option<Modifier<'_>>,
  ) -> Option<()> {
    let alpha = match modifier {
      Some(modifier) => Some(modifier.alpha()?),
      None => None,
    };

    if let Some(alpha) = &alpha {
      self.declare(&format!("--tw-{}-alpha", shadow.root), alpha, &[]);
    }

    let separator = if shadow.root == "drop-shadow" {
      ") drop-shadow("
    } else {
      ", "
    };
    let layers: Vec<String> = segments(css, ',')
      .map(|layer| shadow.recolored(layer.trim(), alpha.as_deref()))
      .collect();

    self.write_with(row, &layers.join(separator), &[]);
    Some(())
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

    let css = with_defaults(css);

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
        self.declarations.push(declaration, false);
      }
      return;
    }

    let mut variables: Vec<Box<str>> = themed.iter().map(|name| name.as_str().into()).collect();
    let default =
      with_theme(&css, &mut variables).map(|css| self.parse_property(property, &css).into_vec());
    let deferred = DeferredDeclaration {
      property,
      specified_value: css.into_owned(),
    };
    let declaration = if themed.is_empty() && default.is_none() {
      StyleDeclaration::Deferred(deferred)
    } else {
      StyleDeclaration::VarRef(Arc::new(TwVarRef {
        variables: variables.into(),
        deferred,
        default,
      }))
    };

    self.declarations.push(declaration, false);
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

  /// The CSS its keyword `name` stands for, a length alone when `negative`.
  fn keyword(self, name: &str, negative: bool) -> Option<String> {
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
      .then(|| signed(css.replace('_', " "), negative))
  }

  /// Whether a property of CSS itself holds the value, so that parsing it tells whether it is one.
  fn sets_value(self) -> bool {
    self
      .texts()
      .any(|text| !text.starts_with(['$', '=']) && text.ends_with(":{}"))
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

/// One of [`SHADOWS`].
struct Shadow<'c> {
  root: &'c str,
}

impl<'c> Shadow<'c> {
  /// The shadow the utility `token` draws.
  fn of(token: &'c str) -> Option<Self> {
    SHADOWS
      .into_iter()
      .find(|root| {
        token
          .strip_prefix(root)
          .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
      })
      .map(|root| Self { root })
  }

  /// The declaration `name` of the theme's shadow `token`, its shape read from the variable of
  /// that name where the document defines it.
  fn themed(&self, token: &str, name: &str, css: &str) -> Option<String> {
    let variable = format!("--{token}");

    theme_variable(&variable)?;

    let (open, close) = match (self.root, name) {
      ("shadow", "--tw-shadow")
      | ("inset-shadow", "--tw-inset-shadow")
      | ("text-shadow", "text-shadow") => ("", ""),
      ("drop-shadow", "--tw-drop-shadow-size") => ("drop-shadow(", ")"),
      _ => return None,
    };
    let shape = css.strip_prefix(open)?.strip_suffix(close)?;

    Some(format!("{open}var({variable}, {shape}){close}"))
  }

  /// `css` with `alpha` in each colour that `--tw-*-color` replaces.
  fn with_alpha(&self, css: &str, alpha: &str) -> String {
    let start = format!("var(--tw-{}-color, ", self.root);
    let mut out = String::with_capacity(css.len());
    let mut rest = css;

    while let Some(at) = rest.find(&start) {
      let (before, color) = rest.split_at(at + start.len());
      let end = find_top_level(color, ')').unwrap_or(color.len());

      out.push_str(before);
      out.push_str(&faded(&color[..end], alpha));
      rest = &color[end..];
    }
    out + rest
  }

  /// One layer with its colour replaceable, as Tailwind's [`replaceShadowColors`](https://github.com/tailwindlabs/tailwindcss/blob/main/packages/tailwindcss/src/utils/replace-shadow-colors.ts)
  /// writes it.
  fn recolored(&self, layer: &str, alpha: Option<&str>) -> String {
    let parts: Vec<&str> = segments(layer, ' ')
      .filter(|part| !part.is_empty())
      .collect();
    let is_keyword =
      |part: &str| matches!(part, "inset" | "inherit" | "initial" | "revert" | "unset");
    let is_length = |part: &str| {
      let digits = part.strip_prefix('-').unwrap_or(part);

      digits.starts_with(|character: char| character.is_ascii_digit() || character == '.')
        || is_math(part)
        || function(part) == Some("--spacing")
    };
    let is_color = |part: &str| {
      part.starts_with('#')
        || is_color_function(part)
        || (is_ident(part) && Color::from_css_str(part).is_ok())
    };
    let replacement = |color: &str| {
      let color = alpha.map_or_else(|| color.to_owned(), |alpha| faded(color, alpha));

      format!("var(--tw-{}-color, {color})", self.root)
    };
    let known = parts.iter().position(|part| is_color(part));
    let unknown: SmallVec<[usize; 2]> = (0..parts.len())
      .filter(|&index| !is_keyword(parts[index]) && !is_length(parts[index]))
      .collect();
    let lengths = parts.iter().filter(|part| is_length(part)).count();
    let color = match (known, unknown.as_slice()) {
      (Some(index), _) => index,
      _ if lengths < 2 => return layer.to_owned(),
      (None, []) => return format!("{layer} {}", replacement("currentcolor")),
      (None, [index]) => *index,
      _ => return layer.to_owned(),
    };
    let mut out = String::with_capacity(layer.len() + 32);

    for (index, part) in parts.iter().enumerate() {
      if index > 0 {
        out.push(' ');
      }
      if index == color {
        out.push_str(&replacement(part));
      } else {
        out.push_str(part);
      }
    }
    out
  }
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

/// `css` with the default theme's value as the fallback of each `var()` that reads one,
/// and Tailwind's own functions written out.
fn with_defaults(css: &str) -> Cow<'_, str> {
  const VAR: &str = "var(";
  const SPACING: &str = "--spacing(";
  const ALPHA: &str = "--alpha(";

  if !css.contains("var(--") && !css.contains(SPACING) && !css.contains(ALPHA) {
    return Cow::Borrowed(css);
  }

  let mut out = String::with_capacity(css.len() + 32);
  // What closes each open bracket, an `--alpha()` with its opacity still to come among them.
  let mut open: Vec<Closing> = Vec::new();
  let mut quote = None;
  let mut rest = css;

  loop {
    let plain = rest
      .bytes()
      .position(|byte| {
        matches!(
          byte,
          b'v' | b'-' | b'/' | b'\\' | b'"' | b'\'' | b'(' | b')' | b'[' | b']' | b'{' | b'}'
        )
      })
      .unwrap_or(rest.len());

    out.push_str(&rest[..plain]);
    rest = &rest[plain..];

    let Some(character) = rest.chars().next() else {
      break;
    };

    if quote.is_none() {
      if let Some(inside) = rest.strip_prefix(VAR)
        && inside.starts_with("--")
      {
        let end = inside.find([',', ')', ' ']).unwrap_or(inside.len());
        let variable = &inside[..end];

        rest = inside[end..].trim_start();
        out.push_str(VAR);
        out.push_str(variable);
        open.push(Closing::Bracket);
        if let Some(default) = theme_variable(variable) {
          if !rest.starts_with(',') {
            out.push(',');
            // The theme's own values, which nest once at the most.
            out.push_str(&with_defaults(&default));
          }
        } else if !rest.starts_with(',')
          && let Some(initial) = table::registered_variable(variable)
          && !initial.is_empty()
        {
          out.push(',');
          out.push_str(&initial);
        }
        continue;
      }
      if let Some(inside) = rest.strip_prefix(SPACING) {
        out.push_str("calc(");
        out.push_str(&with_defaults("var(--spacing)"));
        out.push_str(" * ");
        open.push(Closing::Bracket);
        rest = inside;
        continue;
      }
      if let Some(inside) = rest.strip_prefix(ALPHA) {
        out.push_str("color-mix(in oklab, ");
        open.push(Closing::Alpha);
        rest = inside.trim_start();
        continue;
      }
    }
    rest = &rest[character.len_utf8()..];

    match (quote, character) {
      (_, '\\') => {
        let escaped = rest.chars().next();

        out.push(character);
        out.extend(escaped);
        rest = &rest[escaped.map_or(0, char::len_utf8)..];
        continue;
      }
      (Some(closing), _) if character == closing => quote = None,
      (Some(_), _) => {}
      (None, '"' | '\'') => quote = Some(character),
      (None, '(' | '[' | '{') => open.push(Closing::Bracket),
      (None, ')' | ']' | '}') => match open.pop() {
        Some(Closing::Alpha) => out.push_str(" 100%, transparent"),
        Some(Closing::Mix) => out.push_str(", transparent"),
        Some(Closing::Bracket) | None => {}
      },
      (None, '/') if open.last() == Some(&Closing::Alpha) => {
        out.truncate(out.trim_end().len());
        out.push(' ');
        rest = rest.trim_start();
        open.pop();
        open.push(Closing::Mix);
        continue;
      }
      (None, _) => {}
    }
    out.push(character);
  }
  Cow::Owned(out)
}

/// What [`with_defaults`] wrote with the fallback in place of each `var()`, whose names go to
/// `variables`, or `None` when one is no theme variable.
fn with_theme(css: &str, variables: &mut Vec<Box<str>>) -> Option<String> {
  if css.bytes().any(|byte| matches!(byte, b'"' | b'\'' | b'\\')) {
    return None;
  }

  let mut out = String::with_capacity(css.len());
  let mut rest = css;

  while let Some(at) = rest.find("var(") {
    let (before, inside) = (&rest[..at], &rest[at + 4..]);
    let end = find_top_level(inside, ')')?;
    let (name, default) = inside[..end].split_once(',')?;

    if !variables.iter().any(|variable| **variable == *name) {
      theme_variable(name)?;
      variables.push(name.into());
    }
    out.push_str(before);
    out.push_str(&with_theme(default, variables)?);
    rest = &inside[end + 1..];
  }
  Some(out + rest)
}

/// What the bracket that closes a function writes ahead of itself.
#[derive(PartialEq)]
enum Closing {
  Bracket,
  /// An `--alpha()` that has not named its opacity.
  Alpha,
  /// An `--alpha()` that has.
  Mix,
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

      assert!(with_defaults(&css).len() >= css.len());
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
      assert_eq!(with_defaults(css), expected);
    }
  }
}
