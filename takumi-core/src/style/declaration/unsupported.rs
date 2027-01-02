//! Single source of truth for unsupported CSS property classification and catalog hints.

use std::cmp::Ordering;

use cssparser::{Parser, parse_important};

#[cfg(feature = "css-catalog")]
use crate::style::css_catalog::UnsupportedHint;

/// How an unsupported CSS property name should be reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnsupportedKind {
  /// Changes nothing in a static render (no pointer, scrolling, or elapsed time).
  Inert,
  /// A real CSS property takumi does not support yet.
  Known,
  /// Not a recognized CSS property name, likely a typo.
  Unknown,
}

/// A real CSS property that takumi does not support, along with property-specific values that
/// leave a static render unchanged.
pub(super) struct KnownProperty {
  pub(super) name: &'static str,
  pub(super) silent_values: &'static [&'static str],
}

/// Longhands of a shorthand takumi does support. Every value counts, since a reset undoes what the
/// shorthand set.
const UNSUPPORTED_LONGHANDS: &[&str] = &["background-position-x", "background-position-y"];

/// Keyword values that reset any known unsupported property to a no-op in a static render.
const SHARED_SILENT_VALUES: &[&str] = &[
  "initial",
  "unset",
  "revert",
  "revert-layer",
  "none",
  "normal",
  "auto",
];

macro_rules! define_unsupported_properties {
  (
    inert_prefixes: [ $($inert_prefix:literal),* $(,)? ],
    inert_prefix_hints: [
      $( $inert_ph_name:literal => ($inert_ph_nearest:literal, $inert_ph_note:literal) ),* $(,)?
    ],
    inert: [
      $( $inert_name:literal $( => ($inert_nearest:literal, $inert_note:literal) )? ),* $(,)?
    ],
    known: [
      $(
        $known_name:literal
        $( = [ $($silent:literal),* $(,)? ] )?
        $( => ($known_nearest:literal, $known_note:literal) )?
      ),* $(,)?
    ],
    hints_only: [
      $( $hint_name:literal => ($hint_nearest:literal, $hint_note:literal) ),* $(,)?
    ] $(,)?
  ) => {
    const INERT_PREFIXES: &[&str] = &[ $($inert_prefix,)* ];
    const INERT_NAMES: &[&str] = &[ $($inert_name,)* ];
    const KNOWN_PROPERTIES: &[KnownProperty] = &[
      $(
        KnownProperty {
          name: $known_name,
          silent_values: &[ $($( $silent, )*)? ],
        },
      )*
    ];

    #[cfg(feature = "css-catalog")]
    pub(in crate::style) const UNSUPPORTED_HINTS: &[UnsupportedHint] = &[
      $(
        UnsupportedHint {
          name: $inert_ph_name,
          nearest: $inert_ph_nearest,
          note: $inert_ph_note,
        },
      )*
      $($(
        UnsupportedHint {
          name: $inert_name,
          nearest: $inert_nearest,
          note: $inert_note,
        },
      )?)*
      $($(
        UnsupportedHint {
          name: $known_name,
          nearest: $known_nearest,
          note: $known_note,
        },
      )?)*
      $(
        UnsupportedHint {
          name: $hint_name,
          nearest: $hint_nearest,
          note: $hint_note,
        },
      )*
    ];
  };
}

