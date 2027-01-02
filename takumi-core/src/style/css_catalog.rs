//! Structured CSS capability catalog derived directly from the engine's style tables.

use std::collections::BTreeSet;

use serde::Serialize;

use crate::{
  diagnostics::Warnings,
  style::{
    CssExpectedMessage, StyleDeclarationBlock,
    declaration::{LonghandId, PropertyId, ShorthandId, is_inert_property},
    rules::selector::FormState,
    values::{Unit, math_expression::MATH_FUNCTIONS},
  },
};

/// The `takumi-core` engine version embedded in this catalog.
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

const TRANSFORM_FUNCTIONS: &[&str] = &[
  "translate()",
  "translateX()",
  "translateY()",
  "translate3d()",
  "translateZ()",
  "scale()",
  "scaleX()",
  "scaleY()",
  "scale3d()",
  #[cfg(feature = "native-motion")]
  "scaleZ()",
  "skew()",
  "skewX()",
  "skewY()",
  "rotate()",
  #[cfg(feature = "native-motion")]
  "rotateX()",
  #[cfg(feature = "native-motion")]
  "rotateY()",
  "rotateZ()",
  #[cfg(feature = "native-motion")]
  "rotate3d()",
  #[cfg(feature = "native-motion")]
  "perspective()",
  "matrix()",
  "matrix3d()",
];

/// A user-facing property group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CssGroupId {
  /// Display, positioning, floats, overflow, tables, lists, counters, containment.
  Layout,
  /// Width, height, min/max sizes, and aspect ratio.
  Sizing,
  /// Padding, margin, inset, and gaps.
  Spacing,
  /// Borders, border radius, corner shape, and outlines.
  Border,
  /// Flex container, item sizing, alignment, and legacy `-webkit-box`.
  Flexbox,
  /// CSS Grid tracks, areas, placement, and subgrid.
  Grid,
  /// Backgrounds and masks.
  Background,
  /// Shadows, opacity, filters, blending, transforms, clipping, and motion paths.
  Effects,
  /// Keyframe animations.
  Animation,
  /// PDF page breaks, widows, orphans, and named pages.
  Fragmentation,
  /// Fonts, text layout, decoration, wrapping, clamping, and strokes.
  Typography,
  /// SVG geometry, paint, markers, and baseline alignment.
  Svg,
}

impl CssGroupId {
  /// Every group in display order.
  pub const ALL: &'static [Self] = &[
    Self::Layout,
    Self::Sizing,
    Self::Spacing,
    Self::Border,
    Self::Flexbox,
    Self::Grid,
    Self::Background,
    Self::Effects,
    Self::Animation,
    Self::Fragmentation,
    Self::Typography,
    Self::Svg,
  ];

  /// Stable URL-safe slug for headings and JSON.
  pub const fn slug(self) -> &'static str {
    match self {
      Self::Layout => "layout",
      Self::Sizing => "sizing",
      Self::Spacing => "spacing",
      Self::Border => "border",
      Self::Flexbox => "flexbox",
      Self::Grid => "grid",
      Self::Background => "background",
      Self::Effects => "effects",
      Self::Animation => "animation",
      Self::Fragmentation => "fragmentation",
      Self::Typography => "typography",
      Self::Svg => "svg",
    }
  }

  /// Human-readable group heading.
  pub const fn title(self) -> &'static str {
    match self {
      Self::Layout => "Layout & display",
      Self::Sizing => "Sizing",
      Self::Spacing => "Spacing",
      Self::Border => "Border & outline",
      Self::Flexbox => "Flexbox",
      Self::Grid => "Grid",
      Self::Background => "Background & mask",
      Self::Effects => "Effects & transform",
      Self::Animation => "Animation",
      Self::Fragmentation => "Fragmentation",
      Self::Typography => "Typography",
      Self::Svg => "SVG",
    }
  }
}

/// Whether a property is a longhand, a shorthand, or the `all` reset property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PropertyKind {
  /// A single CSS longhand property.
  Longhand,
  /// A shorthand property that expands into one or more longhands.
  Shorthand,
  /// The `all` property.
  All,
}

/// Metadata for one supported CSS property, derived directly from `define_style!`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PropertyEntry {
  /// Canonical CSS kebab-case name (e.g. `box-shadow`).
  pub name: &'static str,
  /// JavaScript camelCase name (e.g. `boxShadow`).
  pub camel_name: String,
  /// Group slug.
  pub group: &'static str,
  /// Group title.
  pub group_title: &'static str,
  /// Longhand, shorthand, or `all`.
  pub kind: PropertyKind,
  /// Whether the property inherits by default.
  pub inherited: bool,
  /// Engine initial CSS value for longhands (from `default_declaration` + `ToCss`).
  pub initial: Option<String>,
  /// Plain-English description of accepted values derived from `VALID_TOKENS` and `EXPECT_MESSAGE`.
  pub values: String,
  /// Raw grammar tokens from `FromCss::VALID_TOKENS`.
  pub tokens: Vec<&'static str>,
  /// Supported CSS aliases for this property.
  pub aliases: Vec<&'static str>,
  /// Longhands expanded by this shorthand (empty for longhands).
  pub sets: Vec<&'static str>,
  /// Physical `(ltr, rtl)` longhands for directional logical properties (e.g. `padding-inline-start`).
  pub logical_ltr_rtl: Option<(&'static str, &'static str)>,
  /// Browser difference or special behaviour note, only when needed.
  pub note: Option<&'static str>,
  /// Small example declaration (e.g. `box-shadow: 0 4px 12px #0003`).
  pub example: Option<&'static str>,
}

/// Metadata for a CSS at-rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AtRuleEntry {
  /// Rule name including leading `@`.
  pub name: &'static str,
  /// Whether Takumi supports this at-rule.
  pub supported: bool,
  /// Plain-English summary or accepted syntax.
  pub summary: &'static str,
  /// Browser difference or limitation, when applicable.
  pub note: Option<&'static str>,
  /// Short example.
  pub example: Option<&'static str>,
}

/// Metadata for a CSS selector feature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SelectorEntry {
  /// Selector syntax (e.g. `:nth-child(An+B of S)`).
  pub name: String,
  /// Category (`basic`, `combinators`, `pseudo-classes`, `form-states`, `pseudo-elements`, `unsupported`).
  pub category: &'static str,
  /// Whether this selector matches elements in Takumi.
  pub supported: bool,
  /// Plain-English explanation or difference from browsers.
  pub note: &'static str,
}

/// A group of CSS units derived from `define_units!`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnitGroup {
  /// Group name (e.g. `Absolute lengths`).
  pub category: &'static str,
  /// Unit suffixes (e.g. `px`, `rem`, `dvh`).
  pub units: Vec<&'static str>,
  /// Plain-English explanation.
  pub note: &'static str,
}

/// A group of CSS functions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FunctionGroup {
  /// Category name (e.g. `Math`, `Colour`).
  pub category: &'static str,
  /// Supported function names (e.g. `calc()`, `color-mix()`).
  pub functions: Vec<String>,
  /// Plain-English explanation or restrictions.
  pub note: &'static str,
}

/// Guidance for a common unsupported property or function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnsupportedHint {
  /// Queried CSS name.
  pub name: &'static str,
  /// Nearest supported Takumi syntax or property.
  pub nearest: &'static str,
  /// One-line explanation.
  pub note: &'static str,
}

/// Complete CSS capability catalog generated from `takumi-core`.
#[derive(Debug, Clone, Serialize)]
pub struct CssCatalog {
  /// `takumi-core` engine version that produced this catalog.
  pub engine_version: &'static str,
  /// Supported CSS properties sorted by group then name.
  pub properties: Vec<PropertyEntry>,
  /// Supported and commonly queried unsupported at-rules.
  pub at_rules: Vec<AtRuleEntry>,
  /// Supported and commonly queried unsupported selectors.
  pub selectors: Vec<SelectorEntry>,
  /// Supported CSS units, derived from `define_units!`.
  pub units: Vec<UnitGroup>,
  /// Supported CSS functions.
  pub functions: Vec<FunctionGroup>,
  /// Unsupported functions with explicit guidance.
  pub unsupported_functions: Vec<UnsupportedHint>,
  /// Global CSS rules that apply across properties.
  pub general_notes: Vec<&'static str>,
}

/// Result of querying the catalog for a property, prefix, rule, selector, unit, or function.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum CssQueryResult {
  /// Exact property match (by canonical name, camelCase, or alias), plus any `name-*` siblings.
  Property {
    /// Original query text.
    query: String,
    /// Matched alias name, if queried via an alias.
    matched_alias: Option<String>,
    /// Full property metadata.
    property: Box<PropertyEntry>,
    /// Related properties starting with `<name>-`, when querying a family root like `grid`.
    related: Vec<PropertyEntry>,
  },
  /// Multiple matching properties (prefix or substring match).
  Properties {
    /// Original query text.
    query: String,
    /// Matching properties.
    matches: Vec<PropertyEntry>,
  },
  /// Full at-rules listing or matched at-rules.
  AtRules {
    /// Original query text.
    query: String,
    /// Matched at-rules.
    rules: Vec<AtRuleEntry>,
  },
  /// Full selectors listing or matching selector entries.
  Selectors {
    /// Original query text.
    query: String,
    /// Matched selector entries.
    selectors: Vec<SelectorEntry>,
  },
  /// Full units listing or matching unit groups.
  Units {
    /// Original query text.
    query: String,
    /// Matched unit groups.
    units: Vec<UnitGroup>,
  },
  /// Full functions listing or matching function groups.
  Functions {
    /// Original query text.
    query: String,
    /// Matched supported function groups.
    functions: Vec<FunctionGroup>,
    /// Matched unsupported function hints.
    unsupported: Vec<UnsupportedHint>,
  },
  /// Queried name is not supported.
  Unsupported {
    /// Original query text.
    query: String,
    /// Whether the property is ignored silently with no warning.
    inert: bool,
    /// Nearest supported way, when known.
    nearest: Option<String>,
    /// One-line explanation.
    note: Option<String>,
    /// Closest supported property names by edit distance.
    suggestions: Vec<String>,
  },
}

