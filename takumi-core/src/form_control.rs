use std::borrow::Cow;

use crate::layout::node::{HtmlTag, Node, NodeKind, html_integer::parse_non_negative_integer};

/// The state of an `<input>` element's `type` attribute.
/// <https://html.spec.whatwg.org/multipage/input.html#attr-input-type>
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputType {
  /// `type="hidden"`.
  Hidden,
  /// `type="text"`.
  Text,
  /// `type="search"`.
  Search,
  /// `type="tel"`.
  Tel,
  /// `type="url"`.
  Url,
  /// `type="email"`.
  Email,
  /// `type="password"`.
  Password,
  /// `type="date"`.
  Date,
  /// `type="month"`.
  Month,
  /// `type="week"`.
  Week,
  /// `type="time"`.
  Time,
  /// `type="datetime-local"`.
  DateTimeLocal,
  /// `type="number"`.
  Number,
  /// `type="range"`.
  Range,
  /// `type="color"`.
  Color,
  /// `type="checkbox"`.
  Checkbox,
  /// `type="radio"`.
  Radio,
  /// `type="file"`.
  File,
  /// `type="submit"`.
  Submit,
  /// `type="image"`.
  Image,
  /// `type="reset"`.
  Reset,
  /// `type="button"`.
  Button,
}

impl InputType {
  /// The type of `node` when it is an `<input>`.
  pub(crate) fn of(node: &Node) -> Option<Self> {
    node
      .is_element(HtmlTag::Input)
      .then(|| Self::parse(node.attribute("type")))
  }

  /// The state the `type` attribute `keyword` selects. A missing, invalid, or unknown keyword
  /// selects the Text state.
  pub fn parse(keyword: Option<&str>) -> Self {
    const KEYWORDS: [(&str, InputType); 22] = [
      ("hidden", InputType::Hidden),
      ("text", InputType::Text),
      ("search", InputType::Search),
      ("tel", InputType::Tel),
      ("url", InputType::Url),
      ("email", InputType::Email),
      ("password", InputType::Password),
      ("date", InputType::Date),
      ("month", InputType::Month),
      ("week", InputType::Week),
      ("time", InputType::Time),
      ("datetime-local", InputType::DateTimeLocal),
      ("number", InputType::Number),
      ("range", InputType::Range),
      ("color", InputType::Color),
      ("checkbox", InputType::Checkbox),
      ("radio", InputType::Radio),
      ("file", InputType::File),
      ("submit", InputType::Submit),
      ("image", InputType::Image),
      ("reset", InputType::Reset),
      ("button", InputType::Button),
    ];

    keyword
      .and_then(|keyword| {
        KEYWORDS
          .iter()
          .find(|(name, _)| name.eq_ignore_ascii_case(keyword))
      })
      .map_or(Self::Text, |&(_, input_type)| input_type)
  }

  /// Blink's `TextFieldInputType`: a type edited in a single-line inner editor.
  pub fn is_text_field(self) -> bool {
    matches!(
      self,
      Self::Text
        | Self::Search
        | Self::Tel
        | Self::Url
        | Self::Email
        | Self::Password
        | Self::Number
    )
  }

  /// Whether the `placeholder` attribute applies, which is a text field's.
  fn supports_placeholder(self) -> bool {
    self.is_text_field()
  }

  /// Whether the `readonly` attribute applies.
  fn applies_readonly(self) -> bool {
    self.is_text_field()
      || matches!(
        self,
        Self::Date | Self::Month | Self::Week | Self::Time | Self::DateTimeLocal
      )
  }

  /// Whether the `required` attribute applies.
  fn applies_required(self) -> bool {
    self.applies_readonly() || matches!(self, Self::Checkbox | Self::Radio | Self::File)
  }

  /// The value sanitization algorithm of a text field's type, which leaves other types' values
  /// as they are.
  pub(crate) fn sanitize_value(self, value: &str) -> Cow<'_, str> {
    match self {
      Self::Number => {
        if value.is_empty() || is_valid_number(value) {
          Cow::Borrowed(value)
        } else {
          Cow::Borrowed("")
        }
      }
      Self::Url => strip_line_breaks(trim_html_spaces(value)),
      Self::Email => {
        let value = strip_line_breaks(value);

        Cow::Owned(trim_html_spaces(&value).to_owned())
      }
      Self::Text | Self::Search | Self::Tel | Self::Password => strip_line_breaks(value),
      _ => Cow::Borrowed(value),
    }
  }
}