define_unsupported_properties! {
  // `scroll-` leaves out `scrollbar-gutter` and `scrollbar-width`, which change layout.
  inert_prefixes: [
    "transition",
    "scroll-",
    "overscroll-behavior",
  ],
  inert_prefix_hints: [
    "transition" => (
      "@keyframes + animation",
      "Ignored silently (no warning). Use @keyframes and animation for animated images or video."
    ),
    "transition-delay" => (
      "animation-delay",
      "Ignored silently (no warning). Use @keyframes and animation for animated output."
    ),
    "transition-duration" => (
      "animation-duration",
      "Ignored silently (no warning). Use @keyframes and animation for animated output."
    ),
    "transition-property" => (
      "@keyframes + animation",
      "Ignored silently (no warning). Use @keyframes and animation for animated output."
    ),
    "transition-timing-function" => (
      "animation-timing-function",
      "Ignored silently (no warning). Use @keyframes and animation for animated output."
    ),
  ],
  // Sorted alphabetically for binary search.
  inert: [
    "caret-color",
    "color-rendering",
    "cursor",
    "forced-color-adjust",
    "interpolate-size",
    "overflow-anchor",
    "pointer-events",
    "print-color-adjust",
    "reading-flow",
    "resize",
    "scrollbar-color",
    "speak",
    "text-size-adjust",
    "touch-action",
    "user-select",
    "view-transition-class",
  ],
  // Sorted alphabetically for binary search.
  known: [
    "anchor-name" => (
      "position: absolute",
      "CSS anchor positioning is not supported."
    ),
    "anchor-scope",
    "animation-composition",
    "animation-range",
    "animation-range-end",
    "animation-range-start",
    "animation-timeline",
    "backface-visibility" = ["visible"] => (
      "transform (2D + 2D-equivalent 3D)",
      "Out-of-plane 3D rotations are not supported. 2D-equivalent translate3d(x, y, 0), translateZ(0), scale3d(), rotateZ(), and 2D-equivalent matrix3d() work."
    ),
    "background-attachment" = ["scroll", "local"] => (
      "background",
      "Not supported as a longhand (scroll and local are ignored silently; fixed warns because it anchors to the viewport). In background shorthand, scroll/fixed/local all paint as scroll."
    ),
    "border-image",
    "border-image-outset",
    "border-image-repeat",
    "border-image-slice",
    "border-image-source",
    "border-image-width",
    "box-reflect" => (
      "transform: scaleY(-1) + mask-image",
      "Duplicate the element with scaleY(-1) and a gradient mask instead."
    ),
    "column-count" => (
      "display: grid; grid-template-columns: repeat(N, 1fr)",
      "CSS multi-column layout is not supported. Use CSS Grid or Flexbox."
    ),
    "column-fill",
    "column-rule" => (
      "border-left / border-right on grid items",
      "CSS multi-column layout is not supported."
    ),
    "column-rule-color",
    "column-rule-style",
    "column-rule-width",
    "column-span",
    "column-width" => (
      "grid-template-columns: repeat(auto-fill, minmax(200px, 1fr))",
      "CSS multi-column layout is not supported. Use CSS Grid."
    ),
    "columns" => (
      "display: grid; grid-template-columns: repeat(2, 1fr)",
      "CSS multi-column layout is not supported. Use CSS Grid or Flexbox."
    ),
    "contain-intrinsic-block-size",
    "contain-intrinsic-height",
    "contain-intrinsic-inline-size",
    "contain-intrinsic-size",
    "contain-intrinsic-width",
    "content-visibility" = ["visible"],
    "field-sizing" = ["fixed"],
    "font-palette",
    "font-size-adjust",
    "font-variant-alternates",
    "font-variant-emoji",
    "glyph-orientation-vertical",
    "hanging-punctuation",
    "hyphenate-limit-chars",
    "initial-letter",
    "margin-trim",
    "math-depth",
    "math-shift",
    "math-style",
    "object-view-box",
    "overflow-clip-margin" = ["0", "0px", "content-box"],
    "overlay",
    "perspective" => (
      "transform (2D + 2D-equivalent 3D)",
      "Perspective and out-of-plane 3D transforms are not supported. 2D-equivalent translate3d(x, y, 0), translateZ(0), scale3d(), rotateZ(), and 2D-equivalent matrix3d() work."
    ),
    "perspective-origin",
    "position-anchor" => (
      "position: absolute",
      "CSS anchor positioning is not supported."
    ),
    "position-area",
    "position-try",
    "position-try-fallbacks",
    "position-try-order",
    "position-visibility",
    "quotes",
    "ruby-align",
    "ruby-position",
    "scrollbar-gutter",
    "scrollbar-width",
    "shape-image-threshold",
    "shape-margin",
    "shape-outside" => (
      "float + clip-path",
      "Float exclusions follow rectangular boxes; shape-outside is not supported."
    ),
    "text-autospace",
    "text-combine-upright",
    "text-emphasis",
    "text-emphasis-color",
    "text-emphasis-position",
    "text-emphasis-style",
    "text-orientation" => (
      "transform: rotate(90deg)",
      "Vertical writing modes are not supported."
    ),
    "text-rendering" = ["optimizelegibility", "geometricprecision"],
    "text-spacing-trim",
    "text-stroke" => (
      "-webkit-text-stroke: 2px #000",
      "Unprefixed text-stroke is not supported. Use -webkit-text-stroke (with optional paint-order: stroke)."
    ),
    "text-stroke-color" => (
      "-webkit-text-stroke-color: #000",
      "Use the prefixed -webkit-text-stroke-color property."
    ),
    "text-stroke-width" => (
      "-webkit-text-stroke-width: 2px",
      "Use the prefixed -webkit-text-stroke-width property."
    ),
    "timeline-scope",
    "transform-box",
    "transform-style" = ["flat"] => (
      "transform (2D + 2D-equivalent 3D)",
      "3D rendering contexts are not supported. 2D-equivalent translate3d(x, y, 0), translateZ(0), scale3d(), rotateZ(), and 2D-equivalent matrix3d() work."
    ),
    "view-timeline",
    "view-timeline-axis",
    "view-timeline-inset",
    "view-timeline-name",
    "view-transition-name",
    "will-change",
    "writing-mode" = ["horizontal-tb"] => (
      "direction: ltr | rtl",
      "Takumi only lays out horizontal-tb text; vertical writing modes are not supported."
    ),
    "zoom" = ["1", "100%"],
  ],
  hints_only: [
    "backdrop-blur" => (
      "backdrop-filter: blur(12px)",
      "backdrop-blur is a Tailwind utility, not a CSS property. Use backdrop-filter: blur(...) in CSS, or tw=\"backdrop-blur-md\"."
    ),
  ],
}

