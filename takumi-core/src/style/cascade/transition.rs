//! Entry transitions driven by `@starting-style` and `transition-*` properties.

use std::cell::Cell;
#[cfg(feature = "timeline")]
use std::num::NonZeroU32;

use smallvec::SmallVec;

use crate::style::{
  AbsoluteColor, AnimationTimingFunction, ComputedStyle, Direction, InterpolationContext,
  LonghandId, PropertyMask, SizingContext, TransitionBehavior, TransitionProperty,
  repeated_list_value,
};

#[cfg(feature = "timeline")]
pub(crate) type TransitionSpan = Option<(u32, NonZeroU32)>;
#[cfg(not(feature = "timeline"))]
pub(crate) type TransitionSpan = ();

/// A physical longhand whose computed value differs between before-change and after-change styles
/// and whose `transition-*` parameters allow a transition.
pub(crate) struct PendingTransition {
  pub(crate) longhand: LonghandId,
  pub(crate) dur: f32,
  pub(crate) del: f32,
  pub(crate) total: f32,
  pub(crate) timing: AnimationTimingFunction,
  pub(crate) behavior: TransitionBehavior,
}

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

/// Selects the physical longhands named by `after`'s `transition-property` whose computed value
/// differs from `before`, excluding longhands controlled by active `@keyframes` animations.
pub(crate) fn collect_starting_transitions(
  before: &ComputedStyle,
  after: &ComputedStyle,
  active_keyframes: &PropertyMask,
  sizing: &SizingContext,
) -> SmallVec<[PendingTransition; 4]> {
  let rtl = after.inherited_data.direction == Direction::Rtl;
  let m = &after.misc1_data;
  let props: &[TransitionProperty] = if m.transition_property.is_empty() {
    &[TransitionProperty::default()]
  } else {
    &m.transition_property
  };

  let mut candidates = PropertyMask::new();
  for prop in props {
    prop.add_physical_targets(rtl, &mut candidates);
  }
  candidates.intersect(&LonghandId::transitionable());
  candidates.difference(active_keyframes);

  let mut pending = SmallVec::new();
  for longhand in candidates.iter() {
    if before.shares_group(after, longhand) {
      continue;
    }
    let (Some(before_val), Some(after_val)) = (before.value(longhand), after.value(longhand))
    else {
      continue;
    };
    if before_val.equals(after_val) {
      continue;
    }
    let Some(i) = props.iter().rposition(|p| p.matches(longhand, rtl)) else {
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
    let behavior = repeated_list_value(&m.transition_behavior, i);
    if LonghandId::DISCRETE.contains(&longhand) && behavior != TransitionBehavior::AllowDiscrete {
      continue;
    }
    let timing = repeated_list_value(&m.transition_timing_function, i);
    pending.push(PendingTransition {
      longhand,
      dur,
      del,
      total,
      timing,
      behavior,
    });
  }
  pending
}

/// Applies pending entry transitions across priority phases while tracking cache validity and span.
pub(crate) struct TransitionApplier<'a> {
  before: &'a ComputedStyle,
  after: &'a ComputedStyle,
  time_ms: u64,
  valid_until: u64,
  #[cfg(feature = "timeline")]
  span_start: u32,
  #[cfg(feature = "timeline")]
  span_end: u32,
  #[cfg(feature = "timeline")]
  probe: Option<ComputedStyle>,
}

impl<'a> TransitionApplier<'a> {
  pub(crate) fn new(before: &'a ComputedStyle, after: &'a ComputedStyle, time_ms: u64) -> Self {
    Self {
      before,
      after,
      time_ms,
      valid_until: u64::MAX,
      #[cfg(feature = "timeline")]
      span_start: u32::MAX,
      #[cfg(feature = "timeline")]
      span_end: 0,
      #[cfg(feature = "timeline")]
      probe: None,
    }
  }

  #[cfg(feature = "timeline")]
  fn record_span(&mut self, entry: &PendingTransition) {
    let s = entry.del.max(0.0).floor().min(u32::MAX as f32) as u32;
    let e = entry.total.ceil().clamp(1.0, u32::MAX as f32) as u32;
    self.span_start = self.span_start.min(s);
    self.span_end = self.span_end.max(e);
  }