/// A control Blink's theme paints, and the state it shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Control {
  pub(crate) part: ControlPart,
  pub(crate) disabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ControlPart {
  Checkbox {
    checked: bool,
  },
  Radio {
    checked: bool,
  },
  /// The share of the bar its value fills, none when it has no `value` and so is indeterminate.
  Progress {
    position: Option<f32>,
  },
  /// The share of the gauge its value fills.
  Meter {
    ratio: f32,
    region: GaugeRegion,
  },
}

/// How good a `<meter>`'s value is, by where it lies from its `optimum`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GaugeRegion {
  Optimum,
  Suboptimum,
  EvenLessGood,
}

impl Control {
  /// The control `node` is, none for any other element.
  pub(crate) fn of(node: &Node, disabled: bool) -> Option<Self> {
    let checked = has_attribute(node, "checked");
    let part = match node.html_tag()? {
      HtmlTag::Input => match InputType::of(node)? {
        InputType::Checkbox => ControlPart::Checkbox { checked },
        InputType::Radio => ControlPart::Radio { checked },
        _ => return None,
      },
      HtmlTag::Progress => ControlPart::Progress {
        position: progress_position(node),
      },
      HtmlTag::Meter => meter_gauge(node),
      _ => return None,
    };

    Some(Self { part, disabled })
  }

  pub(crate) fn is_checkable(self) -> bool {
    matches!(
      self.part,
      ControlPart::Checkbox { .. } | ControlPart::Radio { .. }
    )
  }
}

/// Blink's `ParseHTMLFloatingPointNumber`: the number the attribute `name` of `node` starts with.
fn number_attribute(node: &Node, name: &str) -> Option<f64> {
  let value = node
    .attribute(name)?
    .trim_start_matches(['\t', '\n', '\u{c}', '\r', ' ']);
  let bytes = value.as_bytes();
  let digits = |from: usize| {
    from
      + bytes[from..]
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count()
  };
  let sign = |at: usize| usize::from(matches!(bytes.get(at), Some(b'+' | b'-')));
  let mut end = digits(sign(0));

  if bytes.get(end) == Some(&b'.') {
    end = digits(end + 1);
  }
  if matches!(bytes.get(end), Some(b'e' | b'E')) {
    let exponent = end + 1 + sign(end + 1);

    if digits(exponent) > exponent {
      end = digits(exponent);
    }
  }

  value[..end]
    .parse()
    .ok()
    .filter(|number: &f64| number.is_finite())
}

/// Blink's `HTMLProgressElement::position`.
fn progress_position(node: &Node) -> Option<f32> {
  node.attribute("value")?;

  let max = number_attribute(node, "max")
    .filter(|&max| max > 0.0)
    .unwrap_or(1.0);
  let value = number_attribute(node, "value").unwrap_or(0.0);

  Some((value.clamp(0.0, max) / max) as f32)
}

/// Blink's `HTMLMeterElement::ValueRatio` and `GetGaugeRegion`.
fn meter_gauge(node: &Node) -> ControlPart {
  let number = |name| number_attribute(node, name);
  let min = number("min").unwrap_or(0.0);
  let max = number("max").unwrap_or(min.max(1.0)).max(min);
  let value = number("value").unwrap_or(0.0).clamp(min, max);
  let low = number("low").unwrap_or(min).clamp(min, max);
  let high = number("high").unwrap_or(max).clamp(low, max);
  let optimum = number("optimum")
    .unwrap_or((max + min) / 2.0)
    .clamp(min, max);
  let region = if optimum < low {
    match value {
      value if value <= low => GaugeRegion::Optimum,
      value if value <= high => GaugeRegion::Suboptimum,
      _ => GaugeRegion::EvenLessGood,
    }
  } else if high < optimum {
    match value {
      value if high <= value => GaugeRegion::Optimum,
      value if low <= value => GaugeRegion::Suboptimum,
      _ => GaugeRegion::EvenLessGood,
    }
  } else if (low..=high).contains(&value) {
    GaugeRegion::Optimum
  } else {
    GaugeRegion::Suboptimum
  };
  let range = max - min;
  let ratio = if range > 0.0 && range.is_finite() {
    ((value - min) / range) as f32
  } else {
    0.0
  };

  ControlPart::Meter { ratio, region }
}