fn cmp_ignore_ascii_case(a: &str, b: &str) -> Ordering {
  a.bytes()
    .map(|byte| byte.to_ascii_lowercase())
    .cmp(b.bytes().map(|byte| byte.to_ascii_lowercase()))
}

fn starts_with_ignore_ascii_case(name: &str, prefix: &str) -> bool {
  name
    .get(..prefix.len())
    .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

/// Looks up a known unsupported property row by kebab-case name.
pub(super) fn lookup_known_property(name: &str) -> Option<&'static KnownProperty> {
  KNOWN_PROPERTIES
    .binary_search_by(|entry| cmp_ignore_ascii_case(entry.name, name))
    .ok()
    .map(|index| &KNOWN_PROPERTIES[index])
}

/// Classifies an unsupported kebab-case CSS property name.
pub(crate) fn classify_unsupported_property(name: &str) -> UnsupportedKind {
  if INERT_PREFIXES
    .iter()
    .any(|prefix| starts_with_ignore_ascii_case(name, prefix))
    || INERT_NAMES
      .binary_search_by(|entry| cmp_ignore_ascii_case(entry, name))
      .is_ok()
  {
    return UnsupportedKind::Inert;
  }
  if lookup_known_property(name).is_some()
    || UNSUPPORTED_LONGHANDS
      .iter()
      .any(|entry| entry.eq_ignore_ascii_case(name))
  {
    return UnsupportedKind::Known;
  }
  UnsupportedKind::Unknown
}

/// Whether an unsupported property changes nothing in a render, which has no pointer, scrolling,
/// or elapsed time.
#[cfg(feature = "css-catalog")]
pub(in crate::style) fn is_inert_property(name: &str) -> bool {
  classify_unsupported_property(name) == UnsupportedKind::Inert
}

