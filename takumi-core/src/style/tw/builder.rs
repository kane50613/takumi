use crate::style::*;

/// The filter chains Tailwind compiles, in its fixed order. An unset variable
/// collapses to nothing through the empty fallback.
const FILTER_CHAIN: &str = "var(--tw-blur,) var(--tw-brightness,) var(--tw-contrast,) var(--tw-grayscale,) var(--tw-hue-rotate,) var(--tw-invert,) var(--tw-saturate,) var(--tw-sepia,) var(--tw-drop-shadow,)";
const BACKDROP_FILTER_CHAIN: &str = "var(--tw-backdrop-blur,) var(--tw-backdrop-brightness,) var(--tw-backdrop-contrast,) var(--tw-backdrop-grayscale,) var(--tw-backdrop-hue-rotate,) var(--tw-backdrop-invert,) var(--tw-backdrop-opacity,) var(--tw-backdrop-saturate,) var(--tw-backdrop-sepia,)";
/// The shadow layers Tailwind stacks, in its fixed order, each unset one falling back to its
/// `@property` initial value.
const BOX_SHADOW_STACK: &str = "var(--tw-inset-shadow, 0 0 #0000), var(--tw-inset-ring-shadow, 0 0 #0000), var(--tw-ring-offset-shadow, 0 0 #0000), var(--tw-ring-shadow, 0 0 #0000), var(--tw-shadow, 0 0 #0000)";

#[derive(Debug, Default)]
pub(super) struct TailwindDeclarationBuilder {
  pub(super) declarations: StyleDeclarationBlock,
  /// The property the utility sorts as, Tailwind's `--tw-sort`, which its compiler drops from the
  /// CSS it writes.
  pub(super) sort: Option<&'static str>,
  /// Whether the utility styles every child but the last instead of the element.
  pub(super) between_children: bool,
}

impl TailwindDeclarationBuilder {
  /// A builder sized for a class list that expands to about `utilities`
  /// declarations, so the block does not grow one push at a time.
  pub(super) fn with_capacity(utilities: usize) -> Self {
    let mut declarations = StyleDeclarationBlock::default();

    declarations.reserve(utilities);

    Self {
      declarations,
      sort: None,
      between_children: false,
    }
  }

  pub(super) fn push(&mut self, declaration: StyleDeclaration) {
    if let StyleDeclaration::CustomProperty(name, _) = &declaration {
      self.declarations.push_element_state(name);
    }

    self.declarations.push(declaration, false);
  }

  pub(super) fn push_all(&mut self, declarations: impl IntoIterator<Item = StyleDeclaration>) {
    for declaration in declarations {
      self.push(declaration);
    }
  }

  pub(super) fn push_custom(&mut self, name: &str, value: &str) {
    self.push(StyleDeclaration::CustomProperty(
      name.to_owned(),
      value.to_owned(),
    ));
  }

  pub(super) fn push_deferred(&mut self, longhand: LonghandId, specified_value: String) {
    self.push(StyleDeclaration::Deferred(DeferredDeclaration {
      property: PropertyId::Longhand(longhand),
      specified_value,
    }));
  }

  /// Sets one `--tw-*` filter variable and the chain that reads them all.
  pub(super) fn push_filter(&mut self, backdrop: bool, name: &str, value: &str) {
    let (prefix, longhand, chain) = match backdrop {
      false => ("--tw-", LonghandId::Filter, FILTER_CHAIN),
      true => (
        "--tw-backdrop-",
        LonghandId::BackdropFilter,
        BACKDROP_FILTER_CHAIN,
      ),
    };

    self.push_custom(&format!("{prefix}{name}"), value);
    self.push_deferred(longhand, chain.to_owned());
  }

  /// Sets one `--tw-*` shadow layer and the stack that reads them all.
  pub(super) fn push_box_shadow(&mut self, layer: &str, value: &str) {
    self.push_custom(layer, value);
    self.push_deferred(LonghandId::BoxShadow, BOX_SHADOW_STACK.to_owned());
  }

  /// Sets each axis variable and the pair that reads them, as `translate-*` and `scale-*` do.
  pub(super) fn push_axes(&mut self, axes: &[&str], value: &str, longhand: LonghandId, pair: &str) {
    for axis in axes {
      self.push_custom(axis, value);
    }

    self.push_deferred(longhand, pair.to_owned());
  }

  /// The block, with a border width that sets no style drawing in `--tw-border-style`, `solid`
  /// until a style utility sets it, as Tailwind's border width utilities do.
  pub(super) fn finish(mut self) -> StyleDeclarationBlock {
    let sides = [
      (LonghandId::BorderTopWidth, LonghandId::BorderTopStyle),
      (LonghandId::BorderRightWidth, LonghandId::BorderRightStyle),
      (LonghandId::BorderBottomWidth, LonghandId::BorderBottomStyle),
      (LonghandId::BorderLeftWidth, LonghandId::BorderLeftStyle),
    ];

    for (width_id, style_id) in sides {
      let sets = |longhand| {
        self
          .declarations
          .iter()
          .any(|declaration| declaration.affected_longhands().contains(&longhand))
      };

      if sets(width_id) && !sets(style_id) {
        self.push_deferred(style_id, "var(--tw-border-style, solid)".to_owned());
      }
    }

    self.declarations
  }
}