/// Whether `node` has the boolean attribute `name`.
pub(crate) fn has_attribute(node: &Node, name: &str) -> bool {
  node.attribute(name).is_some()
}

/// A single-selection `<select>`'s display size: its `size` when a positive integer, else 1.
/// <https://html.spec.whatwg.org/multipage/form-elements.html#concept-select-size>
pub(crate) fn select_display_size(select: &Node) -> u32 {
  select
    .attribute("size")
    .and_then(parse_non_negative_integer)
    .filter(|&size| size > 0)
    .unwrap_or(1)
}

/// Whether `node` is a `<select>` that HTML renders as a drop-down box: without `multiple`, showing
/// a single row. <https://html.spec.whatwg.org/multipage/rendering.html#the-select-element-2>
pub(crate) fn is_drop_down_select(node: &Node) -> bool {
  node.is_element(HtmlTag::Select)
    && !has_attribute(node, "multiple")
    && select_display_size(node) == 1
}

/// The option a single-selection `<select>` of `display_size` shows selected among `options`, in
/// tree order: the last one `selected` marks, or its first enabled option when none is marked and
/// it shows a single row.
/// <https://html.spec.whatwg.org/multipage/form-elements.html#selectedness-setting-algorithm>
pub(crate) fn selected_option<T: Copy>(
  options: &[T],
  display_size: u32,
  selected: impl Fn(T) -> bool,
  disabled: impl Fn(T) -> bool,
) -> Option<T> {
  options
    .iter()
    .rev()
    .copied()
    .find(|&option| selected(option))
    .or_else(|| {
      options
        .iter()
        .copied()
        .find(|&option| display_size == 1 && !disabled(option))
    })
}

/// Whether `node` is a listed form-associated element the `disabled` attribute applies to.
/// <https://html.spec.whatwg.org/multipage/forms.html#concept-fe-disabled>
pub(crate) fn is_disableable_form_control(node: &Node) -> bool {
  matches!(
    node.html_tag(),
    Some(HtmlTag::Button | HtmlTag::Input | HtmlTag::Select | HtmlTag::Textarea)
  )
}

/// Whether `node` matches `:read-write` on its own, ignoring the editing hosts above it: a
/// mutable `<input>` the `readonly` attribute applies to, or a mutable `<textarea>`.
/// <https://html.spec.whatwg.org/multipage/semantics-other.html#selector-read-write>
pub(crate) fn is_mutable_text_control(node: &Node, is_disabled: bool) -> bool {
  let applies = match InputType::of(node) {
    Some(input_type) => input_type.applies_readonly(),
    None => node.is_element(HtmlTag::Textarea),
  };

  applies && !is_disabled && !has_attribute(node, "readonly")
}

/// Whether `node` is a form control the `required` attribute applies to, and its value.
pub(crate) fn required_state(node: &Node) -> Option<bool> {
  let applies = match InputType::of(node) {
    Some(input_type) => input_type.applies_required(),
    None => node.is_element(HtmlTag::Select) || node.is_element(HtmlTag::Textarea),
  };

  applies.then(|| has_attribute(node, "required"))
}

/// Whether `node` is an `<input>` or `<textarea>` presenting its placeholder: it has a
/// `placeholder` attribute and an empty value.
/// <https://html.spec.whatwg.org/multipage/semantics-other.html#selector-placeholder-shown>
pub(crate) fn is_placeholder_shown(node: &Node) -> bool {
  if !has_attribute(node, "placeholder") {
    return false;
  }

  match InputType::of(node) {
    Some(input_type) => {
      input_type.supports_placeholder()
        && input_type
          .sanitize_value(node.attribute("value").unwrap_or_default())
          .is_empty()
    }
    None => node.is_element(HtmlTag::Textarea) && !has_text(node),
  }
}

/// Whether `node` or a descendant holds any text.
fn has_text(node: &Node) -> bool {
  let mut stack = vec![node];

  while let Some(node) = stack.pop() {
    match &node.kind {
      NodeKind::Text(data) if !data.text.is_empty() => return true,
      NodeKind::Container { children } => stack.extend(children),
      _ => {}
    }
  }

  false
}