const AT_RULES: &[AtRuleEntry] = &[
  AtRuleEntry {
    name: "@media",
    supported: true,
    summary: "width, height, aspect-ratio, orientation, resolution, screen/print, prefers-color-scheme; supports range syntax (400px < width <= 700px), min-/max-, and, or, not",
    note: Some(
      "Images match screen and PDFs match print; prefers-color-scheme reads colorScheme (\"dark\") or --color-scheme dark. aspect-ratio takes a ratio (16/9) or number; resolution accepts dppx, x, dpi, dpcm, and calc(). prefers-reduced-motion and prefers-contrast are always no-preference; forced-colors and inverted-colors are always none; other features match nothing.",
    ),
    example: Some("@media (prefers-color-scheme: dark) { .card { background: #111; } }"),
  },
  AtRuleEntry {
    name: "@container",
    supported: true,
    summary: "Size queries (width, height, inline-size, block-size, aspect-ratio, orientation) with optional container name",
    note: Some(
      "Needs container-type: size or inline-size on an ancestor. Style queries are not supported.",
    ),
    example: Some("@container (min-width: 400px) { .grid { grid-template-columns: 1fr 1fr; } }"),
  },
  AtRuleEntry {
    name: "@supports",
    supported: true,
    summary: "Property declaration tests with not, and, or, and parentheses",
    note: Some("selector(...) tests are not supported."),
    example: Some("@supports (display: grid) { .layout { display: grid; } }"),
  },
  AtRuleEntry {
    name: "@layer",
    supported: true,
    summary: "Named, nested, and anonymous cascade layers, plus layer order statements",
    note: None,
    example: Some("@layer base, components, utilities;"),
  },
  AtRuleEntry {
    name: "@scope",
    supported: true,
    summary: "Scoped style rules with optional root and limit selectors (@scope (.a) to (.b))",
    note: None,
    example: Some("@scope (.card) to (.nested) { p { margin: 0; } }"),
  },
  AtRuleEntry {
    name: "@keyframes",
    supported: true,
    summary: "Animation keyframes for animated WebP, APNG, GIF, video, or --at still frames",
    note: None,
    example: Some("@keyframes fade { from { opacity: 0; } to { opacity: 1; } }"),
  },
  AtRuleEntry {
    name: "@property",
    supported: true,
    summary: "Registers a typed custom property (syntax, inherits, initial-value) so it can animate",
    note: None,
    example: Some(
      "@property --angle { syntax: \"<angle>\"; inherits: false; initial-value: 0deg; }",
    ),
  },
  AtRuleEntry {
    name: "@font-face",
    supported: true,
    summary: "Loads fonts by URL or local() name with weight, style, and unicode-range",
    note: None,
    example: Some("@font-face { font-family: Brand; src: url(\"Brand.woff2\"); }"),
  },
  AtRuleEntry {
    name: "@page",
    supported: true,
    summary: "PDF page size, margins, named pages, :first/:left/:right, and margin boxes",
    note: Some("Used by PDF output only."),
    example: Some("@page { size: A4; margin: 2cm; }"),
  },
  AtRuleEntry {
    name: "@theme",
    supported: true,
    summary: "Tailwind v4 theme tokens (supports reference, default, static, inline modifiers)",
    note: None,
    example: Some("@theme { --color-brand: #0ea5e9; }"),
  },
  AtRuleEntry {
    name: "@apply",
    supported: true,
    summary: "Expands Tailwind utility classes inside a CSS rule",
    note: None,
    example: Some(".badge { @apply px-3 py-1 rounded-full text-sm; }"),
  },
  AtRuleEntry {
    name: "@import",
    supported: false,
    summary: "Tailwind v4 entry points in JS/Rust; local and data: stylesheets in the CLI",
    note: Some(
      "In takumi-js, @takumi-rs/core, and @takumi-rs/wasm, @import only recognizes Tailwind v4 entry points (@import \"tailwindcss\", /preflight, /theme, /utilities). The `takumi` CLI also resolves local and data: @import stylesheets within readable directories (network needs --allow-net).",
    ),
    example: Some("@import \"tailwindcss\";"),
  },
  AtRuleEntry {
    name: "@counter-style",
    supported: false,
    summary: "Not supported",
    note: Some("Dropped when parsed. Use built-in list-style-type keywords or a quoted string."),
    example: None,
  },
  AtRuleEntry {
    name: "@starting-style",
    supported: cfg!(feature = "animation"),
    summary: if cfg!(feature = "animation") {
      "Entry values for CSS transitions on initial render (top-level or nested)"
    } else {
      "Not supported"
    },
    note: Some(if cfg!(feature = "animation") {
      "Nothing happens after load in a render without scripts, so @starting-style is the only trigger for CSS transitions."
    } else {
      "Dropped when parsed without the animation feature."
    }),
    example: if cfg!(feature = "animation") {
      Some("@starting-style { .card { opacity: 0; } }")
    } else {
      None
    },
  },
  AtRuleEntry {
    name: "@namespace",
    supported: false,
    summary: "Not supported",
    note: Some("Dropped when parsed."),
    example: None,
  },
];

const UNSUPPORTED_PROPERTIES: &[UnsupportedHint] = &[
  UnsupportedHint {
    name: "backdrop-blur",
    nearest: "backdrop-filter: blur(12px)",
    note: "backdrop-blur is a Tailwind utility, not a CSS property. Use backdrop-filter: blur(...) in CSS, or tw=\"backdrop-blur-md\".",
  },
  UnsupportedHint {
    name: "text-stroke",
    nearest: "-webkit-text-stroke: 2px #000",
    note: "Unprefixed text-stroke is not supported. Use -webkit-text-stroke (with optional paint-order: stroke).",
  },
  UnsupportedHint {
    name: "text-stroke-width",
    nearest: "-webkit-text-stroke-width: 2px",
    note: "Use the prefixed -webkit-text-stroke-width property.",
  },
  UnsupportedHint {
    name: "text-stroke-color",
    nearest: "-webkit-text-stroke-color: #000",
    note: "Use the prefixed -webkit-text-stroke-color property.",
  },
  UnsupportedHint {
    name: "writing-mode",
    nearest: "direction: ltr | rtl",
    note: "Takumi only lays out horizontal-tb text; vertical writing modes are not supported.",
  },
  UnsupportedHint {
    name: "text-orientation",
    nearest: "transform: rotate(90deg)",
    note: "Vertical writing modes are not supported.",
  },
  UnsupportedHint {
    name: "columns",
    nearest: "display: grid; grid-template-columns: repeat(2, 1fr)",
    note: "CSS multi-column layout is not supported. Use CSS Grid or Flexbox.",
  },
  UnsupportedHint {
    name: "column-count",
    nearest: "display: grid; grid-template-columns: repeat(N, 1fr)",
    note: "CSS multi-column layout is not supported. Use CSS Grid or Flexbox.",
  },
  UnsupportedHint {
    name: "column-width",
    nearest: "grid-template-columns: repeat(auto-fill, minmax(200px, 1fr))",
    note: "CSS multi-column layout is not supported. Use CSS Grid.",
  },
  UnsupportedHint {
    name: "column-rule",
    nearest: "border-left / border-right on grid items",
    note: "CSS multi-column layout is not supported.",
  },
  #[cfg(not(feature = "native-motion"))]
  UnsupportedHint {
    name: "perspective",
    nearest: "transform (2D + 2D-equivalent 3D)",
    note: "Perspective and out-of-plane 3D transforms work in CLI, Node, and Rust raster output, and not in WebAssembly, SVG, or PDF. 2D-equivalent translate3d(x, y, 0), translateZ(0), scale3d(), rotateZ(), and 2D-equivalent matrix3d() work everywhere.",
  },
  #[cfg(not(feature = "native-motion"))]
  UnsupportedHint {
    name: "transform-style",
    nearest: "transform (2D + 2D-equivalent 3D)",
    note: "3D transforms work in CLI, Node, and Rust raster output (preserve-3d flattens with a warning), and not in WebAssembly, SVG, or PDF.",
  },
  #[cfg(not(feature = "native-motion"))]
  UnsupportedHint {
    name: "backface-visibility",
    nearest: "transform (2D + 2D-equivalent 3D)",
    note: "Applies backface culling in builds with native-motion (raster, SVG, and PDF); rejected in builds without it such as WebAssembly.",
  },
  #[cfg(not(feature = "animation"))]
  UnsupportedHint {
    name: "transition",
    nearest: "@keyframes + animation",
    note: "Ignored silently (no warning). Use @keyframes and animation for animated images or video.",
  },
  #[cfg(not(feature = "animation"))]
  UnsupportedHint {
    name: "transition-property",
    nearest: "@keyframes + animation",
    note: "Ignored silently (no warning). Use @keyframes and animation for animated output.",
  },
  #[cfg(not(feature = "animation"))]
  UnsupportedHint {
    name: "transition-duration",
    nearest: "animation-duration",
    note: "Ignored silently (no warning). Use @keyframes and animation for animated output.",
  },
  #[cfg(not(feature = "animation"))]
  UnsupportedHint {
    name: "transition-timing-function",
    nearest: "animation-timing-function",
    note: "Ignored silently (no warning). Use @keyframes and animation for animated output.",
  },
  #[cfg(not(feature = "animation"))]
  UnsupportedHint {
    name: "transition-delay",
    nearest: "animation-delay",
    note: "Ignored silently (no warning). Use @keyframes and animation for animated output.",
  },
  UnsupportedHint {
    name: "shape-outside",
    nearest: "float + clip-path",
    note: "Float exclusions follow rectangular boxes; shape-outside is not supported.",
  },
  UnsupportedHint {
    name: "box-reflect",
    nearest: "transform: scaleY(-1) + mask-image",
    note: "Duplicate the element with scaleY(-1) and a gradient mask instead.",
  },
  UnsupportedHint {
    name: "background-attachment",
    nearest: "background",
    note: "Not supported as a longhand. In background shorthand, scroll/fixed/local all paint as scroll.",
  },
  UnsupportedHint {
    name: "anchor-name",
    nearest: "position: absolute",
    note: "CSS anchor positioning is not supported.",
  },
  UnsupportedHint {
    name: "position-anchor",
    nearest: "position: absolute",
    note: "CSS anchor positioning is not supported.",
  },
];