/// Whether `raw_value` is a silent no-op value for the known unsupported property `known`.
pub(super) fn is_silent_value(known: &KnownProperty, raw_value: &str) -> bool {
  let mut input = Parser::new(raw_value);
  input.skip_whitespace();
  let start = input.position();
  if input.next().is_err() {
    return false;
  }
  let value = input.slice_from(start);
  let _ = input.try_parse(parse_important);

  input.is_exhausted()
    && SHARED_SILENT_VALUES
      .iter()
      .chain(known.silent_values.iter())
      .any(|silent| silent.eq_ignore_ascii_case(value))
}

#[cfg(test)]
mod tests {
  use std::collections::BTreeSet;

  use crate::{
    diagnostics::Warnings,
    style::{PropertyId, StyleDeclarationBlock},
  };

  use super::{
    INERT_NAMES, KNOWN_PROPERTIES, SHARED_SILENT_VALUES, UnsupportedKind,
    classify_unsupported_property,
  };

  #[test]
  fn tables_are_sorted_and_every_entry_is_rejected_by_parser() {
    assert!(
      INERT_NAMES.windows(2).all(|pair| pair[0] < pair[1]),
      "INERT_NAMES must be strictly sorted"
    );
    assert!(
      KNOWN_PROPERTIES
        .windows(2)
        .all(|pair| pair[0].name < pair[1].name),
      "KNOWN_PROPERTIES must be strictly sorted"
    );

    let supported: BTreeSet<&str> = PropertyId::NAMED
      .iter()
      .filter_map(|&id| match id {
        PropertyId::Longhand(longhand) => Some(longhand.css_name()),
        PropertyId::Shorthand(shorthand) => Some(shorthand.css_name()),
        PropertyId::All => Some("all"),
        PropertyId::Ignored | PropertyId::Custom => None,
      })
      .collect();

    let mut seen = BTreeSet::new();
    let entries = INERT_NAMES
      .iter()
      .map(|&name| (name, UnsupportedKind::Inert))
      .chain(
        KNOWN_PROPERTIES
          .iter()
          .map(|entry| (entry.name, UnsupportedKind::Known)),
      );

    for (name, expected) in entries {
      assert!(seen.insert(name), "duplicate entry `{name}`");
      assert!(
        !supported.contains(name),
        "unsupported entry `{name}` is now in PropertyId::NAMED; remove it"
      );
      assert_eq!(
        PropertyId::from_kebab_case(name),
        PropertyId::Ignored,
        "unsupported entry `{name}` is now accepted by PropertyId::from_kebab_case"
      );
      assert_eq!(classify_unsupported_property(name), expected, "{name}");

      // Use a non-silent value so known entries emit a warning and inert entries stay silent.
      let decl = format!("{name}: 10px");
      let (block, emitted) =
        Warnings::collect(|warnings| StyleDeclarationBlock::parse_attribute(&decl, warnings));

      assert!(
        block.declarations.is_empty(),
        "unsupported entry `{name}` parsed declarations for `{decl}`"
      );
      match expected {
        UnsupportedKind::Inert => {
          assert!(
            emitted.is_empty(),
            "inert entry `{name}` emitted warnings: {emitted:?}"
          );
        }
        UnsupportedKind::Known => {
          assert_eq!(emitted.len(), 1, "expected 1 warning for `{name}`");
          let text = emitted[0].to_string();
          assert!(
            text.ends_with("since takumi does not support it."),
            "{name}: {text}"
          );
          assert!(!text.contains("Check its spelling."), "{name}: {text}");
        }
        UnsupportedKind::Unknown => unreachable!(),
      }
    }

    for known in KNOWN_PROPERTIES {
      for &value in SHARED_SILENT_VALUES
        .iter()
        .chain(known.silent_values.iter())
      {
        let decl = format!("{}: {value}", known.name);
        let (_, emitted) =
          Warnings::collect(|warnings| StyleDeclarationBlock::parse_attribute(&decl, warnings));
        assert!(
          emitted.is_empty(),
          "expected `{decl}` to stay silent, got {emitted:?}"
        );
      }
    }
  }
}
