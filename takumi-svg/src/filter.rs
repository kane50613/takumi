//! CSS filters as `<filter>` elements.

use std::borrow::Cow;

use takumi_core::{
  context::{BoxStyle, ResolvedStyle},
  filter::ColorMatrix,
  shadow::SizedShadow,
  style::{Affine, Filter, FilterReference},
};

use crate::{
  Rgba, SvgDocument,
  document::Value::{self, Hex, Num, Nums, Raw},
};

impl SvgDocument {
  /// Runs `emit` inside a Gaussian-blur group when `blur_radius` is positive (the
  /// CSS shadow blur is `2σ`), or directly otherwise.
  pub(crate) fn with_blur(&mut self, blur_radius: f32, emit: impl FnOnce(&mut Self)) {
    let depth = self.depth();

    if blur_radius > 0.0 {
      let filter = self.blur_filter(blur_radius / 2.0);

      self.open("g", &[("filter", Raw(&filter))]);
    }
    emit(self);
    self.close_to(depth);
  }

  /// Defines a filter that fills what it draws with `color`, keeping only the alpha, and returns
  /// its `url(#id)`.
  pub(crate) fn silhouette_filter(&mut self, color: Rgba) -> String {
    if let Some(reference) = self.silhouette_filters.get(&color) {
      return reference.clone();
    }

    let (id, reference) = self.alloc_id("si");

    self.open("filter", &[("id", Raw(&id))]);
    self.empty(
      "feFlood",
      &[
        ("flood-color", Hex(color)),
        ("flood-opacity", Num(color.opacity())),
      ],
    );
    self.empty(
      "feComposite",
      &[("in2", Raw("SourceAlpha")), ("operator", Raw("in"))],
    );
    self.close();
    self.silhouette_filters.insert(color, reference.clone());
    reference
  }

  /// Defines a gaussian-blur filter for a shadow and returns its `url(#id)`.
  pub(crate) fn blur_filter(&mut self, std_deviation: f32) -> String {
    let (id, reference) = self.alloc_id("bl");
    let region = self.blur_region(std_deviation);

    self.start_tag("filter");
    self.attr("id", Raw(&id));
    self.attr("filterUnits", Raw("userSpaceOnUse"));
    self.attr_frame(region);
    self.finish_open_tag();
    self.empty("feGaussianBlur", &[("stdDeviation", Num(std_deviation))]);
    self.close();
    reference
  }

  /// Defines a `filter` list as `<filter>` elements, innermost first. `restore_opaque_alpha`
  /// undoes a backdrop blur's feathered edge.
  pub(crate) fn filter(
    &mut self,
    filters: &[Filter],
    context: &BoxStyle,
    restore_opaque_alpha: bool,
  ) -> Vec<String> {
    let mut references = Vec::new();
    let mut pending: Vec<&Filter> = Vec::new();

    for filter in filters {
      match filter {
        Filter::Reference(reference) => {
          if !pending.is_empty() {
            references.push(self.function_chain_filter(&pending, context, false));
            pending.clear();
          }
          references.push(self.reference_filter(reference));
        }
        Filter::Url(_) => {}
        other => pending.push(other),
      }
    }

    if !pending.is_empty() {
      references.push(self.function_chain_filter(&pending, context, restore_opaque_alpha));
    } else if restore_opaque_alpha && !references.is_empty() {
      references.push(self.function_chain_filter(&[], context, true));
    }

    references
  }

  /// Opens a group per filter reference: later filters in the list apply after earlier ones, so
  /// they wrap outside.
  pub(crate) fn open_filtered(&mut self, references: &[String]) {
    for reference in references.iter().rev() {
      self.open_group(Affine::IDENTITY, 1.0, None, Some(reference));
    }
  }