const UNSUPPORTED_FUNCTIONS: &[UnsupportedHint] = &[
  UnsupportedHint {
    name: "env()",
    nearest: "var(--custom-property, fallback)",
    note: "CSS environment variables (env()) are not supported. Use custom properties instead.",
  },
  #[cfg(not(feature = "native-motion"))]
  UnsupportedHint {
    name: "rotate3d()",
    nearest: "rotate(angle) or rotateZ(angle)",
    note: "3D rotation works in CLI, Node, and Rust raster output, and not in WebAssembly, SVG, or PDF. Use rotate() or rotateZ() for 2D rotation.",
  },
  #[cfg(not(feature = "native-motion"))]
  UnsupportedHint {
    name: "rotatex()",
    nearest: "rotate(angle) or skewY(angle)",
    note: "3D rotation works in CLI, Node, and Rust raster output, and not in WebAssembly, SVG, or PDF. WebAssembly accepts 2D and 2D-equivalent 3D forms only.",
  },
  #[cfg(not(feature = "native-motion"))]
  UnsupportedHint {
    name: "rotatey()",
    nearest: "rotate(angle) or skewX(angle)",
    note: "3D rotation works in CLI, Node, and Rust raster output, and not in WebAssembly, SVG, or PDF. WebAssembly accepts 2D and 2D-equivalent 3D forms only.",
  },
  #[cfg(not(feature = "native-motion"))]
  UnsupportedHint {
    name: "perspective()",
    nearest: "2D transform functions",
    note: "3D perspective works in CLI, Node, and Rust raster output, and not in WebAssembly, SVG, or PDF. WebAssembly accepts 2D and 2D-equivalent 3D forms only.",
  },
  UnsupportedHint {
    name: "anchor()",
    nearest: "top / right / bottom / left with position: absolute",
    note: "CSS anchor positioning is not supported.",
  },
  UnsupportedHint {
    name: "image-set()",
    nearest: "url(...) or <img srcset>",
    note: "image-set() in CSS is not supported; HTML <img srcset sizes> is supported.",
  },
];

/// Builds the full CSS capability catalog from `takumi-core`'s own tables.
pub fn catalog() -> CssCatalog {
  let mut properties = Vec::with_capacity(PropertyId::NAMED.len());

  for &id in PropertyId::NAMED {
    if id.is_internal() {
      continue;
    }
    let name = match id {
      PropertyId::Longhand(longhand) => longhand.css_name(),
      PropertyId::Shorthand(shorthand) => shorthand.css_name(),
      PropertyId::All => "all",
      PropertyId::Ignored | PropertyId::Custom => continue,
    };
    let group = classify_group(id, name);
    let (kind, inherited, initial, note, example, sets, logical_ltr_rtl) = match id {
      PropertyId::Longhand(longhand) => {
        let logical = LonghandId::LOGICAL_LTR_RTL[longhand.index()]
          .map(|(ltr, rtl)| (ltr.css_name(), rtl.css_name()));
        (
          PropertyKind::Longhand,
          LonghandId::INHERITED[longhand.index()],
          Some(longhand.initial_css_value()),
          LonghandId::NOTES[longhand.index()],
          LonghandId::EXAMPLES[longhand.index()],
          Vec::new(),
          logical,
        )
      }
      PropertyId::Shorthand(shorthand) => {
        let target_ids: Vec<LonghandId> = id.target_longhands().iter().collect();
        let targets: Vec<&'static str> = target_ids
          .iter()
          .copied()
          .map(LonghandId::css_name)
          .collect();
        let inherited = !target_ids.is_empty()
          && target_ids
            .iter()
            .all(|longhand| LonghandId::INHERITED[longhand.index()]);
        // `box-align` writes `align-items`, whose default is no value of `box-align`.
        let initial = (target_ids.len() == 1)
          .then(|| target_ids[0].initial_css_value())
          .filter(|value| {
            let text = format!("{}: {value}", shorthand.css_name());
            let (block, _) =
              Warnings::collect(|warnings| StyleDeclarationBlock::parse_attribute(&text, warnings));
            !block.declarations.is_empty()
          });
        (
          PropertyKind::Shorthand,
          inherited,
          initial,
          ShorthandId::NOTES[shorthand as usize],
          ShorthandId::EXAMPLES[shorthand as usize],
          targets,
          None,
        )
      }
      PropertyId::All => (
        PropertyKind::All,
        false,
        None,
        Some("Resets every property except direction and unicode-bidi."),
        Some("all: unset"),
        Vec::new(),
        None,
      ),
      PropertyId::Ignored | PropertyId::Custom => continue,
    };

    let (expect, raw_tokens) = expect_info_for(id);
    let values = humanize_values(expect, raw_tokens);
    let mut aliases = Vec::new();
    for &(snake_alias, target) in PropertyId::ALIASES {
      if target == id {
        aliases.push(kebab_alias(snake_alias));
      }
    }

    properties.push(PropertyEntry {
      name,
      camel_name: kebab_to_camel(name),
      group: group.slug(),
      group_title: group.title(),
      kind,
      inherited,
      initial,
      values,
      tokens: raw_tokens.to_vec(),
      aliases,
      sets,
      logical_ltr_rtl,
      note,
      example,
    });
  }

  properties.sort_by(|a, b| {
    let ga = group_order(a.group);
    let gb = group_order(b.group);
    ga.cmp(&gb).then_with(|| a.name.cmp(b.name))
  });

  CssCatalog {
    engine_version: ENGINE_VERSION,
    properties,
    at_rules: AT_RULES.to_vec(),
    selectors: build_selectors(),
    units: build_units(),
    functions: build_functions(),
    unsupported_functions: UNSUPPORTED_FUNCTIONS.to_vec(),
    general_notes: vec![
      "Every property accepts initial, inherit, unset, revert, revert-layer, and revert-rule.",
      "Custom properties (--name) work with var(--name, fallback).",
      "Vendor prefixes (-webkit-, -moz-, -ms-, -o-) are stripped when matching a supported property.",
      "Write kebab-case in CSS and camelCase in JS style objects (e.g. boxShadow).",
      "box-sizing defaults to border-box (unlike browsers, which default to content-box).",
      "Only horizontal-tb writing mode is laid out; logical inline properties follow direction.",
    ],
  }
}

/// Suggests a concise hint for an unsupported CSS property (used by CLI warnings).
pub fn suggest_for_unsupported(name: &str) -> Option<String> {
  let normalized = normalize_query(name);
  if let Some(hint) = UNSUPPORTED_PROPERTIES
    .iter()
    .find(|item| item.name == normalized)
  {
    return Some(hint.nearest.to_owned());
  }
  let cat = catalog();
  closest_properties(&cat, &normalized, 1).into_iter().next()
}