  /// Applies `entry` into `target`, restoring from `restore_from` when a normal transition falls
  /// back to a discrete step. Returns `true` when `target` was modified.
  pub(crate) fn apply(
    &mut self,
    target: &mut ComputedStyle,
    restore_from: &ComputedStyle,
    entry: &PendingTransition,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) -> bool {
    let now = self.time_ms as f32;
    if now >= entry.total {
      #[cfg(feature = "timeline")]
      {
        if entry.behavior != TransitionBehavior::AllowDiscrete {
          let fell_back = Cell::new(false);
          let at = InterpolationContext::new(0.5, sizing, current_color)
            .with_discrete_fallback(&fell_back);
          let scratch = self.probe.get_or_insert_with(|| self.after.clone());
          scratch.interpolate_property(entry.longhand, self.before, self.after, &at);
          if fell_back.get() {
            return false;
          }
        }
        self.record_span(entry);
      }
      return false;
    }

    let (raw, before_flag, next_valid) = if now < entry.del {
      (
        0.0,
        true,
        (entry.del.ceil().max(0.0) as u64).max(self.time_ms.saturating_add(1)),
      )
    } else {
      (
        if entry.dur > 0.0 {
          ((now - entry.del) / entry.dur).clamp(0.0, 1.0)
        } else {
          1.0
        },
        false,
        self.time_ms.saturating_add(1),
      )
    };
    let progress = entry.timing.apply(raw, before_flag);

    if entry.behavior == TransitionBehavior::AllowDiscrete {
      let at = InterpolationContext::new(progress, sizing, current_color);
      target.interpolate_property(entry.longhand, self.before, self.after, &at);
    } else {
      let fell_back = Cell::new(false);
      let at = InterpolationContext::new(progress, sizing, current_color)
        .with_discrete_fallback(&fell_back);
      target.interpolate_property(entry.longhand, self.before, self.after, &at);
      if fell_back.get() {
        target.copy_value(entry.longhand, restore_from.value(entry.longhand));
        return false;
      }
    }

    self.valid_until = self.valid_until.min(next_valid);
    #[cfg(feature = "timeline")]
    self.record_span(entry);
    true
  }

  pub(crate) fn finish(self) -> (TransitionSpan, u64) {
    #[cfg(feature = "timeline")]
    let span = NonZeroU32::new(self.span_end).map(|end| (self.span_start, end));
    #[cfg(not(feature = "timeline"))]
    let span = ();
    (span, self.valid_until)
  }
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

  fn resolve_box_at(css: &str, time_ms: u64) -> (crate::context::BoxStyle, u64) {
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
    let ctx = boxes
      .root()
      .children()
      .next()
      .unwrap()
      .get()
      .context
      .clone();
    (ctx, valid_until)
  }

  #[test]
  fn review_active_keyframe_animation_blocks_transition() {
    let css = r#"
      @keyframes hold { from, to { opacity: 1; } }
      .target {
        opacity: 1;
        animation: hold 2s linear both;
        transition: opacity 1s linear;
        @starting-style { opacity: 0; }
      }
    "#;
    let (s, _) = resolve_at(css, 500);
    assert!(
      (s.svg_data.opacity.0 - 1.0).abs() < 1e-3,
      "active keyframe must hold opacity 1, got {}",
      s.svg_data.opacity.0
    );
  }

  #[test]
  fn review_font_size_transition_updates_sizing_and_dependent_em_and_font() {
    let css = r#"
      .target {
        font-size: 40px;
        padding-left: 2em;
        transition: font-size 1s linear;
        @starting-style { font-size: 20px; }
      }
    "#;
    let (ctx, _) = resolve_box_at(css, 500);
    assert!(
      (ctx.font_size() - 30.0).abs() < 1e-2,
      "sizing font_size must be 30, got {}",
      ctx.font_size()
    );
    assert_eq!(
      ctx.style.box_data.padding_left,
      crate::style::Length::Px(60.0),
      "padding-left: 2em must follow transitioned 30px font-size"
    );
  }

  #[test]
  fn review_ordinary_css_variable_deferred_triggers_transition() {
    let css = r#"
      .target {
        --alpha: 1;
        opacity: var(--alpha);
        transition: opacity 1s linear;
        @starting-style { --alpha: 0; }
      }
    "#;
    let (s, _) = resolve_at(css, 500);
    assert!(
      (s.svg_data.opacity.0 - 0.5).abs() < 1e-3,
      "var(--alpha) transition must reach 0.5 at 500ms, got {}",
      s.svg_data.opacity.0
    );
  }

  #[test]
  fn review_indirect_em_width_change_transitions() {
    let css = r#"
      .target {
        font-size: 40px;
        width: 10em;
        transition: width 1s linear;
        @starting-style { font-size: 20px; }
      }
    "#;
    let (s, _) = resolve_at(css, 500);
    assert_eq!(
      s.box_data.width,
      crate::style::Size::Length(crate::style::Length::Px(300.0)),
      "width: 10em (200px -> 400px) must be 300px at 500ms"
    );
  }

  #[test]
  fn review_logical_transition_property_resolves_to_physical() {
    let ltr_css = r#"
      .target {
        margin-inline-start: 100px;
        transition: margin-inline-start 1s linear;
        @starting-style { margin-inline-start: 0px; }
      }
    "#;
    let (s_ltr, _) = resolve_at(ltr_css, 500);
    assert_eq!(s_ltr.box_data.margin_left, crate::style::Length::Px(50.0));

    let rtl_css = r#"
      .target {
        direction: rtl;
        margin-inline-start: 100px;
        transition: margin-inline-start 1s linear;
        @starting-style { margin-inline-start: 0px; }
      }
    "#;
    let (s_rtl, _) = resolve_at(rtl_css, 500);
    assert_eq!(s_rtl.box_data.margin_right, crate::style::Length::Px(50.0));
  }

