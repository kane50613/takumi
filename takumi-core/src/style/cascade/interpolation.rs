use crate::style::{
  AbsoluteColor, ComputedStyle, ComputedValue, InterpolationContext, PropertyMask, SizingContext,
};

impl InterpolationContext<'_> {
  /// An omitted endpoint takes the property's initial value or its own style's color.
  pub(in crate::style) fn optional<T: ComputedValue>(
    &self,
    from: &Option<T>,
    to: &Option<T>,
    initial_from: &T,
    initial_to: &T,
  ) -> Option<T> {
    match (from, to) {
      (None, None) => None,
      _ => Some(self.between(
        from.as_ref().unwrap_or(initial_from),
        to.as_ref().unwrap_or(initial_to),
      )),
    }
  }
}

impl ComputedStyle {
  pub(crate) fn apply_interpolated_properties(
    &mut self,
    from: &Self,
    to: &Self,
    animated_properties: &PropertyMask,
    progress: f32,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) {
    let at = InterpolationContext {
      progress,
      sizing,
      current_color,
    };

    for property in animated_properties.iter() {
      self.interpolate_property(property, from, to, &at);
    }
  }
}