/// Queries the catalog for a property, prefix, category, at-rule, selector, unit, or function.
pub fn lookup(cat: &CssCatalog, raw_query: &str) -> CssQueryResult {
  let trimmed = raw_query.trim();
  let normalized = normalize_query(trimmed);

  match normalized.as_str() {
    "at-rules" | "at-rule" | "atrules" | "@rules" | "@" => {
      return CssQueryResult::AtRules {
        query: trimmed.to_owned(),
        rules: cat.at_rules.clone(),
      };
    }
    "selectors" | "selector" | "pseudo" | "pseudo-classes" | "pseudo-elements" | ":" => {
      return CssQueryResult::Selectors {
        query: trimmed.to_owned(),
        selectors: cat.selectors.clone(),
      };
    }
    "units" | "unit" => {
      return CssQueryResult::Units {
        query: trimmed.to_owned(),
        units: cat.units.clone(),
      };
    }
    "functions" | "function" | "fn" | "funcs" => {
      return CssQueryResult::Functions {
        query: trimmed.to_owned(),
        functions: cat.functions.clone(),
        unsupported: cat.unsupported_functions.clone(),
      };
    }
    _ => {}
  }

  if trimmed.starts_with('@') {
    let matches: Vec<AtRuleEntry> = cat
      .at_rules
      .iter()
      .filter(|rule| rule.name == normalized || rule.name.starts_with(&normalized))
      .cloned()
      .collect();
    if !matches.is_empty() {
      return CssQueryResult::AtRules {
        query: trimmed.to_owned(),
        rules: matches,
      };
    }
    return CssQueryResult::Unsupported {
      query: trimmed.to_owned(),
      inert: false,
      nearest: None,
      note: Some("Unknown at-rule. Dropped when parsed. Run `takumi css at-rules` to list supported at-rules.".to_owned()),
      suggestions: Vec::new(),
    };
  }

  if trimmed.starts_with(':') {
    let needle = normalized.trim_end_matches("()");
    let matches: Vec<SelectorEntry> = cat
      .selectors
      .iter()
      .filter(|sel| {
        let lower = sel.name.to_ascii_lowercase();
        lower == normalized
          || lower.starts_with(&format!("{needle}("))
          || lower.split([',', ' ']).any(|part| {
            let clean = part.trim().trim_end_matches("()");
            clean == needle || (needle.starts_with(':') && clean == format!(":{needle}"))
          })
      })
      .cloned()
      .collect();
    if !matches.is_empty() {
      return CssQueryResult::Selectors {
        query: trimmed.to_owned(),
        selectors: matches,
      };
    }
    return CssQueryResult::Unsupported {
      query: trimmed.to_owned(),
      inert: false,
      nearest: None,
      note: Some("Parses without breaking the selector list, but never matches in a static render. Run `takumi css selectors` for supported selectors.".to_owned()),
      suggestions: Vec::new(),
    };
  }

  if let Some(prop) = cat.properties.iter().find(|p| p.name == normalized) {
    let prefix = format!("{}-", prop.name);
    let related: Vec<PropertyEntry> = cat
      .properties
      .iter()
      .filter(|p| p.name.starts_with(&prefix))
      .cloned()
      .collect();
    return CssQueryResult::Property {
      query: trimmed.to_owned(),
      matched_alias: None,
      property: Box::new(prop.clone()),
      related,
    };
  }
  if let Some(prop) = cat
    .properties
    .iter()
    .find(|p| p.aliases.iter().any(|alias| *alias == normalized))
  {
    return CssQueryResult::Property {
      query: trimmed.to_owned(),
      matched_alias: Some(normalized),
      property: Box::new(prop.clone()),
      related: Vec::new(),
    };
  }
  if let Some(stripped) = strip_vendor_prefix(&normalized)
    && let Some(prop) = cat
      .properties
      .iter()
      .find(|p| p.name == stripped || p.aliases.contains(&stripped))
  {
    return CssQueryResult::Property {
      query: trimmed.to_owned(),
      matched_alias: Some(normalized),
      property: Box::new(prop.clone()),
      related: Vec::new(),
    };
  }

  let fn_needle = trimmed.trim_end_matches("()");
  let fn_with_parens = format!("{fn_needle}()");
  if trimmed.ends_with("()") {
    let matched_groups: Vec<FunctionGroup> = cat
      .functions
      .iter()
      .filter(|g| {
        g.functions
          .iter()
          .any(|f| f.eq_ignore_ascii_case(&fn_with_parens))
      })
      .cloned()
      .collect();
    let matched_unsup: Vec<UnsupportedHint> = cat
      .unsupported_functions
      .iter()
      .filter(|h| h.name.eq_ignore_ascii_case(&fn_with_parens))
      .cloned()
      .collect();
    if !matched_groups.is_empty() || !matched_unsup.is_empty() {
      return CssQueryResult::Functions {
        query: trimmed.to_owned(),
        functions: matched_groups,
        unsupported: matched_unsup,
      };
    }
  }

  if let Some(group) = CssGroupId::ALL
    .iter()
    .find(|g| g.slug() == normalized || g.title().eq_ignore_ascii_case(trimmed))
  {
    let matches: Vec<PropertyEntry> = cat
      .properties
      .iter()
      .filter(|p| p.group == group.slug())
      .cloned()
      .collect();
    return CssQueryResult::Properties {
      query: trimmed.to_owned(),
      matches,
    };
  }

  if let Some(hint) = UNSUPPORTED_PROPERTIES.iter().find(|h| h.name == normalized) {
    return CssQueryResult::Unsupported {
      query: trimmed.to_owned(),
      inert: is_inert_property(&normalized),
      nearest: Some(hint.nearest.to_owned()),
      note: Some(hint.note.to_owned()),
      suggestions: closest_properties(cat, &normalized, 3),
    };
  }

  let prefix_matches: Vec<PropertyEntry> = cat
    .properties
    .iter()
    .filter(|p| {
      p.name.starts_with(&normalized)
        || p.aliases.iter().any(|alias| alias.starts_with(&normalized))
    })
    .cloned()
    .collect();
  if !prefix_matches.is_empty() {
    return CssQueryResult::Properties {
      query: trimmed.to_owned(),
      matches: prefix_matches,
    };
  }

  let matched_units: Vec<UnitGroup> = cat
    .units
    .iter()
    .filter(|u| {
      u.units
        .iter()
        .any(|unit| unit.eq_ignore_ascii_case(&normalized))
    })
    .cloned()
    .collect();
  if !matched_units.is_empty() {
    return CssQueryResult::Units {
      query: trimmed.to_owned(),
      units: matched_units,
    };
  }

  let matched_fn_groups: Vec<FunctionGroup> = cat
    .functions
    .iter()
    .filter(|g| {
      g.functions
        .iter()
        .any(|f| f.eq_ignore_ascii_case(&fn_with_parens))
    })
    .cloned()
    .collect();
  let matched_fn_unsup: Vec<UnsupportedHint> = cat
    .unsupported_functions
    .iter()
    .filter(|h| h.name.eq_ignore_ascii_case(&fn_with_parens))
    .cloned()
    .collect();
  if !matched_fn_groups.is_empty() || !matched_fn_unsup.is_empty() {
    return CssQueryResult::Functions {
      query: trimmed.to_owned(),
      functions: matched_fn_groups,
      unsupported: matched_fn_unsup,
    };
  }

  if normalized.len() >= 3 {
    let sub_matches: Vec<PropertyEntry> = cat
      .properties
      .iter()
      .filter(|p| p.name.contains(&normalized))
      .cloned()
      .collect();
    if !sub_matches.is_empty() {
      return CssQueryResult::Properties {
        query: trimmed.to_owned(),
        matches: sub_matches,
      };
    }
  }

  if is_inert_property(&normalized) {
    return CssQueryResult::Unsupported {
      query: trimmed.to_owned(),
      inert: true,
      nearest: None,
      note: Some(
        "Ignored silently with no warning because it has no effect in a static render.".to_owned(),
      ),
      suggestions: closest_properties(cat, &normalized, 3),
    };
  }

  CssQueryResult::Unsupported {
    query: trimmed.to_owned(),
    inert: false,
    nearest: None,
    note: Some("Not supported by Takumi.".to_owned()),
    suggestions: closest_properties(cat, &normalized, 3),
  }
}

fn expect_info_for(id: PropertyId) -> (CssExpectedMessage, &'static [&'static str]) {
  match id {
    PropertyId::Longhand(longhand) => LonghandId::EXPECT_INFO[longhand.index()],
    PropertyId::Shorthand(shorthand) => ShorthandId::EXPECT_INFO[shorthand as usize],
    PropertyId::All => (
      CssExpectedMessage::OneValue,
      &[
        "initial",
        "inherit",
        "unset",
        "revert",
        "revert-layer",
        "revert-rule",
      ],
    ),
    PropertyId::Ignored | PropertyId::Custom => (CssExpectedMessage::OneValue, &[]),
  }
}