/// The text of `node` and its descendants, in tree order.
pub(crate) fn text_content(node: &Node) -> String {
  let mut text = String::new();
  let mut stack = vec![node];

  while let Some(node) = stack.pop() {
    match &node.kind {
      NodeKind::Text(data) => text.push_str(&data.text),
      NodeKind::Container { children } => stack.extend(children.iter().rev()),
      NodeKind::Image(_) => {}
    }
  }

  text
}

/// Blink's `ParseToDoubleForNumberType`: a valid floating-point number that is finite.
/// <https://html.spec.whatwg.org/multipage/common-microsyntaxes.html#valid-floating-point-number>
fn is_valid_number(value: &str) -> bool {
  value.starts_with(|first: char| first == '-' || first == '.' || first.is_ascii_digit())
    && !value.ends_with('.')
    && value.parse::<f64>().is_ok_and(f64::is_finite)
}

fn strip_line_breaks(value: &str) -> Cow<'_, str> {
  if value.contains(['\r', '\n']) {
    Cow::Owned(value.replace(['\r', '\n'], ""))
  } else {
    Cow::Borrowed(value)
  }
}

fn trim_html_spaces(value: &str) -> &str {
  value.trim_matches(['\t', '\n', '\u{c}', '\r', ' '])
}

#[cfg(test)]
mod tests {
  use std::time::{Duration, Instant};

  use super::*;
  use crate::{Cache, matching::match_stylesheets_view, style::StyleSheet, viewport::Viewport};

  fn element(tag: &str, id: &str, attributes: &[(&str, &str)], children: Vec<Node>) -> Node {
    with_metadata(Node::container(children), tag, id, attributes)
  }

  fn text_element(tag: &str, id: &str, attributes: &[(&str, &str)], text: &str) -> Node {
    with_metadata(Node::text(text), tag, id, attributes)
  }

  fn with_metadata(node: Node, tag: &str, id: &str, attributes: &[(&str, &str)]) -> Node {
    node.with_tag_name(tag).with_id(id).with_attributes(
      attributes
        .iter()
        .map(|&(name, value)| (name.into(), value.into()))
        .collect(),
    )
  }

  /// The ids of the elements under `root` that `selector` matches, in tree order.
  fn matching_ids(root: &Node, selector: &str) -> Vec<String> {
    fn tree_order(root: &Node) -> Vec<&Node> {
      let mut nodes = Vec::new();
      let mut stack = vec![root];

      while let Some(node) = stack.pop() {
        nodes.push(node);
        stack.extend(node.children().unwrap_or_default().iter().rev());
      }

      nodes
    }

    let stylesheet = StyleSheet::parse(&format!("{selector} {{ width: 1px }}")).unwrap();
    let matched = match_stylesheets_view(
      root,
      &[&stylesheet],
      Viewport::default(),
      Cache::default().tailwind(),
    );
    tree_order(root)
      .iter()
      .zip(&matched)
      .filter(|(_, matched)| !matched.element().normal().is_empty())
      .filter_map(|(node, _)| node.id().map(str::to_owned))
      .collect()
  }

  fn part(tag: &str, attributes: &[(&str, &str)]) -> ControlPart {
    Control::of(&element(tag, "", attributes, vec![]), false)
      .unwrap()
      .part
  }

  #[test]
  fn progress_clamps_its_value_to_max() {
    let position = |attributes| part("progress", attributes);
    let at = |position| ControlPart::Progress { position };

    assert_eq!(position(&[]), at(None));
    assert_eq!(position(&[("value", "0.25")]), at(Some(0.25)));
    assert_eq!(position(&[("value", "7"), ("max", "10")]), at(Some(0.7)));
    assert_eq!(position(&[("value", "3"), ("max", "-1")]), at(Some(1.0)));
    assert_eq!(position(&[("value", "half")]), at(Some(0.0)));
    assert_eq!(position(&[("value", "+0.5")]), at(Some(0.5)));
    assert_eq!(position(&[("value", " .5 ")]), at(Some(0.5)));
    assert_eq!(position(&[("value", "5e-1x")]), at(Some(0.5)));
    assert_eq!(position(&[("value", "0.5e+")]), at(Some(0.5)));
    assert_eq!(position(&[("value", "1e999")]), at(Some(0.0)));
    assert_eq!(
      position(&[("value", "5e39"), ("max", "1e40")]),
      at(Some(0.5))
    );
    assert_eq!(position(&[("value", "+-1")]), at(Some(0.0)));
  }

