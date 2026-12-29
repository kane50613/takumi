use crate::style::{
  AbsoluteColor, ColorInput, ComputedStyle, ComputedValue, FlexGrow, Length, LonghandId,
  PropertyMask, SizingContext, declaration::property_value::InterpolationContext,
};

/// The value `progress` of the way from `from` to `to`, standing `missing_from`
/// or `missing_to` in for an endpoint that is unset.
pub(in crate::style) fn interpolated_with_missing<T: ComputedValue>(
  from: &Option<T>,
  to: &Option<T>,
  missing_from: T,
  missing_to: T,
  context: InterpolationContext<'_>,
) -> Option<T> {
  if from.is_none() && to.is_none() {
    return None;
  }

  Some(T::interpolated(
    from.as_ref().unwrap_or(&missing_from),
    to.as_ref().unwrap_or(&missing_to),
    context.progress,
    context.sizing,
    context.current_color,
  ))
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
    let interpolation_context = InterpolationContext {
      progress,
      sizing,
      current_color,
    };

    for property in animated_properties.iter() {
      if let (Some(value), Some(from), Some(to)) = (
        self.value_mut(property),
        from.value(property),
        to.value(property),
      ) {
        value.set_between(from, to, &interpolation_context);
      }
      self.clamp_interpolated(property);
    }

    // special cases
    if animated_properties.contains(&LonghandId::FlexGrow) {
      self.misc1_data_mut().flex_grow = interpolated_with_missing(
        &from.misc1_data.flex_grow,
        &to.misc1_data.flex_grow,
        FlexGrow(0.0),
        FlexGrow(0.0),
        interpolation_context,
      );
    }

    if animated_properties.contains(&LonghandId::FlexShrink) {
      self.misc2_data_mut().flex_shrink = interpolated_with_missing(
        &from.misc2_data.flex_shrink,
        &to.misc2_data.flex_shrink,
        FlexGrow(1.0),
        FlexGrow(1.0),
        interpolation_context,
      );
    }

    if animated_properties.contains(&LonghandId::WebkitTextStrokeWidth) {
      self.misc_inherited1_data_mut().webkit_text_stroke_width = interpolated_with_missing(
        &from.misc_inherited1_data.webkit_text_stroke_width,
        &to.misc_inherited1_data.webkit_text_stroke_width,
        Length::zero(),
        Length::zero(),
        interpolation_context,
      );
    }

    if animated_properties.contains(&LonghandId::WebkitTextStrokeColor) {
      self.misc_inherited1_data_mut().webkit_text_stroke_color = interpolated_with_missing(
        &from.misc_inherited1_data.webkit_text_stroke_color,
        &to.misc_inherited1_data.webkit_text_stroke_color,
        ColorInput::CurrentColor,
        ColorInput::CurrentColor,
        interpolation_context,
      );
    }

    if animated_properties.contains(&LonghandId::WebkitTextFillColor) {
      self.misc_inherited1_data_mut().webkit_text_fill_color = interpolated_with_missing(
        &from.misc_inherited1_data.webkit_text_fill_color,
        &to.misc_inherited1_data.webkit_text_fill_color,
        from.inherited_data.color.clone(),
        to.inherited_data.color.clone(),
        interpolation_context,
      );
    }
  }
}