fn humanize_values(expect: CssExpectedMessage, raw_tokens: &[&'static str]) -> String {
  let mut parts: Vec<String> = Vec::new();
  let mut seen: BTreeSet<String> = BTreeSet::new();

  let mut push_unique = |text: String| {
    if !text.is_empty() && seen.insert(text.clone()) {
      parts.push(text);
    }
  };

  if expect == CssExpectedMessage::BorderRadius {
    return "1 to 4 lengths like 12px or 50%, optionally / and 1 to 4 vertical lengths".to_owned();
  }

  if expect == CssExpectedMessage::ValueOrNone {
    push_unique("none".to_owned());
  }

  for &token in raw_tokens {
    if token.starts_with("-webkit-")
      || token.starts_with("-moz-")
      || token.starts_with("-ms-")
      || token.starts_with("-o-")
      || token.starts_with("-internal-")
    {
      continue;
    }
    push_unique(humanize_token(token));
  }

  let joined = parts.join(", ");
  match expect {
    CssExpectedMessage::OneOrTwoValues => format!("1 or 2 values: {joined}"),
    CssExpectedMessage::OneToFourValues => format!("1 to 4 values: {joined}"),
    _ => joined,
  }
}

fn humanize_token(token: &str) -> String {
  match token {
    "<length>" => "lengths like 10px".to_owned(),
    "<length-percentage>" => "lengths like 10px or 50%".to_owned(),
    "<color>" => "colours".to_owned(),
    "<number>" => "numbers".to_owned(),
    "<integer>" => "whole numbers".to_owned(),
    "<percentage>" => "percentages like 50%".to_owned(),
    "<angle>" => "angles like 45deg".to_owned(),
    "<time>" => "times like 300ms".to_owned(),
    "<string>" => "quoted text".to_owned(),
    "<ident>" | "<custom-ident>" => "a name".to_owned(),
    "<url>" | "<url()>" => "url(...)".to_owned(),
    "<image>" => "url(...) or gradients".to_owned(),
    "<position>" => "positions like center or 50% 0".to_owned(),
    "<line-names>" => "[line-name]".to_owned(),
    "<track-size>" => "track sizes like 1fr or 100px".to_owned(),
    "<font-size> <font-family>" => "size and font family".to_owned(),
    "<text-box-trim>" => "trim-start, trim-end, trim-both".to_owned(),
    "<text-box-edge>" => "text/cap/ex pairs".to_owned(),
    "<coord-box>" => {
      "border-box, padding-box, content-box, fill-box, stroke-box, view-box".to_owned()
    }
    "<text-wrap-mode>" => "wrap, nowrap".to_owned(),
    "<text-wrap-style>" => "auto, balance, pretty".to_owned(),
    "<transform-function>" => TRANSFORM_FUNCTIONS.join(", "),
    other => {
      if let Some(inner) = other.strip_prefix('<').and_then(|s| s.strip_suffix('>')) {
        inner.to_owned()
      } else {
        other.to_owned()
      }
    }
  }
}

fn classify_group(id: PropertyId, name: &str) -> CssGroupId {
  if matches!(name, "transform" | "transform-origin") {
    return CssGroupId::Effects;
  }

  if let PropertyId::Longhand(longhand) = id
    && let Some(group_name) = LonghandId::GROUP_NAMES[longhand.index()]
    && group_name.starts_with("svg_")
  {
    return CssGroupId::Svg;
  }

  if matches!(
    name,
    "marker"
      | "paint-order"
      | "vector-effect"
      | "shape-rendering"
      | "color-interpolation"
      | "color-interpolation-filters"
      | "mask-type"
      | "d"
      | "x"
      | "y"
      | "cx"
      | "cy"
      | "r"
      | "rx"
      | "ry"
      | "text-anchor"
      | "dominant-baseline"
      | "alignment-baseline"
      | "baseline-shift"
      | "stroke-linejoin"
  ) || name.starts_with("fill")
    || name.starts_with("stroke")
    || name.starts_with("stop-")
    || name.starts_with("flood-")
    || name.starts_with("lighting-")
  {
    return CssGroupId::Svg;
  }

  if name.starts_with("grid") {
    return CssGroupId::Grid;
  }

  if name.starts_with("flex")
    || name.starts_with("justify-")
    || name.starts_with("align-")
    || name.starts_with("place-")
    || name.starts_with("-webkit-box-")
    || matches!(name, "box-orient" | "box-pack" | "box-align" | "order")
  {
    return CssGroupId::Flexbox;
  }

  if name.starts_with("animation") || name.starts_with("transition") {
    return CssGroupId::Animation;
  }

  if name.starts_with("break-")
    || name.starts_with("page")
    || matches!(name, "box-decoration-break" | "widows" | "orphans")
  {
    return CssGroupId::Fragmentation;
  }

  if name.starts_with("background") || name.starts_with("mask") {
    return CssGroupId::Background;
  }

  if (name.starts_with("border") && !matches!(name, "border-collapse" | "border-spacing"))
    || name.starts_with("corner-")
    || name.starts_with("outline")
  {
    return CssGroupId::Border;
  }

  if name.starts_with("padding")
    || name.starts_with("margin")
    || name.starts_with("inset")
    || matches!(
      name,
      "top" | "right" | "bottom" | "left" | "gap" | "row-gap" | "column-gap"
    )
  {
    return CssGroupId::Spacing;
  }

  if matches!(
    name,
    "width"
      | "height"
      | "min-width"
      | "min-height"
      | "max-width"
      | "max-height"
      | "inline-size"
      | "block-size"
      | "min-inline-size"
      | "min-block-size"
      | "max-inline-size"
      | "max-block-size"
      | "aspect-ratio"
  ) {
    return CssGroupId::Sizing;
  }

  if matches!(
    name,
    "box-shadow"
      | "opacity"
      | "filter"
      | "backdrop-filter"
      | "mix-blend-mode"
      | "isolation"
      | "transform"
      | "transform-origin"
      | "transform-style"
      | "perspective"
      | "perspective-origin"
      | "backface-visibility"
      | "rotate"
      | "scale"
      | "translate"
      | "clip"
      | "clip-path"
      | "clip-rule"
      | "image-rendering"
  ) || name.starts_with("offset")
  {
    return CssGroupId::Effects;
  }

  if name == "color"
    || name.starts_with("font")
    || name.starts_with("text-")
    || name.starts_with("line-")
    || name.starts_with("letter-")
    || name.starts_with("word-")
    || name.starts_with("white-space")
    || name.starts_with("hyphen")
    || name.starts_with("-webkit-text-")
    || matches!(
      name,
      "-webkit-line-clamp"
        | "tab-size"
        | "vertical-align"
        | "baseline-source"
        | "overflow-wrap"
        | "max-lines"
        | "block-ellipsis"
        | "continue"
    )
  {
    return CssGroupId::Typography;
  }

  CssGroupId::Layout
}

fn group_order(slug: &str) -> usize {
  CssGroupId::ALL
    .iter()
    .position(|g| g.slug() == slug)
    .unwrap_or(CssGroupId::ALL.len())
}

fn build_selectors() -> Vec<SelectorEntry> {
  let form_states = FormState::NAMES
    .iter()
    .map(|&(state, _)| format!(":{state}"))
    .collect::<Vec<_>>()
    .join(", ");

  vec![
    SelectorEntry {
      name: "type, .class, #id, *, [attr]".to_owned(),
      category: "basic",
      supported: true,
      note: "All basic selectors and attribute matchers (=, ~=, |=, ^=, $=, *=, i/s flags).",
    },
    SelectorEntry {
      name: "A B, A > B, A + B, A ~ B, &".to_owned(),
      category: "combinators",
      supported: true,
      note: "Descendant, child, next-sibling, subsequent-sibling, and CSS nesting (&).",
    },
    SelectorEntry {
      name: ":is(), :where(), :not(), :has()".to_owned(),
      category: "pseudo-classes",
      supported: true,
      note: "Full selector lists and relative selectors in :has().",
    },
    SelectorEntry {
      name: ":nth-child(An+B of S), :nth-last-child(), :nth-of-type(), :nth-last-of-type()".to_owned(),
      category: "pseudo-classes",
      supported: true,
      note: "`:nth-child()` and `:nth-last-child()` take `of <selector>`.",
    },
    SelectorEntry {
      name: ":first-child, :last-child, :only-child, :first-of-type, :last-of-type, :only-of-type, :empty, :root".to_owned(),
      category: "pseudo-classes",
      supported: true,
      note: "Match by position in the tree.",
    },
    SelectorEntry {
      name: ":lang(), :dir(), :scope".to_owned(),
      category: "pseudo-classes",
      supported: true,
      note: ":lang() matches inherited lang attributes; :dir(ltr|rtl) matches text direction; :scope matches inside @scope.",
    },
    SelectorEntry {
      name: form_states,
      category: "form-states",
      supported: true,
      note: "Match the attributes in the HTML.",
    },
    SelectorEntry {
      name: "::before, ::after".to_owned(),
      category: "pseudo-elements",
      supported: true,
      note: "Generated boxes styled via `content`.",
    },
    SelectorEntry {
      name: ":hover, :focus, :active, :visited, :focus-within, :focus-visible".to_owned(),
      category: "unsupported",
      supported: false,
      note: "Parsed without breaking selector lists, but never match in a static render.",
    },
    SelectorEntry {
      name: "::first-line, ::first-letter, ::placeholder, ::marker, ::selection".to_owned(),
      category: "unsupported",
      supported: false,
      note: "Parsed without breaking selector lists, but never match.",
    },
  ]
}

fn build_units() -> Vec<UnitGroup> {
  let length_set: BTreeSet<&'static str> = Unit::LENGTH_UNITS.iter().copied().collect();
  let dim_set: BTreeSet<&'static str> = Unit::DIMENSION_UNITS.iter().copied().collect();

  let pick = |set: &BTreeSet<&'static str>, candidates: &[&'static str]| -> Vec<&'static str> {
    candidates
      .iter()
      .copied()
      .filter(|u| set.contains(u))
      .collect()
  };

  vec![
    UnitGroup {
      category: "Absolute lengths",
      units: pick(&length_set, &["px", "cm", "mm", "q", "in", "pt", "pc"]),
      note: "Fixed physical and CSS pixel lengths (1in = 96px).",
    },
    UnitGroup {
      category: "Font-relative lengths",
      units: pick(
        &length_set,
        &["em", "rem", "ex", "cap", "rcap", "ch", "lh", "rlh"],
      ),
      note: "em follows the element font-size (or parent inside font-size); ex, cap, and ch follow the active font. rem, rcap, and rlh follow <html> (16px when rendering a node tree with no <html>; Rust Viewport::with_font_size changes it).",
    },
    UnitGroup {
      category: "Viewport lengths",
      units: pick(
        &length_set,
        &[
          "vw", "vh", "vi", "vb", "vmin", "vmax", "svw", "svh", "svi", "svb", "svmin", "svmax",
          "lvw", "lvh", "lvi", "lvb", "lvmin", "lvmax", "dvw", "dvh", "dvi", "dvb", "dvmin",
          "dvmax",
        ],
      ),
      note: "Relative to the render viewport; small, large, and dynamic variants all use the render viewport.",
    },
    UnitGroup {
      category: "Container lengths",
      units: pick(&length_set, &["cqw", "cqh", "cqi", "cqb", "cqmin", "cqmax"]),
      note: "Relative to the nearest ancestor with container-type: size or inline-size.",
    },
    UnitGroup {
      category: "Percentages",
      units: vec!["%"],
      note: "Relative to the containing block or reference value for the property.",
    },
    UnitGroup {
      category: "Angles",
      units: pick(&dim_set, &["deg", "rad", "grad", "turn"]),
      note: "Used in gradients, transforms, hue-rotate(), and @property <angle>.",
    },
    UnitGroup {
      category: "Times",
      units: pick(&dim_set, &["s", "ms"]),
      note: "Used in animation-duration and animation-delay.",
    },
    UnitGroup {
      category: "Resolutions & frequencies",
      units: pick(&dim_set, &["dppx", "x", "dpi", "dpcm", "hz", "khz"]),
      note: "dppx, x, dpi, and dpcm work in @media (resolution: ...).",
    },
  ]
}