  #[test]
  fn meter_regions_follow_the_optimum() {
    use GaugeRegion::{EvenLessGood, Optimum, Suboptimum};

    let region = |value, optimum| {
      let attributes = [
        ("value", value),
        ("max", "10"),
        ("low", "3"),
        ("high", "7"),
        ("optimum", optimum),
      ];
      let ControlPart::Meter { region, .. } = part("meter", &attributes) else {
        panic!("not a meter");
      };

      region
    };

    assert_eq!(
      ["2", "5", "9"].map(|value| region(value, "1")),
      [Optimum, Suboptimum, EvenLessGood]
    );
    assert_eq!(
      ["2", "5", "9"].map(|value| region(value, "9")),
      [EvenLessGood, Suboptimum, Optimum]
    );
    assert_eq!(
      ["2", "5", "9"].map(|value| region(value, "5")),
      [Suboptimum, Optimum, Suboptimum]
    );
  }

  #[test]
  fn unknown_types_are_text() {
    assert_eq!(InputType::parse(None), InputType::Text);
    assert_eq!(InputType::parse(Some("bogus")), InputType::Text);
    assert_eq!(InputType::parse(Some("NUMBER")), InputType::Number);
    assert_eq!(
      InputType::parse(Some("datetime-local")),
      InputType::DateTimeLocal
    );
  }

  #[test]
  fn number_values_must_be_finite_valid_numbers() {
    for valid in ["-100.11", "0", ".5", "-.5", "1e3", "1E-3"] {
      assert_eq!(InputType::Number.sanitize_value(valid), valid);
    }

    for invalid in [
      "abc", "+1", " 1", "1 ", "1.", "inf", "-inf", "NaN", "1e999", "-",
    ] {
      assert_eq!(InputType::Number.sanitize_value(invalid), "", "{invalid}");
    }
  }

  #[test]
  fn text_values_lose_line_breaks() {
    assert_eq!(InputType::Text.sanitize_value("a\r\nb\nc"), "abc");
    assert_eq!(InputType::Password.sanitize_value(" a\n"), " a");
    assert_eq!(InputType::Url.sanitize_value(" a\nb "), "ab");
    assert_eq!(InputType::Email.sanitize_value(" a@b\n "), "a@b");
    assert_eq!(InputType::Date.sanitize_value("a\nb"), "a\nb");
  }

  #[test]
  fn disabled_reaches_through_fieldsets_but_not_their_first_legend() {
    let root = element(
      "form",
      "form",
      &[],
      vec![
        element("input", "plain", &[], vec![]),
        element("input", "own", &[("disabled", "")], vec![]),
        element(
          "fieldset",
          "fieldset",
          &[("disabled", "")],
          vec![
            element(
              "legend",
              "legend",
              &[],
              vec![element("input", "in-legend", &[], vec![])],
            ),
            element(
              "legend",
              "second-legend",
              &[],
              vec![element("input", "in-second-legend", &[], vec![])],
            ),
            element(
              "fieldset",
              "nested",
              &[],
              vec![element("textarea", "deep", &[], vec![])],
            ),
          ],
        ),
        element(
          "select",
          "select",
          &[],
          vec![
            element(
              "optgroup",
              "group",
              &[("disabled", "")],
              vec![text_element("option", "grouped", &[], "a")],
            ),
            text_element("option", "option", &[], "b"),
          ],
        ),
        element("div", "div", &[("disabled", "")], vec![]),
      ],
    );

    assert_eq!(
      matching_ids(&root, ":disabled"),
      [
        "own",
        "fieldset",
        "in-second-legend",
        "nested",
        "deep",
        "group",
        "grouped"
      ]
    );
    assert_eq!(
      matching_ids(&root, ":enabled"),
      ["plain", "in-legend", "select", "option"]
    );
  }