  #[test]
  fn review_equal_endpoints_skip_span_and_valid_until() {
    let css = r#"
      .target {
        opacity: 1;
        transition: opacity 1s linear;
        @starting-style { opacity: 1; }
      }
    "#;
    let (ctx, valid_until) = resolve_box_at(css, 500);
    assert_eq!(
      valid_until,
      u64::MAX,
      "equal endpoints must not invalidate cache"
    );
    assert_eq!(
      ctx.animation_spans().count(),
      0,
      "equal endpoints must not record a transition span"
    );
  }

  #[test]
  fn review_incompatible_pair_requires_allow_discrete() {
    let css = r#"
      .target {
        clip-path: none;
        transition: clip-path 200ms linear;
        @starting-style { clip-path: inset(20px); }
      }
    "#;
    let (ctx, valid_until) = resolve_box_at(css, 50);
    assert!(
      ctx.style.misc1_data.clip_path.is_none(),
      "inset() -> none without allow-discrete must jump to none immediately"
    );
    assert_eq!(valid_until, u64::MAX);
    assert_eq!(ctx.animation_spans().count(), 0);

    let discrete_css = r#"
      .target {
        clip-path: none;
        transition: clip-path 200ms linear allow-discrete;
        @starting-style { clip-path: inset(20px); }
      }
    "#;
    assert!(
      resolve_at(discrete_css, 50)
        .0
        .misc1_data
        .clip_path
        .is_some()
    );
    assert!(
      resolve_at(discrete_css, 150)
        .0
        .misc1_data
        .clip_path
        .is_none()
    );

    let width_css = r#"
      .target {
        width: 100px;
        transition: width 200ms linear;
        @starting-style { width: auto; }
      }
    "#;
    let (w_ctx, w_valid) = resolve_box_at(width_css, 50);
    assert_eq!(
      w_ctx.style.box_data.width,
      crate::style::Size::Length(crate::style::Length::Px(100.0))
    );
    assert_eq!(w_valid, u64::MAX);
  }

  #[test]
  fn review_custom_and_unknown_transition_property_names_preserved() {
    use crate::style::{FromCssStr, ToCss, TransitionProperties};

    let parsed = TransitionProperties::from_css_str("--Fade, Unknown-Prop, OPACITY").unwrap();
    let css: String = parsed
      .iter()
      .map(ToCss::to_css_string)
      .collect::<Vec<_>>()
      .join(", ");
    assert_eq!(css, "--Fade, Unknown-Prop, opacity");
  }

  #[test]
  fn review_shorthand_negative_delay_before_duration() {
    use crate::style::{FromCssStr, Transitions};

    let css = r#"
      .target {
        opacity: 1;
        transition: opacity -100ms 200ms linear;
        @starting-style { opacity: 0; }
      }
    "#;
    let (s0, _) = resolve_at(css, 0);
    assert!(
      (s0.svg_data.opacity.0 - 0.5).abs() < 1e-3,
      "opacity -100ms 200ms linear must be 0.5 at t=0, got {}",
      s0.svg_data.opacity.0
    );
    assert!(Transitions::from_css_str("opacity -100ms 200ms 50ms").is_err());
    assert!(Transitions::from_css_str("opacity -100ms -200ms").is_err());
  }

  #[test]
  fn review_shorthand_rejects_none_combined_with_other_property() {
    use crate::style::{FromCssStr, Transitions};

    assert!(Transitions::from_css_str("none 1s").is_ok());
    assert!(Transitions::from_css_str("none 1s, opacity 1s linear").is_err());
    let css = r#"
      .target {
        opacity: 1;
        transition: none 1s, opacity 1s linear;
        @starting-style { opacity: 0; }
      }
    "#;
    let fonts = Fonts::default();
    let sheet = Arc::new(StyleSheet::parse_loosy(css));
    let root = Node::container([Node::container([]).with_class_name("target")]);
    let boxes = RenderOptions::builder()
      .fonts(&fonts)
      .viewport(Viewport::new((200, 200)))
      .stylesheet(sheet)
      .node(root)
      .time_ms(500)
      .build()
      .into_render_tree();
    let s = boxes
      .root()
      .children()
      .next()
      .unwrap()
      .get()
      .context
      .style
      .clone();
    assert!(
      (s.svg_data.opacity.0 - 1.0).abs() < 1e-3,
      "invalid none list must not start transition, got {}",
      s.svg_data.opacity.0
    );
  }
}