fn build_functions() -> Vec<FunctionGroup> {
  let math_fns: Vec<String> = MATH_FUNCTIONS.iter().map(|f| format!("{f}()")).collect();

  vec![
    FunctionGroup {
      category: "Variables",
      functions: vec!["var()".to_owned()],
      note: "Custom property substitution with optional fallback; env() is not supported.",
    },
    FunctionGroup {
      category: "Math",
      functions: math_fns,
      note: "Nest functions in any order across lengths, numbers, angles, times, and resolutions; constants e, pi, infinity, -infinity, NaN. Dividing two values of one type yields a number (e.g. calc(1px * atan2(1, 1) / 1deg) is 45px); round() takes a rounding strategy; number and angle contexts only accept absolute lengths.",
    },
    FunctionGroup {
      category: "Colour",
      functions: [
        "rgb()",
        "rgba()",
        "hsl()",
        "hsla()",
        "hwb()",
        "lab()",
        "lch()",
        "oklab()",
        "oklch()",
        "color()",
        "color-mix()",
        "light-dark()",
      ]
      .into_iter()
      .map(str::to_owned)
      .collect(),
      note: "Full CSS Color 4/5 spaces and mixing; light-dark() follows color-scheme.",
    },
    FunctionGroup {
      category: "Gradients & images",
      functions: [
        "linear-gradient()",
        "radial-gradient()",
        "conic-gradient()",
        "repeating-linear-gradient()",
        "repeating-radial-gradient()",
        "repeating-conic-gradient()",
        "url()",
      ]
      .into_iter()
      .map(str::to_owned)
      .collect(),
      note: "Used in background-image, mask-image, list-style-image, and content.",
    },
    FunctionGroup {
      category: "Transforms",
      functions: TRANSFORM_FUNCTIONS
        .iter()
        .copied()
        .map(str::to_owned)
        .collect(),
      #[cfg(feature = "native-motion")]
      note: "All 2D functions plus 3D perspective forms (translate3d, translateZ, scale3d, scaleZ, rotateX, rotateY, rotateZ, rotate3d, perspective, matrix3d) in CLI, Node, and Rust raster output. Not supported in WebAssembly (2D-equivalent forms only), SVG, or PDF (2D affine fallback with a warning).",
      #[cfg(not(feature = "native-motion"))]
      note: "All 2D functions plus 2D-equivalent 3D forms: translate3d(x, y, 0), translateZ(0), scale3d(x, y, z), rotateZ(angle), and 2D-equivalent matrix3d(). Real 3D perspective transforms work in CLI, Node, and Rust raster output, and not in WebAssembly, SVG, or PDF.",
    },
    FunctionGroup {
      category: "Filters",
      functions: [
        "blur()",
        "brightness()",
        "contrast()",
        "drop-shadow()",
        "grayscale()",
        "hue-rotate()",
        "invert()",
        "opacity()",
        "saturate()",
        "sepia()",
        "url()",
      ]
      .into_iter()
      .map(str::to_owned)
      .collect(),
      note: "Used in filter and backdrop-filter.",
    },
    FunctionGroup {
      category: "Shapes & corners",
      functions: [
        "inset()",
        "circle()",
        "ellipse()",
        "polygon()",
        "path()",
        "ray()",
        "superellipse()",
      ]
      .into_iter()
      .map(str::to_owned)
      .collect(),
      note: "Basic shapes for clip-path and offset-path; superellipse() for corner-shape.",
    },
    FunctionGroup {
      category: "Grid & timing",
      functions: [
        "repeat()",
        "minmax()",
        "fit-content()",
        "cubic-bezier()",
        "steps()",
        "linear()",
      ]
      .into_iter()
      .map(str::to_owned)
      .collect(),
      note: "Grid track helpers and animation easing functions.",
    },
    FunctionGroup {
      category: "Generated content",
      functions: ["attr()", "counter()", "counters()"]
        .into_iter()
        .map(str::to_owned)
        .collect(),
      note: "attr(), counter(), and counters() work inside the content property only.",
    },
  ]
}

