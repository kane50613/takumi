//! Entry transitions driven by `@starting-style` and `transition-*` properties.

#[cfg(feature = "timeline")]
use std::num::NonZeroU32;

use crate::{
  context::RenderResources,
  matching::MatchedDeclarationsView,
  style::{
    AbsoluteColor, ComputedStyle, InterpolationContext, LonghandId, PropertyMask, SizingContext,
    Style, StyleDeclaration, TransitionBehavior, TransitionProperty, repeated_list_value,
  },
  timeline::TimedWindow,
};

#[cfg(feature = "timeline")]
pub(crate) type TransitionSpan = Option<(u32, NonZeroU32)>;
#[cfg(not(feature = "timeline"))]
pub(crate) type TransitionSpan = ();

/// Whether `style` declares any non-zero transition timing that could animate a property.
pub(crate) fn has_active_transition_spec(style: &ComputedStyle, sizing: &SizingContext) -> bool {
  let m = &style.misc1_data;
  if (m.transition_property.len() == 1 && m.transition_property[0].is_none())
    || (m.transition_duration.is_empty() && m.transition_delay.is_empty())
  {
    return false;
  }
  (0..m.transition_property.len().max(1)).any(|i| {
    repeated_list_value(&m.transition_duration, i)
      .milliseconds(sizing)
      .max(0.0)
      + repeated_list_value(&m.transition_delay, i).milliseconds(sizing)
      > 0.0
  })
}

/// Collects the longhands written by `@starting-style` blocks (and any `var()`-dependent longhands
/// when `@starting-style` overrides a custom property).
pub(crate) fn collect_starting_mask(
  matched: MatchedDeclarationsView<'_>,
  inline: Option<&Style>,
) -> PropertyMask {
  let mut mask = PropertyMask::new();
  let mut var_mask = PropertyMask::new();
  let mut has_custom = false;

  for entry in matched.all_blocks() {
    for decl in entry.block.iter() {
      if let StyleDeclaration::VarRef(v) = decl {
        var_mask.union(&v.deferred.property.target_longhands());
      }
      if !entry.starting_style {
        continue;
      }
      match decl {
        StyleDeclaration::CustomProperty(..) => has_custom = true,
        StyleDeclaration::All(_) => mask.union(&LonghandId::affected_by_all()),
        StyleDeclaration::CssWideKeyword(id, _) => {
          mask.insert(*id);
        }
        StyleDeclaration::VarRef(v) => mask.union(&v.deferred.property.target_longhands()),
        StyleDeclaration::Deferred(d) => mask.union(&d.property.target_longhands()),
        other => {
          mask.insert(other.longhand_id());
        }
      }
    }
  }
  if has_custom {
    mask.union(&var_mask);
    if let Some(inline) = inline {
      for decl in inline.declarations.iter() {
        if let StyleDeclaration::VarRef(v) = decl {
          mask.union(&v.deferred.property.target_longhands());
        }
      }
    }
  }
  mask
}