  /// Emits a referenced `<filter>` verbatim under a fresh document-unique id.
  fn reference_filter(&mut self, reference: &FilterReference) -> String {
    let (id, filter_reference) = self.alloc_id("fr");
    // The parser strips any author id and injects the canonical one, so this
    // textual rewrite always hits.
    let needle = format!(r#"id="{}""#, FilterReference::ID);
    if let Some(pos) = reference.markup.find(&needle) {
      self.out.push_str(&reference.markup[..pos]);
      self.out.push_str("id=\"");
      self.out.push_str(&id);
      self.out.push('"');
      self.out.push_str(&reference.markup[pos + needle.len()..]);
    } else {
      self.out.push_str(&reference.markup);
    }
    self.should_line_break = false;
    filter_reference
  }

  /// Defines a run of filter functions as one chained `<filter>`.
  fn function_chain_filter(
    &mut self,
    filters: &[&Filter],
    context: &BoxStyle,
    restore_opaque_alpha: bool,
  ) -> String {
    let (id, reference) = self.alloc_id("ft");

    self.open(
      "filter",
      &[
        ("id", Raw(&id)),
        ("x", Raw("-50%")),
        ("y", Raw("-50%")),
        ("width", Raw("200%")),
        ("height", Raw("200%")),
        ("color-interpolation-filters", Raw("sRGB")),
      ],
    );

    let mut prev: Cow<'_, str> = "SourceGraphic".into();
    for (index, filter) in filters.iter().copied().enumerate() {
      let result = format!("f{index}");
      self.filter_primitive(filter, &prev, &result, context);
      prev = result.into();
    }
    if restore_opaque_alpha {
      self.open("feComponentTransfer", &[("in", Raw(&prev))]);
      self.empty(
        "feFuncA",
        &[("type", Raw("discrete")), ("tableValues", Raw("1"))],
      );
      self.close();
    }
    self.close();
    reference
  }

  fn filter_primitive(
    &mut self,
    filter: &Filter,
    input: &str,
    result: &str,
    context: &ResolvedStyle,
  ) {
    const RGB: &[&str] = &["feFuncR", "feFuncG", "feFuncB"];
    let sizing = &context.sizing;
    let (input, result) = (("in", Raw(input)), ("result", Raw(result)));
    let linear = ("type", Raw("linear"));

    match filter {
      Filter::Blur(length) => {
        let std_deviation = ("stdDeviation", Num(length.to_px(sizing, 1.0)));

        self.empty("feGaussianBlur", &[input, std_deviation, result]);
      }
      Filter::Brightness(v) => {
        self.component_transfer([input, result], RGB, &[linear, ("slope", Num(v.0))]);
      }
      Filter::Contrast(v) => {
        let intercept = ("intercept", Num(0.5 * (1.0 - v.0)));

        self.component_transfer(
          [input, result],
          RGB,
          &[linear, ("slope", Num(v.0)), intercept],
        );
      }
      Filter::Invert(amount) => {
        let a = amount.0.clamp(0.0, 1.0);

        self.component_transfer(
          [input, result],
          RGB,
          &[("type", Raw("table")), ("tableValues", Nums(&[a, 1.0 - a]))],
        );
      }
      Filter::Opacity(v) => {
        self.component_transfer(
          [input, result],
          &["feFuncA"],
          &[linear, ("slope", Num(v.0))],
        );
      }
      Filter::Saturate(v) => self.empty(
        "feColorMatrix",
        &[
          input,
          ("type", Raw("saturate")),
          ("values", Num(v.0)),
          result,
        ],
      ),
      Filter::HueRotate(angle) => self.empty(
        "feColorMatrix",
        &[
          input,
          ("type", Raw("hueRotate")),
          ("values", Num(**angle)),
          result,
        ],
      ),
      Filter::Grayscale(_) | Filter::Sepia(_) => {
        if let Some(matrix) = ColorMatrix::from_filter(filter) {
          let values = matrix.fe_color_matrix_values();

          self.empty(
            "feColorMatrix",
            &[
              input,
              ("type", Raw("matrix")),
              ("values", Nums(&values)),
              result,
            ],
          );
        }
      }
      Filter::DropShadow(shadow) => {
        let shadow = SizedShadow::from_text_shadow(shadow, sizing, context.current_color);
        let color = Rgba(shadow.color.0);

        self.empty(
          "feGaussianBlur",
          &[
            ("in", Raw("SourceAlpha")),
            ("stdDeviation", Num(shadow.blur_radius)),
            ("result", Raw("dsb")),
          ],
        );
        self.empty(
          "feOffset",
          &[
            ("in", Raw("dsb")),
            ("dx", Num(shadow.offset_x.floor())),
            ("dy", Num(shadow.offset_y.floor())),
            ("result", Raw("dso")),
          ],
        );
        self.empty(
          "feFlood",
          &[
            ("flood-color", Hex(color)),
            ("flood-opacity", Num(color.opacity())),
            ("result", Raw("dsc")),
          ],
        );
        self.empty(
          "feComposite",
          &[
            ("in", Raw("dsc")),
            ("in2", Raw("dso")),
            ("operator", Raw("in")),
            ("result", Raw("dss")),
          ],
        );
        self.open("feMerge", &[result]);
        self.empty("feMergeNode", &[("in", Raw("dss"))]);
        self.empty("feMergeNode", &[input]);
        self.close();
      }
      _ => {}
    }
  }

  /// A `<feComponentTransfer>` that gives each of `functions` the attributes `function`.
  fn component_transfer(
    &mut self,
    attributes: [(&str, Value<'_>); 2],
    functions: &[&'static str],
    function: &[(&str, Value<'_>)],
  ) {
    self.open("feComponentTransfer", &attributes);
    for name in functions {
      self.empty(name, function);
    }
    self.close();
  }
}