fn kebab_alias(snake: &'static str) -> &'static str {
  match snake {
    "grid_gap" => "grid-gap",
    "grid_column_gap" => "grid-column-gap",
    "grid_row_gap" => "grid-row-gap",
    "word_wrap" => "word-wrap",
    "page_break_before" => "page-break-before",
    "page_break_after" => "page-break-after",
    "page_break_inside" => "page-break-inside",
    other => other,
  }
}

fn normalize_query(raw: &str) -> String {
  let trimmed = raw.trim();
  if trimmed.starts_with('@') || trimmed.starts_with(':') {
    return trimmed.to_ascii_lowercase();
  }
  let mut out = String::with_capacity(trimmed.len() + 4);
  for (idx, ch) in trimmed.chars().enumerate() {
    if ch == '_' {
      out.push('-');
    } else if ch.is_ascii_uppercase() {
      if idx > 0
        || trimmed.starts_with("Webkit")
        || trimmed.starts_with("Moz")
        || trimmed.starts_with("Ms")
        || trimmed.starts_with("O")
      {
        out.push('-');
      }
      out.push(ch.to_ascii_lowercase());
    } else {
      out.push(ch.to_ascii_lowercase());
    }
  }
  out
}

fn strip_vendor_prefix(name: &str) -> Option<&str> {
  for prefix in ["-webkit-", "-moz-", "-ms-", "-o-"] {
    if let Some(rest) = name.strip_prefix(prefix) {
      return Some(rest);
    }
  }
  None
}

fn kebab_to_camel(kebab: &str) -> String {
  let mut out = String::with_capacity(kebab.len());
  let mut upper_next = false;
  for ch in kebab.chars() {
    if ch == '-' {
      upper_next = true;
    } else if upper_next {
      out.push(ch.to_ascii_uppercase());
      upper_next = false;
    } else {
      out.push(ch);
    }
  }
  out
}

fn closest_properties(cat: &CssCatalog, needle: &str, limit: usize) -> Vec<String> {
  let mut scored: Vec<(usize, &'static str)> = cat
    .properties
    .iter()
    .filter_map(|p| {
      let dist = levenshtein(needle, p.name);
      let max_dist = (needle.len() / 3).clamp(2, 4);
      if dist <= max_dist {
        Some((dist, p.name))
      } else {
        None
      }
    })
    .collect();
  scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
  scored
    .into_iter()
    .take(limit)
    .map(|(_, name)| name.to_owned())
    .collect()
}

fn levenshtein(a: &str, b: &str) -> usize {
  let a = a.as_bytes();
  let b = b.as_bytes();
  if a.is_empty() {
    return b.len();
  }
  if b.is_empty() {
    return a.len();
  }
  let mut prev: Vec<usize> = (0..=b.len()).collect();
  let mut curr = vec![0; b.len() + 1];
  for (i, &ac) in a.iter().enumerate() {
    curr[0] = i + 1;
    for (j, &bc) in b.iter().enumerate() {
      let cost = usize::from(ac != bc);
      curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
    }
    std::mem::swap(&mut prev, &mut curr);
  }
  prev[b.len()]
}

#[cfg(test)]
mod tests {
  use cssparser::Parser;
  use selectors::parser::{Component, ParseRelative, SelectorList};

  use super::*;
  use crate::style::{
    StyleSheet,
    rules::selector::{PseudoClass, PseudoElement, TakumiSelectorParser},
  };

  #[test]
  fn catalog_covers_every_named_property_and_unit() {
    let cat = catalog();
    assert_eq!(
      cat.properties.len(),
      PropertyId::NAMED
        .iter()
        .filter(|id| !id.is_internal())
        .count()
    );

    for prop in &cat.properties {
      assert!(!prop.values.is_empty(), "empty values for {}", prop.name);
      assert!(!prop.group.is_empty(), "empty group for {}", prop.name);
      if prop.kind == PropertyKind::Longhand {
        let initial = prop
          .initial
          .as_deref()
          .unwrap_or_else(|| panic!("missing initial for {}", prop.name));
        assert!(!initial.is_empty(), "empty initial for {}", prop.name);
      }
    }

    let listed_units: BTreeSet<&str> = cat
      .units
      .iter()
      .flat_map(|g| g.units.iter().copied())
      .collect();
    for &unit in Unit::LENGTH_UNITS {
      assert!(listed_units.contains(unit), "missing length unit {unit}");
    }
    for &unit in Unit::DIMENSION_UNITS {
      assert!(listed_units.contains(unit), "missing dimension unit {unit}");
    }

    let listed_fns: BTreeSet<String> = cat
      .functions
      .iter()
      .flat_map(|g| g.functions.iter().cloned())
      .collect();
    for &func in MATH_FUNCTIONS {
      let with_parens = format!("{func}()");
      assert!(
        listed_fns.contains(&with_parens),
        "missing math function {with_parens}"
      );
    }
  }

  #[test]
  fn catalog_initial_values_match_engine_defaults() {
    let cat = catalog();
    let find = |name: &str| {
      cat
        .properties
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("missing {name}"))
    };

    assert_eq!(find("box-sizing").initial.as_deref(), Some("border-box"));
    assert_eq!(find("box-shadow").initial.as_deref(), Some("none"));
    assert_eq!(find("flex-basis").initial.as_deref(), Some("auto"));
    assert_eq!(find("flex-grow").initial.as_deref(), Some("0"));
    assert_eq!(find("flex-shrink").initial.as_deref(), Some("1"));
    assert!(find("color").inherited);
    assert!(!find("box-shadow").inherited);
    assert_eq!(find("block-size").sets, vec!["height"]);
    assert_eq!(find("block-size").initial.as_deref(), Some("auto"));
    assert_eq!(find("overflow-block").sets, vec!["overflow-y"]);
    assert_eq!(find("overflow-block").initial.as_deref(), Some("visible"));
    assert_eq!(
      find("padding-inline-start").logical_ltr_rtl,
      Some(("padding-left", "padding-right"))
    );
    assert_eq!(find("padding-inline-start").initial.as_deref(), Some("0px"));
    assert!(!find("display").values.contains("-webkit-flex"));
    assert!(find("text-wrap").values.contains("balance"));
    assert!(find("transform").values.contains("translate()"));
    let form_rows: Vec<_> = cat
      .selectors
      .iter()
      .filter(|s| s.category == "form-states")
      .collect();
    assert_eq!(form_rows.len(), 1);
    assert!(form_rows[0].name.contains(":checked"));
    assert!(form_rows[0].name.contains(":disabled"));
  }

  #[test]
  fn lookup_handles_properties_aliases_prefixes_and_unsupported() {
    let cat = catalog();

    assert!(matches!(
      lookup(&cat, "box-shadow"),
      CssQueryResult::Property { property, related, .. }
        if property.name == "box-shadow" && related.is_empty()
    ));
    assert!(matches!(
      lookup(&cat, "boxShadow"),
      CssQueryResult::Property { property, .. } if property.name == "box-shadow"
    ));
    assert!(matches!(
      lookup(&cat, "grid-gap"),
      CssQueryResult::Property { property, matched_alias: Some(_), .. } if property.name == "gap"
    ));
    assert!(matches!(
      lookup(&cat, "grid"),
      CssQueryResult::Property { property, related, .. }
        if property.name == "grid" && related.len() >= 10
    ));
    assert!(matches!(
      lookup(&cat, "backdrop-blur"),
      CssQueryResult::Unsupported { nearest: Some(ref n), .. } if n.contains("backdrop-filter")
    ));
    assert!(matches!(
      lookup(&cat, "scroll-behavior"),
      CssQueryResult::Unsupported { inert: true, .. }
    ));
    #[cfg(feature = "animation")]
    {
      assert!(matches!(
        lookup(&cat, "transition"),
        CssQueryResult::Property { property, .. } if property.name == "transition"
      ));
      assert!(matches!(
        lookup(&cat, "@starting-style"),
        CssQueryResult::AtRules { rules, .. } if rules.len() == 1 && rules[0].supported
      ));
    }
    assert!(matches!(
      lookup(&cat, "@page"),
      CssQueryResult::AtRules { rules, .. } if rules.len() == 1 && rules[0].supported
    ));
    assert!(matches!(
      lookup(&cat, ":nth-child"),
      CssQueryResult::Selectors { selectors, .. } if !selectors.is_empty() && selectors[0].supported
    ));
    assert!(matches!(
      lookup(&cat, "dvh"),
      CssQueryResult::Units { units, .. } if !units.is_empty()
    ));
    assert!(matches!(
      lookup(&cat, "env()"),
      CssQueryResult::Functions { unsupported, .. } if unsupported.len() == 1
    ));
    assert!(matches!(
      lookup(&cat, "colr"),
      CssQueryResult::Unsupported { suggestions, .. } if suggestions.contains(&"color".to_owned())
    ));
  }

  #[test]
  fn unsupported_properties_are_rejected_by_parser() {
    let known: BTreeSet<&str> = PropertyId::NAMED
      .iter()
      .filter_map(|&id| match id {
        PropertyId::Longhand(longhand) => Some(longhand.css_name()),
        PropertyId::Shorthand(shorthand) => Some(shorthand.css_name()),
        PropertyId::All => Some("all"),
        PropertyId::Ignored | PropertyId::Custom => None,
      })
      .collect();

    for entry in UNSUPPORTED_PROPERTIES {
      assert!(
        !known.contains(entry.name),
        "UNSUPPORTED_PROPERTIES entry `{}` is now in PropertyId::NAMED; remove or update the catalog",
        entry.name
      );

      let sample = match entry.name {
        "backdrop-blur" => "12px",
        "text-stroke" => "2px #000",
        "text-stroke-width" => "2px",
        "text-stroke-color" => "#000",
        "writing-mode" => "vertical-rl",
        "text-orientation" => "upright",
        "columns" => "2 200px",
        "column-count" => "2",
        "column-width" => "200px",
        "column-rule" => "1px solid #000",
        "perspective" => "500px",
        "transform-style" => "preserve-3d",
        "backface-visibility" => "hidden",
        "transition" => "opacity 200ms ease",
        "transition-property" => "opacity",
        "transition-duration" => "200ms",
        "transition-timing-function" => "ease-in-out",
        "transition-delay" => "50ms",
        "shape-outside" => "circle(50%)",
        "box-reflect" => "below 4px",
        "background-attachment" => "fixed",
        "anchor-name" => "--trigger",
        "position-anchor" => "--trigger",
        other => {
          panic!("add a realistic CSS sample value for UNSUPPORTED_PROPERTIES entry `{other}`")
        }
      };

      let decl = format!("{}: {sample}", entry.name);
      let (block, emitted) =
        Warnings::collect(|warnings| StyleDeclarationBlock::parse_attribute(&decl, warnings));

      assert!(
        block.declarations.is_empty(),
        "UNSUPPORTED_PROPERTIES entry `{}` was accepted by the parser for `{decl}`",
        entry.name
      );
      if is_inert_property(entry.name) {
        assert!(
          emitted.is_empty(),
          "inert property `{}` should not emit a warning, got {emitted:?}",
          entry.name
        );
      } else {
        assert!(
          !emitted.is_empty(),
          "non-inert unsupported property `{}` should emit a warning for `{decl}`",
          entry.name
        );
      }
    }
  }

  #[test]
  fn unsupported_functions_and_partial_limits_are_rejected_by_parser() {
    for entry in UNSUPPORTED_FUNCTIONS {
      let decl = match entry.name {
        "env()" => "padding-top: env(safe-area-inset-top, 16px)",
        "rotate3d()" => "transform: rotate3d(1, 0, 0, 45deg)",
        "rotatex()" => "transform: rotateX(45deg)",
        "rotatey()" => "transform: rotateY(45deg)",
        "perspective()" => "transform: perspective(500px)",
        "anchor()" => "top: anchor(bottom)",
        "image-set()" => "background-image: image-set(url(\"a.png\") 1x)",
        other => {
          panic!("add a realistic CSS declaration for UNSUPPORTED_FUNCTIONS entry `{other}`")
        }
      };

      let (block, emitted) =
        Warnings::collect(|warnings| StyleDeclarationBlock::parse_attribute(decl, warnings));
      assert!(
        block.declarations.is_empty(),
        "UNSUPPORTED_FUNCTIONS entry `{}` was accepted by the parser for `{decl}`",
        entry.name
      );
      assert!(
        !emitted.is_empty(),
        "UNSUPPORTED_FUNCTIONS entry `{}` should emit a parse warning for `{decl}`",
        entry.name
      );
    }

    // Documented partial limits that must remain rejected unless the catalog notes are updated.
    for decl in [
      "contain: size",
      "contain: inline-size",
      "contain: strict",
      "transform: translate3d(10px, 20px, 10%)",
    ] {
      let (block, _) =
        Warnings::collect(|warnings| StyleDeclarationBlock::parse_attribute(decl, warnings));
      assert!(
        block.declarations.is_empty(),
        "documented partial limit `{decl}` is now accepted; update catalog notes and this test"
      );
    }
    #[cfg(not(feature = "native-motion"))]
    for decl in [
      "transform: translate3d(10px, 20px, 5px)",
      "transform: translateZ(5px)",
      "transform: matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 5, 1)",
      "transform: matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0.01, 0, 0, 0, 1)",
    ] {
      let (block, _) =
        Warnings::collect(|warnings| StyleDeclarationBlock::parse_attribute(decl, warnings));
      assert!(
        block.declarations.is_empty(),
        "documented partial limit `{decl}` is now accepted; update catalog notes and this test"
      );
    }
    #[cfg(feature = "native-motion")]
    for decl in [
      "transform: translate3d(10px, 20px, 5px)",
      "transform: translateZ(5px)",
      "transform: scaleZ(0.5)",
      "transform: rotateX(45deg)",
      "transform: rotateY(45deg)",
      "transform: rotate3d(1, 0, 0, 45deg)",
      "transform: perspective(500px)",
      "transform: matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, -0.002, 0, 0, 5, 1)",
      "perspective: 500px",
      "perspective-origin: 50% 40%",
      "backface-visibility: hidden",
      "transform-style: flat",
      "transform-origin: 10px 20px -10px",
    ] {
      let (block, emitted) =
        Warnings::collect(|warnings| StyleDeclarationBlock::parse_attribute(decl, warnings));
      assert!(
        !block.declarations.is_empty() && emitted.is_empty(),
        "expected native-motion 3D declaration `{decl}` to parse cleanly, got warnings {emitted:?}"
      );
    }

    // 2D-equivalent 3D transform forms, 3-arg scale, and clip must parse cleanly.
    for decl in [
      "transform: translate3d(10px, 20px, 0)",
      "transform: translate3d(10px, 20px, 0px)",
      "transform: translateZ(0)",
      "transform: scale3d(2, 3, 1)",
      "transform: rotateZ(45deg)",
      "transform: matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 10, 20, 0, 1)",
      "scale: 2 3 1",
      "clip: rect(0px, 100px, 50px, 0px)",
      "clip: auto",
    ] {
      let (block, emitted) =
        Warnings::collect(|warnings| StyleDeclarationBlock::parse_attribute(decl, warnings));
      assert!(
        !block.declarations.is_empty() && emitted.is_empty(),
        "expected `{decl}` to parse cleanly, got {} declarations and warnings {emitted:?}",
        block.declarations.len()
      );
    }
  }

  #[test]
  fn supported_property_examples_are_accepted_by_parser() {
    let cat = catalog();
    let mut checked = 0usize;

    for prop in &cat.properties {
      let Some(example) = prop.example else {
        continue;
      };
      let (block, emitted) =
        Warnings::collect(|warnings| StyleDeclarationBlock::parse_attribute(example, warnings));
      assert!(
        !block.declarations.is_empty() && emitted.is_empty(),
        "catalog example for `{}` (`{example}`) failed to parse cleanly: {} declarations, warnings {emitted:?}",
        prop.name,
        block.declarations.len()
      );
      checked += 1;
    }

    assert!(
      checked >= 40,
      "expected at least 40 property examples, checked {checked}"
    );
  }

  #[test]
  fn initial_values_are_accepted_by_parser() {
    let rejected: Vec<String> = catalog()
      .properties
      .iter()
      .filter_map(|prop| Some(format!("{}: {}", prop.name, prop.initial.as_ref()?)))
      .filter(|text| {
        let (block, emitted) =
          Warnings::collect(|warnings| StyleDeclarationBlock::parse_attribute(text, warnings));
        block.declarations.is_empty() || !emitted.is_empty()
      })
      .collect();
    assert!(rejected.is_empty(), "{rejected:#?}");
  }

  #[test]
  fn lookup_takes_every_spelling_the_engine_takes() {
    let cat = catalog();
    for (query, name) in [
      ("-webkit-word-wrap", "overflow-wrap"),
      ("WebkitBoxShadow", "box-shadow"),
    ] {
      assert!(matches!(
        lookup(&cat, query),
        CssQueryResult::Property { property, .. } if property.name == name
      ));
    }
    for query in ["translateX()", "translatex()", "rotateZ()"] {
      assert!(matches!(
        lookup(&cat, query),
        CssQueryResult::Functions { functions, .. } if !functions.is_empty()
      ));
    }
    for query in [":first-child", ":root", ":nth-child"] {
      assert!(matches!(
        lookup(&cat, query),
        CssQueryResult::Selectors { .. }
      ));
    }
  }

  #[test]
  fn at_rules_match_real_stylesheet_parser() {
    let has_active_content = |sheet: &StyleSheet| -> bool {
      #[cfg(feature = "font-face")]
      let has_fonts = !sheet.font_faces.is_empty();
      #[cfg(not(feature = "font-face"))]
      let has_fonts = false;

      #[cfg(feature = "fragmentation")]
      let has_pages = !sheet.page_rules.is_empty();
      #[cfg(not(feature = "fragmentation"))]
      let has_pages = false;

      !sheet.rules().is_empty()
        || !sheet.keyframes.is_empty()
        || !sheet.property_rules.is_empty()
        || sheet.layer_count > 0
        || has_fonts
        || has_pages
    };

    for entry in AT_RULES {
      if entry.name == "@font-face" && !cfg!(feature = "font-face") {
        continue;
      }
      if entry.name == "@page" && !cfg!(feature = "fragmentation") {
        continue;
      }
      if entry.supported {
        let example = entry
          .example
          .unwrap_or_else(|| panic!("supported at-rule `{}` is missing an example", entry.name));
        let sheet = StyleSheet::parse_loosy(example);
        assert!(
          sheet.ignored_declarations().is_empty(),
          "supported at-rule `{}` example (`{example}`) had ignored declarations: {:?}",
          entry.name,
          sheet.ignored_declarations()
        );
        assert!(
          has_active_content(&sheet),
          "supported at-rule `{}` example (`{example}`) produced no parsed stylesheet content",
          entry.name
        );
      } else {
        let sample = match entry.name {
          "@import" => "@import url(\"extra.css\");",
          "@counter-style" => "@counter-style thumbs { system: cyclic; symbols: \"+\"; }",
          "@starting-style" => "@starting-style { .card { opacity: 0; } }",
          "@namespace" => "@namespace svg url(http://www.w3.org/2000/svg);",
          other => panic!("add a realistic CSS sample for unsupported at-rule `{other}`"),
        };
        let sheet = StyleSheet::parse_loosy(sample);
        assert!(
          !has_active_content(&sheet),
          "unsupported at-rule `{}` was accepted by StyleSheet::parse_loosy for `{sample}`",
          entry.name
        );
      }
    }
  }

  #[test]
  fn selectors_match_real_selector_parser() {
    let cat = catalog();
    let parse_sel = |sel: &str| {
      let mut parser = Parser::new(sel);
      SelectorList::parse(&TakumiSelectorParser, &mut parser, ParseRelative::No)
        .unwrap_or_else(|err| panic!("failed to parse selector `{sel}`: {err:?}"))
    };

    // Every selector listed as unsupported must parse as an inert Other(_) pseudo, never a real one.
    let mut unsupported_count = 0usize;
    for entry in cat.selectors.iter().filter(|s| !s.supported) {
      for token in entry
        .name
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
      {
        let sel = format!("div{token}");
        let list = parse_sel(&sel);
        let is_other = list.slice().iter().any(|selector| {
          selector.iter_raw_match_order().any(|component| {
            matches!(
              component,
              Component::NonTSPseudoClass(PseudoClass::Other(_))
                | Component::PseudoElement(PseudoElement::Other(_))
            )
          })
        });
        assert!(
          is_other,
          "selector `{token}` is marked unsupported in catalog, but the parser now recognizes it as a real pseudo"
        );
        unsupported_count += 1;
      }
    }
    assert!(unsupported_count >= 10);

    // Representative supported selectors across all supported categories must parse without Other(_).
    for sel in [
      "div.card#hero[data-state=\"open\" i]",
      "section > ul + p ~ span",
      "li:first-child:not(.skip):is(.a, .b):where(.c):has(> img):nth-child(2n+1 of .item)",
      "input:checked:disabled:enabled:indeterminate:placeholder-shown:read-only:read-write:required:optional",
      "div::before, div::after",
    ] {
      let list = parse_sel(sel);
      let has_other = list.slice().iter().any(|selector| {
        selector.iter_raw_match_order().any(|component| {
          matches!(
            component,
            Component::NonTSPseudoClass(PseudoClass::Other(_))
              | Component::PseudoElement(PseudoElement::Other(_))
          )
        })
      });
      assert!(
        !has_other,
        "supported selector `{sel}` unexpectedly parsed an unsupported Other(_) pseudo"
      );
    }
  }
}