  #[test]
  fn checked_follows_markup_checkedness_and_selectedness() {
    let root = element(
      "div",
      "root",
      &[],
      vec![
        element(
          "input",
          "box",
          &[("type", "checkbox"), ("checked", "")],
          vec![],
        ),
        element("input", "text", &[("checked", "")], vec![]),
        element(
          "input",
          "first-radio",
          &[("type", "radio"), ("name", "a"), ("checked", "")],
          vec![],
        ),
        element(
          "input",
          "last-radio",
          &[("type", "RADIO"), ("name", "a"), ("checked", "")],
          vec![],
        ),
        element(
          "form",
          "form",
          &[],
          vec![element(
            "input",
            "other-form-radio",
            &[("type", "radio"), ("name", "a"), ("checked", "")],
            vec![],
          )],
        ),
        element(
          "select",
          "picked",
          &[],
          vec![
            text_element("option", "picked-1", &[("selected", "")], "1"),
            text_element("option", "picked-2", &[("selected", "")], "2"),
          ],
        ),
        element(
          "select",
          "defaulted",
          &[],
          vec![
            text_element("option", "defaulted-1", &[("disabled", "")], "1"),
            text_element("option", "defaulted-2", &[], "2"),
          ],
        ),
        element(
          "select",
          "list",
          &[("size", "3")],
          vec![text_element("option", "list-1", &[], "1")],
        ),
        element(
          "select",
          "multiple",
          &[("multiple", "")],
          vec![
            text_element("option", "multiple-1", &[("selected", "")], "1"),
            text_element("option", "multiple-2", &[("selected", "")], "2"),
          ],
        ),
      ],
    );

    assert_eq!(
      matching_ids(&root, ":checked"),
      [
        "box",
        "last-radio",
        "other-form-radio",
        "picked-2",
        "defaulted-2",
        "multiple-1",
        "multiple-2",
      ]
    );
  }

  #[test]
  fn indeterminate_matches_unchecked_radio_groups_and_valueless_progress() {
    let root = element(
      "div",
      "root",
      &[],
      vec![
        element("input", "lone", &[("type", "radio"), ("name", "a")], vec![]),
        element(
          "input",
          "grouped",
          &[("type", "radio"), ("name", "b")],
          vec![],
        ),
        element(
          "input",
          "checked",
          &[("type", "radio"), ("name", "b"), ("checked", "")],
          vec![],
        ),
        element("input", "box", &[("type", "checkbox")], vec![]),
        element("progress", "bar", &[], vec![]),
        element("progress", "valued", &[("value", "1")], vec![]),
      ],
    );

    assert_eq!(matching_ids(&root, ":indeterminate"), ["lone", "bar"]);
  }

  #[test]
  fn placeholder_shown_needs_a_placeholder_and_an_empty_sanitized_value() {
    let root = element(
      "div",
      "root",
      &[],
      vec![
        element("input", "empty", &[("placeholder", "p")], vec![]),
        element(
          "input",
          "filled",
          &[("placeholder", "p"), ("value", "v")],
          vec![],
        ),
        element(
          "input",
          "bad-number",
          &[("type", "number"), ("placeholder", "p"), ("value", "x")],
          vec![],
        ),
        element(
          "input",
          "date",
          &[("type", "date"), ("placeholder", "p")],
          vec![],
        ),
        element("input", "none", &[], vec![]),
        element("textarea", "area", &[("placeholder", "p")], vec![]),
        text_element("textarea", "full-area", &[("placeholder", "p")], "x"),
      ],
    );

    assert_eq!(
      matching_ids(&root, ":placeholder-shown"),
      ["empty", "bad-number", "area"]
    );
  }

  #[test]
  fn read_write_matches_mutable_text_controls_and_editable_content() {
    let root = element(
      "div",
      "root",
      &[],
      vec![
        element("input", "text", &[], vec![]),
        element("input", "readonly", &[("readonly", "")], vec![]),
        element("input", "disabled", &[("disabled", "")], vec![]),
        element("input", "box", &[("type", "checkbox")], vec![]),
        element("textarea", "area", &[], vec![]),
        element(
          "div",
          "editable",
          &[("contenteditable", "")],
          vec![
            element("span", "inside", &[], vec![]),
            element("span", "opted-out", &[("contenteditable", "false")], vec![]),
          ],
        ),
      ],
    );

    assert_eq!(
      matching_ids(&root, ":read-write"),
      ["text", "area", "editable", "inside"]
    );
    assert_eq!(
      matching_ids(&root, "input:read-only"),
      ["readonly", "disabled", "box"]
    );
  }