/// Applies CSS transitions from `before` (computed with `@starting-style`) to `after` (`style`),
/// checking only the longhands in `starting_mask`. Returns the local `[start_ms, end_ms]` span
/// across all active transitioning properties.
pub(crate) fn apply_starting_transitions(
  style: &mut ComputedStyle,
  before: &ComputedStyle,
  starting_mask: &PropertyMask,
  sizing: &SizingContext,
  current_color: AbsoluteColor,
  timed_window: &TimedWindow,
  resources: &RenderResources,
) -> TransitionSpan {
  timed_window.sample_time(resources, |time_ms| {
    let m = std::rc::Rc::clone(&style.misc1_data);
    let props: &[TransitionProperty] = if m.transition_property.is_empty() {
      &[TransitionProperty::default()]
    } else {
      &m.transition_property
    };

    let mut after_snapshot: Option<ComputedStyle> = None;
    let mut valid_until = u64::MAX;
    #[cfg(feature = "timeline")]
    let mut span_start = u32::MAX;
    #[cfg(feature = "timeline")]
    let mut span_end = 0_u32;
    let now = time_ms as f32;

    for longhand in starting_mask.iter() {
      let Some(i) = props.iter().rposition(|p| p.matches(longhand)) else {
        continue;
      };
      let dur = repeated_list_value(&m.transition_duration, i)
        .milliseconds(sizing)
        .max(0.0);
      let del = repeated_list_value(&m.transition_delay, i).milliseconds(sizing);
      let total = dur + del;
      if total <= 0.0 {
        continue;
      }
      if LonghandId::DISCRETE.contains(&longhand)
        && repeated_list_value(&m.transition_behavior, i) != TransitionBehavior::AllowDiscrete
      {
        continue;
      }
      #[cfg(feature = "timeline")]
      {
        let s = del.max(0.0).floor().min(u32::MAX as f32) as u32;
        let e = total.ceil().clamp(1.0, u32::MAX as f32) as u32;
        span_start = span_start.min(s);
        span_end = span_end.max(e);
      }
      if now >= total {
        continue;
      }
      let (raw, before_flag) = if now < del {
        valid_until = valid_until.min((del.ceil().max(0.0) as u64).max(time_ms.saturating_add(1)));
        (0.0, true)
      } else {
        valid_until = valid_until.min(time_ms.saturating_add(1));
        (
          if dur > 0.0 {
            ((now - del) / dur).clamp(0.0, 1.0)
          } else {
            1.0
          },
          false,
        )
      };
      let progress = repeated_list_value(&m.transition_timing_function, i).apply(raw, before_flag);
      let after = after_snapshot.get_or_insert_with(|| style.clone());
      let at = InterpolationContext {
        progress,
        sizing,
        current_color,
      };
      style.interpolate_property(longhand, before, after, &at);
    }
    #[cfg(feature = "timeline")]
    let span = NonZeroU32::new(span_end).map(|end| (span_start, end));
    #[cfg(not(feature = "timeline"))]
    let span = ();
    (span, valid_until)
  })
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use crate::{
    Fonts, RenderOptions,
    layout::node::Node,
    style::{Display, FlexDirection, StyleSheet},
    viewport::Viewport,
  };

  fn resolve_opt_at(css: &str, time_ms: u64) -> (Option<crate::style::ComputedStyle>, u64) {
    let fonts = Fonts::default();
    let sheet = Arc::new(StyleSheet::parse(css).unwrap());
    let root = Node::container([Node::container([]).with_class_name("target")]);
    let options = RenderOptions::builder()
      .fonts(&fonts)
      .viewport(Viewport::new((200, 200)))
      .stylesheet(sheet)
      .node(root)
      .time_ms(time_ms)
      .build();
    let boxes = options.into_render_tree();
    let valid_until = boxes.root().context.resources.valid_until_ms();
    let style = boxes
      .root()
      .children()
      .next()
      .map(|child| child.get().context.style.clone());
    (style, valid_until)
  }

  fn resolve_at(css: &str, time_ms: u64) -> (crate::style::ComputedStyle, u64) {
    let (style, valid_until) = resolve_opt_at(css, time_ms);
    (style.unwrap(), valid_until)
  }

  #[test]
  fn starting_style_transitions_opacity_and_sets_valid_until() {
    let css = r#"
      .target {
        opacity: 1;
        transition: opacity 200ms linear;
        @starting-style { opacity: 0; }
      }
    "#;
    let (s0, v0) = resolve_at(css, 0);
    assert!((s0.svg_data.opacity.0 - 0.0).abs() < 1e-3);
    assert_eq!(v0, 1);

    let (s50, v50) = resolve_at(css, 100);
    assert!((s50.svg_data.opacity.0 - 0.5).abs() < 1e-3);
    assert_eq!(v50, 101);

    let (s100, v100) = resolve_at(css, 200);
    assert!((s100.svg_data.opacity.0 - 1.0).abs() < 1e-3);
    assert_eq!(v100, u64::MAX);
  }

  #[test]
  fn top_level_starting_style_respects_delay_and_negative_delay() {
    let css = r#"
      .target { opacity: 1; transition: opacity 200ms linear 100ms; }
      @starting-style { .target { opacity: 0; } }
    "#;
    let (s_before, v_before) = resolve_at(css, 50);
    assert!((s_before.svg_data.opacity.0 - 0.0).abs() < 1e-3);
    assert_eq!(v_before, 100);

    let (s_mid, _) = resolve_at(css, 200);
    assert!((s_mid.svg_data.opacity.0 - 0.5).abs() < 1e-3);

    let neg = r#"
      .target { opacity: 1; transition: opacity 200ms linear -100ms; }
      @starting-style { .target { opacity: 0; } }
    "#;
    let (s_neg, _) = resolve_at(neg, 0);
    assert!((s_neg.svg_data.opacity.0 - 0.5).abs() < 1e-3);
  }

  #[test]
  fn transition_behavior_allow_discrete_flips_at_half() {
    let css = r#"
      .target {
        display: flex;
        flex-direction: column;
        transition: flex-direction 200ms linear allow-discrete;
        @starting-style { flex-direction: row; }
      }
    "#;
    let (s_early, _) = resolve_at(css, 50);
    assert_eq!(s_early.misc_data.flex_direction, FlexDirection::Row);
    let (s_late, _) = resolve_at(css, 150);
    assert_eq!(s_late.misc_data.flex_direction, FlexDirection::Column);

    // Without allow-discrete, discrete property jumps immediately to final value.
    let no_discrete = r#"
      .target {
        display: flex;
        flex-direction: column;
        transition: flex-direction 200ms linear;
        @starting-style { flex-direction: row; }
      }
    "#;
    let (s_now, _) = resolve_at(no_discrete, 50);
    assert_eq!(s_now.misc_data.flex_direction, FlexDirection::Column);
  }

  #[test]
  fn display_allow_discrete_holds_visible_value_across_transition() {
    // block -> none: holds block across [0, duration), flips to none at end.
    let exit_css = r#"
      .target {
        display: none;
        transition: display 200ms linear allow-discrete;
        @starting-style { display: block; }
      }
    "#;
    assert_eq!(resolve_at(exit_css, 0).0.base_data.display, Display::Block);
    assert_eq!(resolve_at(exit_css, 50).0.base_data.display, Display::Block);
    assert_eq!(
      resolve_at(exit_css, 150).0.base_data.display,
      Display::Block
    );
    assert_eq!(
      resolve_at(exit_css, 199).0.base_data.display,
      Display::Block
    );
    assert!(resolve_opt_at(exit_css, 200).0.is_none());

    // With positive delay: still holds block during delay and throughout active duration.
    let exit_delay_css = r#"
      .target {
        display: none;
        transition: display 200ms linear 100ms allow-discrete;
        @starting-style { display: block; }
      }
    "#;
    assert_eq!(
      resolve_at(exit_delay_css, 50).0.base_data.display,
      Display::Block
    );
    assert_eq!(
      resolve_at(exit_delay_css, 250).0.base_data.display,
      Display::Block
    );
    assert!(resolve_opt_at(exit_delay_css, 300).0.is_none());

    // none -> block: none at p <= 0, visible block for all 0 < p < 1 and at end.
    let enter_css = r#"
      .target {
        display: block;
        transition: display 200ms linear allow-discrete;
        @starting-style { display: none; }
      }
    "#;
    assert!(resolve_opt_at(enter_css, 0).0.is_none());
    assert_eq!(resolve_at(enter_css, 1).0.base_data.display, Display::Block);
    assert_eq!(
      resolve_at(enter_css, 50).0.base_data.display,
      Display::Block
    );
    assert_eq!(
      resolve_at(enter_css, 150).0.base_data.display,
      Display::Block
    );
    assert_eq!(
      resolve_at(enter_css, 200).0.base_data.display,
      Display::Block
    );

    // Two visible display values flip discretely at 50%.
    let visible_css = r#"
      .target {
        display: flex;
        transition: display 200ms linear allow-discrete;
        @starting-style { display: block; }
      }
    "#;
    assert_eq!(
      resolve_at(visible_css, 50).0.base_data.display,
      Display::Block
    );
    assert_eq!(
      resolve_at(visible_css, 150).0.base_data.display,
      Display::Flex
    );

    // Without allow-discrete, display does not transition.
    let normal_css = r#"
      .target {
        display: none;
        transition: display 200ms linear;
        @starting-style { display: block; }
      }
    "#;
    assert!(resolve_opt_at(normal_css, 50).0.is_none());
  }

  #[test]
  fn pseudo_elements_before_and_after_transition_with_starting_style() {
    let css = r#"
      .target::before {
        content: "A";
        opacity: 1;
        transition: opacity 200ms linear;
        @starting-style { opacity: 0; }
      }
      .target::after {
        content: "B";
        opacity: 1;
        transition: opacity 400ms linear;
      }
      @starting-style {
        .target::after { opacity: 0; }
      }
    "#;
    let fonts = Fonts::default();
    let sheet = Arc::new(StyleSheet::parse(css).unwrap());

    let sample = |time_ms: u64| {
      let root = Node::container([Node::container([]).with_class_name("target")]);
      let options = RenderOptions::builder()
        .fonts(&fonts)
        .viewport(Viewport::new((200, 200)))
        .stylesheet(Arc::clone(&sheet))
        .node(root)
        .time_ms(time_ms)
        .build();
      let boxes = options.into_render_tree();
      let target = boxes.root().children().next().unwrap();
      let pseudos: Vec<_> = target.children().collect();
      assert_eq!(pseudos.len(), 2, "expected ::before and ::after boxes");
      (
        pseudos[0].get().context.style.svg_data.opacity.0,
        pseudos[1].get().context.style.svg_data.opacity.0,
        boxes.root().context.resources.valid_until_ms(),
      )
    };

    let (b0, a0, v0) = sample(0);
    assert!((b0 - 0.0).abs() < 1e-3, "before@0={b0}");
    assert!((a0 - 0.0).abs() < 1e-3, "after@0={a0}");
    assert_eq!(v0, 1);

    let (b100, a100, v100) = sample(100);
    assert!((b100 - 0.5).abs() < 1e-3, "before@100={b100}");
    assert!((a100 - 0.25).abs() < 1e-3, "after@100={a100}");
    assert_eq!(v100, 101);

    let (b200, a200, v200) = sample(200);
    assert!((b200 - 1.0).abs() < 1e-3, "before@200={b200}");
    assert!((a200 - 0.5).abs() < 1e-3, "after@200={a200}");
    assert_eq!(v200, 201);

    let (b400, a400, v400) = sample(400);
    assert!((b400 - 1.0).abs() < 1e-3, "before@400={b400}");
    assert!((a400 - 1.0).abs() < 1e-3, "after@400={a400}");
    assert_eq!(v400, u64::MAX);
  }

  #[test]
  fn transition_property_filters_only_matching_longhands() {
    let css = r#"
      .target {
        opacity: 1;
        width: 200px;
        transition: opacity 200ms linear;
        @starting-style { opacity: 0; width: 100px; }
      }
    "#;
    let (s_mid, _) = resolve_at(css, 100);
    assert!((s_mid.svg_data.opacity.0 - 0.5).abs() < 1e-3);
    assert_eq!(
      s_mid.box_data.width,
      crate::style::Size::Length(crate::style::Length::Px(200.0))
    );
  }

  #[cfg(feature = "timeline")]
  #[test]
  fn timed_element_starting_style_uses_local_clock_and_reports_span() {
    let fonts = Fonts::default();
    let css = r#"
      .scene {
        opacity: 1;
        transition: opacity 400ms linear;
        @starting-style { opacity: 0; }
      }
    "#;
    let sheet = Arc::new(StyleSheet::parse(css).unwrap());
    let make_tree = || {
      let mut scene = Node::container([]).with_class_name("scene");
      let attrs: Box<[(crate::layout::node::Name, Box<str>)]> = Box::new([
        (
          crate::layout::node::Name::from("data-start"),
          Box::from("1s"),
        ),
        (
          crate::layout::node::Name::from("data-duration"),
          Box::from("1s"),
        ),
      ]);
      scene.metadata.has_timed = crate::timeline::TimedFlag::from_attributes(&attrs);
      scene.metadata.attributes = Some(attrs);
      Node::container([scene])
    };

    // At 1000ms (entry): local time 0 -> opacity 0.
    let boxes_entry = RenderOptions::builder()
      .fonts(&fonts)
      .viewport(Viewport::new((200, 200)))
      .stylesheet(Arc::clone(&sheet))
      .node(make_tree())
      .time_ms(1000)
      .build()
      .into_render_tree();
    let child_entry = boxes_entry.root().children().next().unwrap();
    assert!((child_entry.get().context.style.svg_data.opacity.0 - 0.0).abs() < 1e-3);
    assert_eq!(boxes_entry.root().context.resources.valid_until_ms(), 1001);

    // At 1200ms (200ms after entry): local time 200 -> opacity 0.5.
    let boxes_mid = RenderOptions::builder()
      .fonts(&fonts)
      .viewport(Viewport::new((200, 200)))
      .stylesheet(Arc::clone(&sheet))
      .node(make_tree())
      .time_ms(1200)
      .build()
      .into_render_tree();
    let child_mid = boxes_mid.root().children().next().unwrap();
    assert!((child_mid.get().context.style.svg_data.opacity.0 - 0.5).abs() < 1e-3);
    assert_eq!(boxes_mid.root().context.resources.valid_until_ms(), 1201);

    // At 1400ms (400ms after entry): settled at opacity 1.
    let boxes_end = RenderOptions::builder()
      .fonts(&fonts)
      .viewport(Viewport::new((200, 200)))
      .stylesheet(Arc::clone(&sheet))
      .node(make_tree())
      .time_ms(1400)
      .build()
      .into_render_tree();
    let child_end = boxes_end.root().children().next().unwrap();
    assert!((child_end.get().context.style.svg_data.opacity.0 - 1.0).abs() < 1e-3);

    // Unculled tree reports transition span for timeline inspection & omitted duration.
    let unculled = RenderOptions::builder()
      .fonts(&fonts)
      .viewport(Viewport::new((200, 200)))
      .stylesheet(sheet)
      .node(make_tree())
      .build()
      .into_unculled_render_tree();
    let child_unculled = unculled.root().children().next().unwrap();
    let spans: Vec<_> = child_unculled.get().context.animation_spans().collect();
    assert_eq!(
      spans,
      vec![crate::style::AnimationSpan::Finite {
        start_ms: 0,
        end_ms: 400,
      }]
    );
  }
}