  #[test]
  fn required_and_optional_apply_only_where_required_does() {
    let root = element(
      "div",
      "root",
      &[],
      vec![
        element("input", "required", &[("required", "")], vec![]),
        element("input", "optional", &[], vec![]),
        element(
          "input",
          "hidden",
          &[("type", "hidden"), ("required", "")],
          vec![],
        ),
        element("input", "range", &[("type", "range")], vec![]),
        element("select", "select", &[("required", "")], vec![]),
        element("textarea", "area", &[], vec![]),
        element("div", "div", &[("required", "")], vec![]),
      ],
    );

    assert_eq!(matching_ids(&root, ":required"), ["required", "select"]);
    assert_eq!(matching_ids(&root, ":optional"), ["optional", "area"]);
  }

  /// Asserts that matching `selector` against `tree(16 * n)` costs about sixteen times as much as
  /// against `tree(n)`, not the 256 times a quadratic pass would. The bound sits at their geometric
  /// mean so a loaded CI machine cannot push a linear pass over it.
  fn assert_matches_linearly(tree: impl Fn(usize) -> Node, selector: &str) {
    fn fastest_match(root: &Node, selector: &str) -> Duration {
      (0..5)
        .map(|_| {
          let start = Instant::now();

          matching_ids(root, selector);
          start.elapsed()
        })
        .min()
        .unwrap()
    }

    let ratio = fastest_match(&tree(16_000), selector).as_secs_f64()
      / fastest_match(&tree(1_000), selector).as_secs_f64();

    assert!(ratio < 64.0, "16x the elements took {ratio:.1}x as long");
  }

  #[test]
  fn matching_many_radios_and_options_stays_linear() {
    let tree = |count: usize| {
      let radios = (0..count).map(|index| {
        element(
          "input",
          "radio",
          &[
            ("type", "radio"),
            ("name", if index % 2 == 0 { "a" } else { "b" }),
          ],
          vec![],
        )
      });
      let options = (0..count).map(|_| text_element("option", "option", &[], "o"));

      element(
        "form",
        "form",
        &[],
        radios
          .chain([element("select", "select", &[], options.collect())])
          .collect(),
      )
    };
    let small = tree(2_000);

    assert_eq!(matching_ids(&small, ":indeterminate").len(), 2_000);
    assert_eq!(matching_ids(&small, ":checked").len(), 1);
    assert_matches_linearly(tree, ":checked, :indeterminate");
  }

  #[test]
  fn matching_inside_a_late_legend_of_a_disabled_fieldset_stays_linear() {
    let tree = |count: usize| {
      let inputs = (0..count).map(|_| element("input", "input", &[], vec![]));
      let divs = (0..count).map(|_| element("div", "div", &[], vec![]));

      element(
        "fieldset",
        "fieldset",
        &[("disabled", "")],
        divs
          .chain([
            element("legend", "legend", &[], inputs.collect()),
            element(
              "legend",
              "second",
              &[],
              vec![element("input", "late", &[], vec![])],
            ),
          ])
          .collect(),
      )
    };

    assert_eq!(matching_ids(&tree(2), "input:disabled"), ["late"]);
    assert_matches_linearly(tree, ":disabled, :enabled");
  }

  #[test]
  fn placeholder_shown_finds_text_deep_inside_a_textarea() {
    let mut text = Node::text("x");

    for _ in 0..100_000 {
      text = Node::container([text]);
    }

    let root = element(
      "div",
      "root",
      &[],
      vec![
        element("textarea", "deep", &[("placeholder", "p")], vec![text]),
        element(
          "textarea",
          "empty",
          &[("placeholder", "p")],
          vec![Node::text(""), Node::container([])],
        ),
      ],
    );

    assert_eq!(matching_ids(&root, ":placeholder-shown"), ["empty"]);
  }

  #[test]
  fn a_select_size_takes_the_integer_html_reads() {
    let select = element("select", "a", &[("size", "3px")], Vec::new());

    assert_eq!(select_display_size(&select), 3);
  }
}
