use std::{
  collections::HashMap,
  ops::Deref,
  sync::{Arc, OnceLock},
};

use rustc_hash::FxHashMap;
use serde::Deserialize;
use smallvec::SmallVec;
use typed_builder::TypedBuilder;

use crate::{
  Xxh3HashSet,
  content_key::ContentKey,
  keyframes::deserialize_stage,
  resources::cache::Allocation,
  sort_key::sort_by,
  style::{
    StyleDeclarationBlock,
    rules::{media_query::MediaQueryList, stylesheet::StyleSheet},
    tw::THEME_KEYFRAMES,
    *,
  },
  viewport::Viewport,
};

#[derive(Debug, Clone, Deserialize, PartialEq, TypedBuilder)]
#[serde(rename_all = "camelCase")]
/// A single structured keyframe rule.
pub struct KeyframeRule {
  /// Keyframe offsets as values between 0.0 and 1.0.
  #[builder(setter(into))]
  pub offsets: Vec<f32>,
  /// Declarations applied at this step.
  #[serde(deserialize_with = "deserialize_stage")]
  pub declarations: StyleDeclarationBlock,
}

#[derive(Debug, Clone, Deserialize, PartialEq, TypedBuilder)]
#[serde(rename_all = "camelCase")]
/// Structured keyframes that can be passed directly in render options.
pub struct KeyframesRule {
  /// Animation name matched by `animation-name`.
  #[builder(setter(into))]
  pub name: String,
  /// Individual keyframe rules for this animation.
  #[builder(setter(into))]
  pub keyframes: Vec<KeyframeRule>,
  /// Media queries gating this `@keyframes` rule.
  #[serde(skip, default)]
  #[builder(default, setter(skip))]
  pub media_queries: Vec<MediaQueryList>,
}

/// A stylesheet's immutable keyframe rule and its merged declaration points.
#[derive(Debug)]
pub(crate) struct CompiledKeyframes {
  rule: KeyframesRule,
  merged: OnceLock<MergedKeyframes>,
}

#[derive(Debug)]
struct MergedKeyframes {
  points: Vec<KeyframePoint>,
  longhands: PropertyMask,
}

impl From<KeyframesRule> for CompiledKeyframes {
  fn from(rule: KeyframesRule) -> Self {
    Self {
      rule,
      merged: OnceLock::new(),
    }
  }
}

impl Deref for CompiledKeyframes {
  type Target = KeyframesRule;

  fn deref(&self) -> &Self::Target {
    &self.rule
  }
}

impl CompiledKeyframes {
  fn merged(&self) -> &MergedKeyframes {
    self.merged.get_or_init(|| {
      let points = self.rule.points();
      let mut longhands = PropertyMask::new();
      for point in &points {
        longhands.union(&point.mask);
      }
      MergedKeyframes { points, longhands }
    })
  }
}

/// Rules in source order, indexed by animation name.
#[derive(Debug, Clone, Default)]
pub(crate) struct KeyframesRules {
  rules: Vec<Arc<CompiledKeyframes>>,
  by_name: HashMap<Box<str>, SmallVec<[usize; 1]>>,
}

impl KeyframesRules {
  pub(crate) fn iter(&self) -> impl Iterator<Item = &CompiledKeyframes> {
    self.rules.iter().map(Arc::as_ref)
  }

  fn named(&self, name: &str) -> impl Iterator<Item = &CompiledKeyframes> {
    self
      .by_name
      .get(name)
      .into_iter()
      .flatten()
      .rev()
      .map(|&index| self.rules[index].as_ref())
  }

  pub(crate) fn index_bytes(&self) -> usize {
    self.rules.allocated_bytes()
      + self.by_name.capacity() * size_of::<(Box<str>, SmallVec<[usize; 1]>)>()
      + self
        .by_name
        .iter()
        .map(|(name, indexes)| name.len() + indexes.allocated_bytes())
        .sum::<usize>()
  }
}

impl Deref for KeyframesRules {
  type Target = [Arc<CompiledKeyframes>];

  fn deref(&self) -> &Self::Target {
    &self.rules
  }
}

impl Extend<KeyframesRule> for KeyframesRules {
  fn extend<I: IntoIterator<Item = KeyframesRule>>(&mut self, rules: I) {
    for rule in rules {
      self
        .by_name
        .entry(rule.name.as_str().into())
        .or_default()
        .push(self.rules.len());
      self.rules.push(Arc::new(rule.into()));
    }
  }
}

impl From<Vec<KeyframesRule>> for KeyframesRules {
  fn from(rules: Vec<KeyframesRule>) -> Self {
    let mut compiled = Self {
      rules: Vec::with_capacity(rules.len()),
      by_name: HashMap::with_capacity(rules.len()),
    };
    compiled.extend(rules);
    compiled.by_name.shrink_to_fit();
    compiled
  }
}

/// The animations an element runs at a render's time, decided from its style before they apply,
/// as Blink's `CSSAnimations` decides them from the base style.
pub(crate) struct ElementAnimations<'s> {
  animations: Vec<ActiveAnimation<'s>>,
}

impl<'s> ElementAnimations<'s> {
  /// The animations `base_style` runs at `time`, its times computed against `sizing`, or `None`
  /// when it runs none.
  pub(crate) fn new(
    base_style: &ComputedStyle,
    stylesheet: &'s StyleSheet,
    time: u64,
    sizing: &SizingContext,
  ) -> Option<Self> {
    let animations: Vec<ActiveAnimation> =
      active_animations(base_style, stylesheet, time, sizing).collect();

    (!animations.is_empty()).then_some(Self { animations })
  }

  /// The longhands a keyframe of an animation declares.
  pub(crate) fn longhands(&self) -> PropertyMask {
    let mut longhands = PropertyMask::new();

    for animation in &self.animations {
      longhands.union(&animation.longhands);
    }
    longhands
  }

  /// `style` with the animations of `longhands` applied, a keyframe that leaves a longhand out
  /// taking its value in `style`.
  pub(crate) fn apply(
    &self,
    style: &mut ComputedStyle,
    longhands: &PropertyMask,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) {
    let mut animations = self
      .animations
      .iter()
      .filter(|animation| animation.longhands.intersects(longhands))
      .peekable();

    if animations.peek().is_none() {
      return;
    }

    let base_snapshot = style.clone();

    for animation in animations {
      let mut styles = KeyframeStyles::new(animation, &base_snapshot);
      let mut animated = animation.longhands;

      animated.intersect(longhands);
      for interval in animation.intervals(&animated) {
        let eased_progress = interval
          .from
          .and_then(|index| animation.points[index].timing_function)
          .unwrap_or(animation.timing_function)
          .apply(interval.progress, animation.sample.before);

        styles.resolve(interval.from);
        styles.resolve(interval.to);
        style.apply_interpolated_properties(
          styles.get(interval.from),
          styles.get(interval.to),
          &interval.longhands,
          eased_progress,
          sizing,
          current_color,
        );
      }
    }
  }

  /// The custom properties the animations set on `style`, each after the earlier animations that
  /// set it: a registered one interpolated as its syntax types it, any other switching half way,
  /// as css-variables-1 animates one.
  /// <https://drafts.css-houdini.org/css-properties-values-api-1/#animation-behavior-of-custom-properties>
  pub(crate) fn custom_properties(
    &self,
    style: &ComputedStyle,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) -> Vec<(String, String)> {
    let mut animated = Vec::new();

    for animation in &self.animations {
      for name in animation.keyframes.custom_property_names() {
        let underlying = style.custom_properties.get(name);
        let (from, to, progress, timing_function) = animation.keyframes.custom_property_segment(
          name,
          underlying.as_deref(),
          animation.sample.progress,
        );
        let resolve = |value: Option<&str>| {
          value.map(|value| {
            resolve_var_references(value, &style.custom_properties)
              .unwrap_or_else(|| value.to_owned())
          })
        };
        let (from, to) = (resolve(from), resolve(to));
        let progress = timing_function
          .unwrap_or(animation.timing_function)
          .apply(progress, animation.sample.before);
        let interpolated = from.as_deref().zip(to.as_deref()).and_then(|(from, to)| {
          style
            .custom_properties
            .registration(name)?
            .syntax
            .interpolate(from, to, progress, sizing, current_color)
        });
        // An endpoint no keyframe and no underlying value gives is the guaranteed-invalid value,
        // which `initial` declares.
        let value = interpolated
          .or_else(|| discrete(&from, &to, progress))
          .unwrap_or_else(|| "initial".to_owned());

        animated.push((name.to_owned(), value));
      }
    }

    animated
  }
}

/// How a resolved CSS animation evolves for whole-millisecond timestamps `>= 0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimationSpan {
  /// Constant for all timestamps `>= 0ms` (paused, already in `After` at `0ms`, or zero-duration
  /// with no visible fill transition).
  Static,
  /// Reaches the sampler's `After` phase at `end_ms` (`> 0`), active over `[start_ms, end_ms)`.
  /// Includes delayed zero-duration animations whose fill mode applies before or after the delay.
  Finite {
    /// First whole millisecond (`>= 0`) at which the animation can change output.
    start_ms: u64,
    /// First whole millisecond (`> 0`) where the sampler evaluates this animation in `After`.
    end_ms: u64,
  },
  /// Repeats indefinitely from `start_ms` (`>= 0`) onward.
  Infinite {
    /// First whole millisecond (`>= 0`) at which the animation begins.
    start_ms: u64,
    /// Length of one full cycle in milliseconds (doubled for `alternate`/`alternate-reverse`).
    cycle_ms: u64,
    /// Whether every cycle starts on a whole multiple of `cycle_ms`: no delay, and no fraction
    /// lost in `cycle_ms`.
    aligned: bool,
  },
}

/// Resolved timing parameters of one CSS animation declaration on an element.
#[derive(Clone, Copy)]
struct AnimationTiming {
  duration_ms: f32,
  delay_ms: f32,
  iteration_count: AnimationIterationCount,
  direction: AnimationDirection,
  fill_mode: AnimationFillMode,
  play_state: AnimationPlayState,
}

impl AnimationTiming {
  fn iteration_count_f32(self) -> f32 {
    match self.iteration_count {
      AnimationIterationCount::Infinite => f32::INFINITY,
      AnimationIterationCount::Number(count) => count.max(0.0),
    }
  }

  fn active_duration_ms(self) -> f32 {
    let duration_ms = self.duration_ms.max(0.0);
    let iteration_count = self.iteration_count_f32();
    if duration_ms == 0.0 || iteration_count == 0.0 {
      0.0
    } else {
      duration_ms * iteration_count
    }
  }

  fn fills_backwards(self) -> bool {
    matches!(
      self.fill_mode,
      AnimationFillMode::Backwards | AnimationFillMode::Both
    )
  }

  fn fills_forwards(self) -> bool {
    matches!(
      self.fill_mode,
      AnimationFillMode::Forwards | AnimationFillMode::Both
    )
  }

  fn sample_at(self, time: u64) -> Option<AnimationSample> {
    // Blink pauses a paused CSS animation as it creates it, holding its current time at 0.
    // <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/animation/css/css_animations.cc>
    let current_time = match self.play_state {
      AnimationPlayState::Running => time as f32,
      AnimationPlayState::Paused => 0.0,
    };
    self.sample(current_time)
  }

  fn phase(self, time_ms: f32) -> AnimationPhase {
    let local_active_time = time_ms - self.delay_ms;
    if local_active_time < 0.0 {
      AnimationPhase::Before
    } else if local_active_time >= self.active_duration_ms() {
      AnimationPhase::After
    } else {
      AnimationPhase::Active
    }
  }

  /// First whole millisecond `t` (`1..=u32::MAX`) where [`Self::phase`] evaluates to
  /// [`AnimationPhase::After`], or `None` when already in `After` at `t = 0`.
  fn first_after_ms(self) -> Option<u64> {
    if self.phase(0.0) == AnimationPhase::After {
      return None;
    }
    let mut lo: u64 = 0;
    let mut hi: u64 = u64::from(u32::MAX);
    if self.phase(hi as f32) != AnimationPhase::After {
      return Some(hi);
    }
    while lo + 1 < hi {
      let mid = lo + (hi - lo) / 2;
      if self.phase(mid as f32) == AnimationPhase::After {
        hi = mid;
      } else {
        lo = mid;
      }
    }
    Some(hi)
  }

  /// Summarizes how [`Self::sample_at`] evolves over whole-millisecond timestamps `time >= 0`.
  fn span(self) -> AnimationSpan {
    if self.play_state == AnimationPlayState::Paused
      || !self.duration_ms.is_finite()
      || !self.delay_ms.is_finite()
    {
      return AnimationSpan::Static;
    }

    let active_duration = self.active_duration_ms();
    let start_ms = self.delay_ms.max(0.0).floor().min(u32::MAX as f32) as u64;
    if active_duration.is_infinite() {
      let multiplier = match self.direction {
        AnimationDirection::Alternate | AnimationDirection::AlternateReverse => 2.0_f64,
        AnimationDirection::Normal | AnimationDirection::Reverse => 1.0_f64,
      };
      let exact = f64::from(self.duration_ms.max(0.0)) * multiplier;
      let cycle_ms = exact.round().clamp(1.0, f64::from(u32::MAX)) as u64;
      return AnimationSpan::Infinite {
        start_ms,
        cycle_ms,
        aligned: self.delay_ms == 0.0 && (exact - cycle_ms as f64).abs() < 1e-3,
      };
    }

    if active_duration == 0.0 && !(self.fills_forwards() || self.fills_backwards()) {
      return AnimationSpan::Static;
    }

    match self.first_after_ms() {
      Some(end_ms) => AnimationSpan::Finite {
        start_ms: start_ms.min(end_ms),
        end_ms,
      },
      None => AnimationSpan::Static,
    }
  }
}

/// An animation `animation-name` runs that is sampled at the render's time.
struct ActiveAnimation<'s> {
  keyframes: &'s KeyframesRule,
  points: &'s [KeyframePoint],
  /// The longhands its keyframes declare.
  longhands: PropertyMask,
  sample: AnimationSample,
  timing_function: AnimationTimingFunction,
}

/// Resolves each declared animation on `base_style` whose `@keyframes` rule matches in
/// `stylesheet` or theme keyframes for `sizing.viewport`.
fn resolved_animations<'a, 's>(
  base_style: &'a ComputedStyle,
  stylesheet: &'s StyleSheet,
  sizing: &'a SizingContext,
) -> impl Iterator<
  Item = (
    &'s CompiledKeyframes,
    AnimationTiming,
    AnimationTimingFunction,
  ),
> + 'a
where
  's: 'a,
{
  let animation = &base_style.misc1_data;

  animation
    .animation_name
    .iter()
    .enumerate()
    .filter_map(move |(index, name)| {
      let keyframes = find_keyframes(stylesheet, name.as_ref()?, sizing.viewport)?;
      let duration: AnimationTime = repeated_list_value(&animation.animation_duration, index);
      let delay: AnimationTime = repeated_list_value(&animation.animation_delay, index);
      let timing = AnimationTiming {
        duration_ms: duration.milliseconds(sizing),
        delay_ms: delay.milliseconds(sizing),
        iteration_count: repeated_list_value(&animation.animation_iteration_count, index),
        direction: repeated_list_value(&animation.animation_direction, index),
        fill_mode: repeated_list_value(&animation.animation_fill_mode, index),
        play_state: repeated_list_value(&animation.animation_play_state, index),
      };
      let timing_function = repeated_list_value(&animation.animation_timing_function, index);
      Some((keyframes, timing, timing_function))
    })
}

/// Timeline spans of the animations `base_style` declares whose `@keyframes` resolve in
/// `stylesheet` (or theme keyframes) for `sizing.viewport`.
pub(crate) fn resolved_animation_spans<'a>(
  base_style: &'a ComputedStyle,
  stylesheet: &'a StyleSheet,
  sizing: &'a SizingContext,
) -> impl Iterator<Item = AnimationSpan> + 'a {
  resolved_animations(base_style, stylesheet, sizing).map(|(_, timing, _)| timing.span())
}

/// The animations `base_style` names that `time` falls in or fills, in `animation-name` order.
fn active_animations<'a, 's: 'a>(
  base_style: &'a ComputedStyle,
  stylesheet: &'s StyleSheet,
  time: u64,
  sizing: &'a SizingContext,
) -> impl Iterator<Item = ActiveAnimation<'s>> + 'a {
  resolved_animations(base_style, stylesheet, sizing).filter_map(
    move |(keyframes, timing, timing_function)| {
      let sample = timing.sample_at(time)?;
      let merged = keyframes.merged();
      Some(ActiveAnimation {
        longhands: merged.longhands,
        points: &merged.points,
        keyframes,
        sample,
        timing_function,
      })
    },
  )
}

pub(crate) fn find_keyframes<'a>(
  stylesheet: &'a StyleSheet,
  name: &str,
  viewport: Viewport,
) -> Option<&'a CompiledKeyframes> {
  [stylesheet, &THEME_KEYFRAMES]
    .into_iter()
    .flat_map(|stylesheet| stylesheet.keyframes.named(name))
    .find(|rule| {
      rule
        .media_queries
        .iter()
        .all(|query| query.matches(viewport))
    })
}

impl KeyframeRule {
  pub(crate) fn point_bytes(&self) -> usize {
    // Each offset supplies at most one point and exactly one index. A spilled index vector
    // rounds its capacity to a power of two, so it uses at most twice its index count.
    self.offsets.len() * (size_of::<KeyframePoint>() + 2 * size_of::<usize>())
  }

  /// The longhands its declarations set.
  fn longhands(&self) -> PropertyMask {
    let mut longhands = PropertyMask::new();

    for declaration in self.declarations.iter() {
      longhands.union(&declaration.affected_longhands());
    }
    longhands
  }

  /// The `animation-timing-function` it declares, which eases the interval it starts.
  /// <https://drafts.csswg.org/css-animations-1/#keyframes>
  fn timing_function(&self) -> Option<AnimationTimingFunction> {
    self
      .declarations
      .iter()
      .rev()
      .find_map(|declaration| match declaration {
        StyleDeclaration::AnimationTimingFunction(timing_functions) => {
          Some(repeated_list_value(timing_functions, 0))
        }
        _ => None,
      })
  }
}

impl KeyframesRule {
  /// The names of the custom properties its keyframes declare, each once.
  fn custom_property_names(&self) -> Vec<&str> {
    let mut seen = Xxh3HashSet::default();

    self
      .custom_properties()
      .filter(|name| seen.insert(*name))
      .collect()
  }

  /// The values on either side of `progress` of the keyframes that declare the custom property
  /// `name`, the `underlying` value standing in for an offset of 0 or 1 none declares, the
  /// progress between them, and the timing function the earlier keyframe declares.
  fn custom_property_segment<'k>(
    &'k self,
    name: &str,
    underlying: Option<&'k str>,
    progress: f32,
  ) -> (
    Option<&'k str>,
    Option<&'k str>,
    f32,
    Option<AnimationTimingFunction>,
  ) {
    let mut points: Vec<(f32, Option<(&str, &KeyframeRule)>)> = self
      .keyframes
      .iter()
      .filter_map(|keyframe| {
        let value =
          keyframe
            .declarations
            .iter()
            .rev()
            .find_map(|declaration| match declaration {
              StyleDeclaration::CustomProperty(declared, value) if declared == name => {
                Some(value.as_str())
              }
              _ => None,
            })?;

        Some(
          keyframe
            .offsets
            .iter()
            .map(move |&offset| (offset, Some((value, keyframe)))),
        )
      })
      .flatten()
      .collect();

    sort_by(&mut points, |a, b| a.0.total_cmp(&b.0));

    let (from, to, local) = property_interval(points, progress);

    (
      from.map(|(value, _)| value).or(underlying),
      to.map(|(value, _)| value).or(underlying),
      local,
      from.and_then(|(_, keyframe)| keyframe.timing_function()),
    )
  }

  /// The name of each custom property declaration in its keyframes.
  fn custom_properties(&self) -> impl Iterator<Item = &str> {
    self
      .keyframes
      .iter()
      .flat_map(|keyframe| keyframe.declarations.iter())
      .filter_map(|declaration| match declaration {
        StyleDeclaration::CustomProperty(name, _) => Some(name.as_str()),
        _ => None,
      })
  }
}

/// One sampled point on an animation's timeline.
#[derive(Debug, Clone, Copy, PartialEq)]
struct AnimationSample {
  /// Directed progress through the current iteration.
  progress: f32,
  /// Whether a step easing function sitting exactly on a jump takes the lower step, which Blink
  /// calls the left limit direction.
  before: bool,
}

/// Where a sample falls against an animation's active interval.
#[derive(Debug, Clone, Copy, PartialEq)]
enum AnimationPhase {
  Before,
  Active,
  After,
}

impl AnimationTiming {
  /// The sample of this animation at `time_ms`, or `None` when it neither runs nor fills then, as
  /// Blink's `Timing::CalculateTimings` samples it.
  /// <https://w3.org/TR/web-animations-1/#core-animation-model-calculations>
  fn sample(self, time_ms: f32) -> Option<AnimationSample> {
    let iteration_count = self.iteration_count_f32();
    let duration_ms = self.duration_ms.max(0.0);
    let active_duration = self.active_duration_ms();
    let phase = self.phase(time_ms);
    let active_time = match phase {
      AnimationPhase::Before => self.fills_backwards().then_some(0.0)?,
      AnimationPhase::After => self.fills_forwards().then_some(active_duration)?,
      AnimationPhase::Active => time_ms - self.delay_ms,
    };

    let overall_progress = match phase {
      _ if duration_ms > 0.0 => active_time / duration_ms,
      AnimationPhase::Before => 0.0,
      _ => iteration_count,
    };
    let mut simple_progress = if overall_progress.is_infinite() {
      0.0
    } else {
      overall_progress.fract()
    };

    if simple_progress <= f32::EPSILON && phase == AnimationPhase::After && iteration_count != 0.0 {
      simple_progress = 1.0;
    }

    let current_iteration = if phase == AnimationPhase::After && iteration_count.is_infinite() {
      f32::INFINITY
    } else if simple_progress == 1.0 {
      (overall_progress.floor() - 1.0).max(0.0)
    } else {
      overall_progress.floor()
    };
    let forwards = is_current_direction_forwards(self.direction, current_iteration);
    let mut progress = if forwards {
      simple_progress
    } else {
      1.0 - simple_progress
    };

    if phase == AnimationPhase::After {
      progress = match forwards {
        true if (progress - 1.0).abs() <= f32::EPSILON => 1.0,
        false if progress.abs() <= f32::EPSILON => 0.0,
        _ => progress,
      };
    }

    Some(AnimationSample {
      progress,
      before: if forwards {
        phase == AnimationPhase::Before
      } else {
        phase == AnimationPhase::After
      },
    })
  }
}

#[cfg(test)]
fn sample_animation_progress(
  time_ms: f32,
  duration_ms: f32,
  delay_ms: f32,
  iteration_count: AnimationIterationCount,
  direction: AnimationDirection,
  fill_mode: AnimationFillMode,
) -> Option<AnimationSample> {
  AnimationTiming {
    duration_ms,
    delay_ms,
    iteration_count,
    direction,
    fill_mode,
    play_state: AnimationPlayState::Running,
  }
  .sample(time_ms)
}

/// Whether `direction` plays the iteration at `current_iteration` forwards.
fn is_current_direction_forwards(direction: AnimationDirection, current_iteration: f32) -> bool {
  let even = current_iteration.is_infinite() || current_iteration % 2.0 == 0.0;

  match direction {
    AnimationDirection::Normal => true,
    AnimationDirection::Reverse => false,
    AnimationDirection::Alternate => even,
    AnimationDirection::AlternateReverse => !even,
  }
}

/// The points on either side of `progress` among `points`, sorted by offset, `None` standing in for
/// the underlying value at an offset of 0 or 1 no point takes, and the progress between them, as
/// Blink samples each property's keyframes apart from the others.
/// <https://drafts.csswg.org/web-animations-1/#the-effect-value-of-a-keyframe-animation-effect>
fn property_interval<T: Copy>(
  mut points: Vec<(f32, Option<T>)>,
  progress: f32,
) -> (Option<T>, Option<T>, f32) {
  if points.first().is_none_or(|&(offset, _)| offset > 0.0) {
    points.insert(0, (0.0, None));
  }
  if points.last().is_none_or(|&(offset, _)| offset < 1.0) {
    points.push((1.0, None));
  }

  let start = points
    .iter()
    .rposition(|&(offset, _)| offset <= progress && offset < 1.0)
    .unwrap_or(0);
  let ((from_offset, from), (to_offset, to)) = (points[start], points[start + 1]);
  let width = to_offset - from_offset;
  let local = if width <= f32::EPSILON {
    1.0
  } else {
    ((progress - from_offset) / width).clamp(0.0, 1.0)
  };

  (from, to, local)
}

/// The keyframes at one offset with one timing function, and the longhands they animate there.
#[derive(Debug)]
struct KeyframePoint {
  offset: f32,
  /// Their places in the rule, in the order they apply.
  keyframes: SmallVec<[usize; 1]>,
  mask: PropertyMask,
  timing_function: Option<AnimationTimingFunction>,
}

impl KeyframesRule {
  /// The keyframes in offset order, as Blink's `CreateKeyframeEffectModel` builds them: those at one
  /// offset with one timing function merged, and a longhand at an offset taken from the last
  /// keyframe that declares it there.
  fn points(&self) -> Vec<KeyframePoint> {
    let mut offsets = self
      .keyframes
      .iter()
      .enumerate()
      .flat_map(|(index, keyframe)| keyframe.offsets.iter().map(move |&offset| (offset, index)))
      .collect::<Vec<_>>();

    sort_by(&mut offsets, |a, b| a.0.total_cmp(&b.0));

    let mut points: Vec<KeyframePoint> = Vec::with_capacity(offsets.len());

    for group in offsets.chunk_by(|a, b| (a.0 - b.0).abs() <= f32::EPSILON) {
      let first = points.len();
      // The point of each timing function at this offset, and the one each keyframe joined.
      let mut timed = FxHashMap::default();
      let mut taken: SmallVec<[usize; 1]> = SmallVec::new();
      let mut declared = PropertyMask::new();

      for &(offset, index) in group {
        let timing_function = self.keyframes[index].timing_function();
        let point = if group.len() == 1 {
          first
        } else {
          *timed
            .entry(ContentKey::of_value(&timing_function))
            .or_insert(points.len())
        };

        if point == points.len() {
          points.push(KeyframePoint {
            offset,
            keyframes: SmallVec::new(),
            mask: PropertyMask::new(),
            timing_function,
          });
        }
        points[point].keyframes.push(index);
        taken.push(point);
      }

      // From the last keyframe back, a longhand belongs to the first point it is met at.
      for (&(_, index), &point) in group.iter().zip(&taken).rev() {
        let mut longhands = self.keyframes[index].longhands();

        longhands.difference(&declared);
        declared.union(&longhands);
        points[point].mask.union(&longhands);
      }
    }
    points
  }
}

impl ActiveAnimation<'_> {
  /// The keyframe intervals its progress falls in for `longhands`, each with the longhands it
  /// holds.
  fn intervals(&self, longhands: &PropertyMask) -> Vec<KeyframeInterval> {
    let mut intervals: Vec<KeyframeInterval> = Vec::new();

    for longhand in longhands.iter() {
      let points = self
        .points
        .iter()
        .enumerate()
        .filter(|(_, point)| point.mask.contains(&longhand))
        .map(|(index, point)| (point.offset, Some(index)))
        .collect();
      let (from, to, progress) = property_interval(points, self.sample.progress);

      match intervals
        .iter_mut()
        .find(|interval| interval.from == from && interval.to == to)
      {
        Some(interval) => {
          interval.longhands.insert(longhand);
        }
        None => intervals.push(KeyframeInterval {
          from,
          to,
          progress,
          longhands: [longhand].into_iter().collect(),
        }),
      }
    }

    intervals
  }
}

/// The styles of the keyframes an animation interpolates between, each over the base style and
/// computed when an interval first reads it.
struct KeyframeStyles<'a> {
  animation: &'a ActiveAnimation<'a>,
  base_style: &'a ComputedStyle,
  /// By index of its point.
  styles: FxHashMap<usize, ComputedStyle>,
}

impl<'a> KeyframeStyles<'a> {
  fn new(animation: &'a ActiveAnimation<'a>, base_style: &'a ComputedStyle) -> Self {
    Self {
      animation,
      base_style,
      styles: FxHashMap::default(),
    }
  }

  /// Computes the style of the point at `index`, unless it is an implicit keyframe.
  ///
  /// Approximate: a CSS-wide keyword in a keyframe keeps the base style's value, where Blink rolls
  /// `revert` back to the user-agent origin and resolves `inherit` and `unset` against the parent.
  fn resolve(&mut self, index: Option<usize>) {
    let Some(index) = index else {
      return;
    };

    self.styles.entry(index).or_insert_with(|| {
      let mut style = self.base_style.clone();
      let declarations = self.animation.points[index]
        .keyframes
        .iter()
        .flat_map(|&keyframe| {
          self.animation.keyframes.keyframes[keyframe]
            .declarations
            .iter()
        });

      for declaration in declarations {
        for declaration in declaration.substituted(&style.custom_properties) {
          declaration.apply(&mut style, None);
        }
      }
      style
    });
  }

  /// The style [`Self::resolve`] computed for `index`, or the base style for an implicit keyframe.
  fn get(&self, index: Option<usize>) -> &ComputedStyle {
    index
      .and_then(|index| self.styles.get(&index))
      .unwrap_or(self.base_style)
  }
}

/// The keyframes on either side of an animation's progress that some longhands share.
#[derive(Debug)]
struct KeyframeInterval {
  from: Option<usize>,
  to: Option<usize>,
  progress: f32,
  longhands: PropertyMask,
}

#[cfg(test)]
mod tests {
  use std::assert_matches;

  use std::rc::Rc;

  use crate::{
    style::{
      SizingContext,
      cascade::animation::{
        ElementAnimations, KeyframeStyles, find_keyframes, sample_animation_progress,
      },
      *,
    },
    viewport::Viewport,
  };

  fn styled(set: impl FnOnce(&mut ComputedStyle)) -> ComputedStyle {
    let mut style = ComputedStyle::default();

    set(&mut style);
    style
  }

  /// The value `progress` of the way between `from` and `to`.
  fn blend<T: ComputedValue>(from: &T, to: &T, progress: f32) -> T {
    T::interpolated(from, to, progress, &sizing(), current_color().into())
  }

  /// Sets `property` of `style` to the value `progress` of the way between `from` and `to`.
  fn apply(
    style: &mut ComputedStyle,
    from: &ComputedStyle,
    to: &ComputedStyle,
    property: LonghandId,
    progress: f32,
  ) {
    style.apply_interpolated_properties(
      from,
      to,
      &[property].into_iter().collect(),
      progress,
      &sizing(),
      current_color().into(),
    );
  }

  #[test]
  fn stylesheet_animation_interpolates_corner_shape() {
    let stylesheet = StyleSheet::parse(
      "@keyframes morph { from { corner-shape: squircle } to { corner-shape: bevel } }",
    )
    .unwrap();

    let style = styled(|style| {
      style.misc1_data_mut().animation_name = AnimationNames::from_css_str("morph").unwrap();
      style.misc1_data_mut().animation_duration =
        AnimationDurations::from_css_str("1000ms").unwrap();
      style.misc1_data_mut().animation_timing_function =
        AnimationTimingFunctions::from_css_str("linear").unwrap();
      style.misc1_data_mut().animation_fill_mode =
        AnimationFillModes::from_css_str("both").unwrap();
    });

    let at = |time: u64| {
      animate(style.clone(), &stylesheet, time)
        .surround_data
        .corner_top_left_shape
    };

    assert_eq!(at(0), Superellipse::SQUIRCLE);
    assert_eq!(at(1000), Superellipse::BEVEL);

    let midpoint = at(500);

    assert!(
      midpoint.0 > 0.0 && midpoint.0 < 2.0,
      "expected value between bevel and squircle, got {}",
      midpoint.0
    );
  }

  #[test]
  fn parsing_leaves_keyframes_unmerged_until_a_thread_uses_them() {
    let sheet = StyleSheet::parse("@keyframes fade { 20%, 80% { opacity: 0 } }").unwrap();
    let rule = find_keyframes(&sheet, "fade", sizing().viewport).unwrap();
    assert!(rule.merged.get().is_none());

    let ready = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
      let first = scope.spawn(|| {
        ready.wait();
        rule.merged()
      });
      ready.wait();
      let second = rule.merged();
      assert!(std::ptr::eq(first.join().unwrap(), second));
      assert_eq!(second.points[0].offset, 0.2);
      assert_eq!(second.points[1].offset, 0.8);
    });
  }

  #[test]
  fn animation_samples_borrow_the_stylesheets_merged_points() {
    let (style, stylesheet) = linear_animation("50% { width: var(--width) }");
    let cloned = stylesheet.clone();
    let first = ElementAnimations::new(&style, &stylesheet, 250, &sizing()).unwrap();
    let second = ElementAnimations::new(&style, &cloned, 750, &sizing()).unwrap();

    assert!(std::ptr::eq(
      first.animations[0].points,
      second.animations[0].points,
    ));
  }

  #[test]
  fn an_animation_computes_only_the_keyframes_it_is_between() {
    let keyframes: String = (0..=100)
      .map(|percent| format!("{percent}% {{ width: {percent}px; opacity: 0.{percent} }}"))
      .collect();
    let (style, stylesheet) = linear_animation(&keyframes);
    let animations = ElementAnimations::new(&style, &stylesheet, 505, &sizing()).unwrap();
    let animation = &animations.animations[0];
    let mut styles = KeyframeStyles::new(animation, &style);

    for interval in animation.intervals(&animation.longhands) {
      styles.resolve(interval.from);
      styles.resolve(interval.to);
    }

    assert_eq!(animation.points.len(), 101);
    assert_eq!(styles.styles.len(), 2);
    assert_eq!(
      animate(style, &stylesheet, 505).box_data.width,
      Length::Px(50.5).into()
    );
  }

  /// At its start an animation samples the interval from its first keyframe, so a step that jumps
  /// at the start shows its first step there.
  /// <https://drafts.csswg.org/web-animations-1/#the-effect-value-of-a-keyframe-animation-effect>
  #[test]
  fn a_start_step_jumps_at_the_first_keyframe() {
    let stylesheet =
      StyleSheet::parse("@keyframes fade { from { opacity: 0 } to { opacity: 1 } }").unwrap();
    let style = styled(|style| {
      style.misc1_data_mut().animation_name = AnimationNames::from_css_str("fade").unwrap();
      style.misc1_data_mut().animation_duration =
        AnimationDurations::from_css_str("1000ms").unwrap();
      style.misc1_data_mut().animation_timing_function =
        AnimationTimingFunctions::from_css_str("steps(2, start)").unwrap();
    });
    let animated = animate(style, &stylesheet, 0);

    assert_eq!(animated.svg_data.opacity.0, 0.5);
  }

  /// A paused animation holds the frame at its start time, whatever the render's time.
  #[test]
  fn a_paused_animation_holds_its_start_time() {
    let (style, stylesheet) = linear_animation("from { opacity: 0 } to { opacity: 1 }");
    let paused = |delay: &str| {
      let mut style = style.clone();
      let animation = Rc::make_mut(&mut style.misc1_data);

      animation.animation_play_state = AnimationPlayStates::from_css_str("paused").unwrap();
      animation.animation_delay = AnimationDurations::from_css_str(delay).unwrap();
      animate(style, &stylesheet, 500).svg_data.opacity.0
    };

    assert_eq!(paused("0ms"), 0.0);
    assert_eq!(paused("-250ms"), 0.25);
  }

  /// A time past the float range saturates rather than turning infinite, so a forwards fill past
  /// its end holds the last keyframe, as Chromium 158 does with `calc(1e36s)` and `calc(-1e36s)`.
  #[test]
  fn a_huge_time_saturates() {
    let (mut style, stylesheet) = linear_animation("from { opacity: 0 } to { opacity: 1 }");
    let animation = Rc::make_mut(&mut style.misc1_data);

    animation.animation_duration = AnimationDurations::from_css_str("calc(1e36s)").unwrap();
    animation.animation_delay = AnimationDurations::from_css_str("calc(-1e36s)").unwrap();
    animation.animation_fill_mode = AnimationFillModes::from_css_str("forwards").unwrap();

    assert_eq!(animate(style, &stylesheet, 0).svg_data.opacity.0, 1.0);
  }

  /// A step easing takes its lower step on the side the iteration's direction plays away from:
  /// before the start played forwards, after the end played in reverse.
  /// <https://w3.org/TR/web-animations-1/#calculating-the-transformed-progress>
  #[test]
  fn a_reversed_step_takes_its_limit_from_the_playback_direction() {
    let (style, stylesheet) = linear_animation("from { opacity: 0 } to { opacity: 1 }");
    let reversed = |timing: &str, delay: &str, fill: &str, time| {
      let mut style = style.clone();
      let animation = Rc::make_mut(&mut style.misc1_data);

      animation.animation_timing_function = AnimationTimingFunctions::from_css_str(timing).unwrap();
      animation.animation_delay = AnimationDurations::from_css_str(delay).unwrap();
      animation.animation_fill_mode = AnimationFillModes::from_css_str(fill).unwrap();
      animation.animation_direction = AnimationDirections::from_css_str("reverse").unwrap();
      animate(style, &stylesheet, time).svg_data.opacity.0
    };

    assert_eq!(reversed("steps(2, start)", "0ms", "forwards", 1500), 0.0);
    assert_eq!(reversed("steps(2)", "500ms", "backwards", 0), 1.0);
  }

  /// A linear 1000ms animation of `keyframes` on a default style.
  fn linear_animation(keyframes: &str) -> (ComputedStyle, StyleSheet) {
    let stylesheet = StyleSheet::parse(&format!("@keyframes k {{ {keyframes} }}")).unwrap();
    let style = styled(|style| {
      style.misc1_data_mut().animation_name = AnimationNames::from_css_str("k").unwrap();
      style.misc1_data_mut().animation_duration =
        AnimationDurations::from_css_str("1000ms").unwrap();
      style.misc1_data_mut().animation_timing_function =
        AnimationTimingFunctions::from_css_str("linear").unwrap();
    });

    (style, stylesheet)
  }

  /// A keyframe that leaves a property out is skipped for it, so the property interpolates between
  /// the keyframes that declare it.
  /// <https://drafts.csswg.org/web-animations-1/#the-effect-value-of-a-keyframe-animation-effect>
  #[test]
  fn a_property_skips_the_keyframes_that_leave_it_out() {
    let (style, stylesheet) = linear_animation(
      "0% { opacity: 0; rotate: 0deg } 50% { rotate: 90deg } 100% { opacity: 1; rotate: 180deg }",
    );
    let animated = animate(style, &stylesheet, 250);

    assert_eq!(animated.svg_data.opacity.0, 0.25);
    assert_eq!(animated.misc3_data.rotate, Some(Angle::new(45.0)));
  }

  /// Blink's `RotateTransformOperation::Blend` and `CSSAngleInterpolationType` blend the specified
  /// degrees, so a keyframe past a turn spins rather than standing still.
  #[test]
  fn a_rotation_interpolates_its_specified_degrees() {
    let (style, stylesheet) = linear_animation(
      "from { rotate: 0deg; transform: rotate(0deg); filter: hue-rotate(0deg) } to { rotate: 720deg; transform: rotate(360deg); filter: hue-rotate(720deg) }",
    );
    let animated = animate(style, &stylesheet, 250);

    assert_eq!(animated.misc3_data.rotate, Some(Angle::new(180.0)));
    assert_eq!(
      animated.svg_data.transform,
      Some([Transform::Rotate(Angle::new(90.0))].into())
    );
    assert_eq!(
      animated.misc1_data.filter,
      vec![Filter::HueRotate(Angle::new(180.0))]
    );
  }

  /// Tailwind's theme.css `@keyframes spin { to { transform: rotate(360deg) } }`.
  #[test]
  fn tailwind_spin_turns_once_a_second() {
    let style = styled(|style| {
      style.misc1_data_mut().animation_name = AnimationNames::from_css_str("spin").unwrap();
      style.misc1_data_mut().animation_duration =
        AnimationDurations::from_css_str("1000ms").unwrap();
      style.misc1_data_mut().animation_timing_function =
        AnimationTimingFunctions::from_css_str("linear").unwrap();
    });
    let at = |time| {
      animate(style.clone(), &StyleSheet::default(), time)
        .svg_data
        .transform
        .clone()
    };

    assert_eq!(at(250), Some([Transform::Rotate(Angle::new(90.0))].into()));
    assert_eq!(at(500), Some([Transform::Rotate(Angle::new(180.0))].into()));
  }

  /// A keyframe's `animation-timing-function` eases the interval it starts.
  /// <https://drafts.csswg.org/css-animations-1/#keyframes>
  #[test]
  fn a_keyframe_timing_function_eases_the_interval_it_starts() {
    let (style, stylesheet) = linear_animation(
      "from { opacity: 0; animation-timing-function: steps(1, end) } 50% { opacity: 0.5 } to { opacity: 1 }",
    );
    let at = |time| animate(style.clone(), &stylesheet, time).svg_data.opacity.0;

    assert_eq!(at(250), 0.0);
    assert_eq!(at(750), 0.75);
  }

  /// Keyframes at one offset with different timing functions stay apart, so each eases only the
  /// longhands it declares.
  #[test]
  fn a_keyframe_timing_function_eases_only_its_own_declarations() {
    let (style, stylesheet) = linear_animation(
      "0% { opacity: 0 } 0% { rotate: 0deg; animation-timing-function: steps(1, end) } 100% { opacity: 1; rotate: 90deg }",
    );
    let animated = animate(style, &stylesheet, 500);

    assert_eq!(animated.svg_data.opacity.0, 0.5);
    assert_eq!(animated.misc3_data.rotate, Some(Angle::new(0.0)));
  }

  /// Each keyframe has its own timing function here, and the last one at an offset wins.
  #[test]
  fn many_keyframes_at_one_offset_take_the_last() {
    let keyframes: String = (1..=20_000)
      .map(|steps| {
        format!("0% {{ opacity: 0.{steps:05}; animation-timing-function: steps({steps}) }}")
      })
      .collect();
    let (style, stylesheet) = linear_animation(&format!(
      "{keyframes} 0% {{ opacity: 0; animation-timing-function: steps(1, end) }} 0% {{ rotate: 0deg }} to {{ opacity: 1; rotate: 90deg }}"
    ));
    let animated = animate(style, &stylesheet, 500);

    assert_eq!(animated.svg_data.opacity.0, 0.0);
    assert_eq!(animated.misc3_data.rotate, Some(Angle::new(45.0)));
  }

  /// `style` with every animation it runs at `time` applied.
  fn animate(style: ComputedStyle, stylesheet: &StyleSheet, time: u64) -> ComputedStyle {
    let animations =
      ElementAnimations::new(&style, stylesheet, time, &sizing()).expect("an animation runs");
    let longhands = animations.longhands();

    let mut style = style;

    animations.apply(&mut style, &longhands, &sizing(), current_color().into());
    style
  }

  fn sizing() -> SizingContext {
    SizingContext::builder()
      .viewport(Viewport::new((200, 100)))
      .font_size(16.0)
      .line_height(0.0)
      .ch(16.0 / 2.0)
      .ex(16.0 / 2.0)
      .build()
  }

  fn current_color() -> Color {
    Color([10, 20, 30, 255])
  }

  #[derive(Clone, Copy, Debug, PartialEq)]
  struct Dummy(u8);

  impl ComputedValue for Dummy {}

  #[test]
  fn animatable_default_flips_at_half_progress() {
    let target = blend(&Dummy(3), &Dummy(7), 0.25);
    assert_eq!(target, Dummy(3));

    let target = blend(&Dummy(3), &Dummy(7), 0.5);
    assert_eq!(target, Dummy(7));
  }

  #[test]
  fn animation_keyword_lists_remain_discrete() {
    fn interpolate<T: ComputedValue>(from: T, to: T, progress: f32) -> T {
      blend(&from, &to, progress)
    }

    macro_rules! assert_discrete_list {
      ($type:ty; [$($from:expr),*]; [$($to:expr),*]) => {
        let from: $type = Box::from([$($from),*]);
        let to: $type = Box::from([$($to),*]);

        assert_eq!(interpolate(from.clone(), to.clone(), 0.49), from);
        assert_eq!(interpolate(from.clone(), to.clone(), 0.5), to);
      };
    }

    assert_discrete_list!(
      AnimationDirections;
      [AnimationDirection::Normal, AnimationDirection::Reverse];
      [AnimationDirection::Alternate, AnimationDirection::AlternateReverse]
    );
    assert_discrete_list!(
      AnimationDirections;
      [AnimationDirection::Normal];
      [AnimationDirection::Reverse, AnimationDirection::Alternate]
    );
    assert_discrete_list!(
      AnimationFillModes;
      [AnimationFillMode::None, AnimationFillMode::Forwards];
      [AnimationFillMode::Backwards, AnimationFillMode::Both]
    );
    assert_discrete_list!(
      AnimationFillModes;
      [AnimationFillMode::None];
      [AnimationFillMode::Forwards, AnimationFillMode::Both]
    );
    assert_discrete_list!(
      AnimationPlayStates;
      [AnimationPlayState::Running, AnimationPlayState::Paused];
      [AnimationPlayState::Paused, AnimationPlayState::Running]
    );
    assert_discrete_list!(
      AnimationPlayStates;
      [AnimationPlayState::Running];
      [AnimationPlayState::Paused, AnimationPlayState::Running]
    );
  }

  #[test]
  fn blend_modes_repeat_to_lcm() {
    let from: BlendModes = Box::from([BlendMode::Normal, BlendMode::Multiply]);
    let to: BlendModes = Box::from([BlendMode::Screen, BlendMode::Overlay, BlendMode::Darken]);
    let value = blend(&from, &to, 0.5);

    assert_eq!(
      value.as_ref(),
      [
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
      ]
    );
  }

  #[test]
  fn length_interpolates_continuously() {
    let target = blend(&Length::Px(10.0), &Length::Px(30.0), 0.25);
    assert_eq!(target, Length::Px(15.0));
  }

  #[test]
  fn a_length_blends_into_a_percentage_of_the_box_it_lands_on() {
    let blend = |from: Length, to: Length| {
      Length::interpolated(&from, &to, 0.25, &sizing(), current_color().into())
        .to_px(&sizing(), 80.0)
    };

    assert_eq!(blend(Length::Px(8.0), Length::Percentage(50.0)), 16.0);
    assert_eq!(blend(Length::Percentage(50.0), Length::Em(1.0)), 34.0);
  }

  #[test]
  fn units_blend_in_css_pixels() {
    let sizing = SizingContext::builder()
      .viewport(Viewport::new((200, 100)).with_device_pixel_ratio(2.0))
      .font_size(32.0)
      .build();

    assert_eq!(
      Length::interpolated(
        &Length::Px(0.0),
        &Length::Em(1.0),
        0.5,
        &sizing,
        current_color().into()
      ),
      Length::Px(8.0)
    );
  }

  #[test]
  fn an_option_without_a_missing_value_flips_halfway() {
    let target = blend(&Some(BorderStyle::Dashed), &None, 0.25);
    assert_eq!(target, Some(BorderStyle::Dashed));

    let target = blend(&Some(BorderStyle::Dashed), &None, 0.75);
    assert_eq!(target, None);
  }

  #[test]
  fn background_position_interpolates_components() {
    let target = blend(
      &PositionValue(SpacePair::from_pair(
        PositionComponent::KeywordX(PositionKeywordX::Left),
        PositionComponent::KeywordY(PositionKeywordY::Top),
      )),
      &PositionValue(SpacePair::from_pair(
        PositionComponent::KeywordX(PositionKeywordX::Right),
        PositionComponent::KeywordY(PositionKeywordY::Bottom),
      )),
      0.5,
    );

    assert_eq!(
      target,
      PositionValue(SpacePair::from_pair(
        PositionComponent::Length(Length::Percentage(50.0)),
        PositionComponent::Length(Length::Percentage(50.0)),
      ))
    );
  }

  #[test]
  fn border_radius_interpolates_via_container_impls() {
    let target = blend(&BorderRadius::from(4.0), &BorderRadius::from(12.0), 0.5);

    assert_eq!(target, BorderRadius::from(8.0));
  }

  #[test]
  fn percentage_number_interpolates() {
    let target = blend(&PercentageNumber(0.2), &PercentageNumber(0.6), 0.5);

    assert!((target.0 - 0.4).abs() < f32::EPSILON);
  }

  #[test]
  fn option_angle_interpolates_inner_angle() {
    let target = blend(&Some(Angle::new(0.0)), &Some(Angle::new(90.0)), 0.5);

    assert_eq!(target, Some(Angle::new(45.0)));
  }

  #[test]
  fn scale_interpolates_from_none_as_identity() {
    let target = blend(
      &None,
      &Some(SpacePair::from_single(PercentageNumber(2.0))),
      0.5,
    );

    assert_eq!(target, Some(SpacePair::from_single(PercentageNumber(1.5))));
  }

  #[test]
  fn aspect_ratio_interpolates_the_logarithms_of_its_ratios() {
    let halfway = |from, to| blend(&from, &to, 0.5);

    assert_matches!(
      halfway(AspectRatio::Ratio(1.0), AspectRatio::Ratio(4.0)),
      AspectRatio::Ratio(ratio) if (ratio - 2.0).abs() < 1e-6
    );
    assert_matches!(
      halfway(AspectRatio::AutoRatio(1.0), AspectRatio::AutoRatio(4.0)),
      AspectRatio::AutoRatio(ratio) if (ratio - 2.0).abs() < 1e-6
    );
  }

  #[test]
  fn font_stretch_interpolates_percentages() {
    let target = blend(
      &FontStretch::from_percentage(0.75),
      &FontStretch::from_percentage(1.25),
      0.5,
    );

    assert!((target.percentage() - 1.0).abs() < f32::EPSILON);
  }

  #[test]
  fn font_weight_interpolates_numeric_values() {
    let target = blend(&FontWeight::from(400.0), &FontWeight::from(700.0), 0.5);

    assert!((target.value() - 550.0).abs() < f32::EPSILON);
  }

  #[test]
  fn text_decoration_thickness_interpolates_lengths() {
    let target = blend(
      &TextDecorationThickness::Length(Length::Px(2.0)),
      &TextDecorationThickness::Length(Length::Px(10.0)),
      0.25,
    );

    assert_eq!(target, TextDecorationThickness::Length(Length::Px(4.0)));
  }

  #[test]
  fn flex_grow_interpolates_numeric_values() {
    let target = blend(&FlexGrow(1.0), &FlexGrow(3.0), 0.5);

    assert!((target.0 - 2.0).abs() < f32::EPSILON);
  }

  #[test]
  fn transform_translate_interpolates_lengths() {
    let target = blend(
      &Transform::Translate(Length::Px(0.0), Length::Px(10.0)),
      &Transform::Translate(Length::Px(20.0), Length::Px(30.0)),
      0.5,
    );

    assert_eq!(
      target,
      Transform::Translate(Length::Px(10.0), Length::Px(20.0))
    );
  }

  #[test]
  fn translate_interpolates_none_as_no_movement() {
    let moved = Some(SpacePair::from_pair(Length::Px(100.0), Length::Px(40.0)));
    let quarter = |from, to| {
      Option::<SpacePair<Length>>::interpolated(from, to, 0.25, &sizing(), current_color().into())
    };

    assert_eq!(
      quarter(&None, &moved),
      Some(SpacePair::from_pair(Length::Px(25.0), Length::Px(10.0)))
    );
    assert_eq!(
      quarter(&moved, &None),
      Some(SpacePair::from_pair(Length::Px(75.0), Length::Px(30.0)))
    );
    assert_eq!(quarter(&None, &None), None);
  }

  #[test]
  fn background_size_interpolates_explicit_lengths() {
    let target = blend(
      &BackgroundSize::Explicit {
        width: Length::Px(10.0),
        height: Length::Px(20.0),
      },
      &BackgroundSize::Explicit {
        width: Length::Px(30.0),
        height: Length::Px(60.0),
      },
      0.5,
    );

    assert_eq!(
      target,
      BackgroundSize::Explicit {
        width: Length::Px(20.0),
        height: Length::Px(40.0),
      }
    );
  }

  #[test]
  fn box_shadow_interpolates_lengths_and_color() {
    let target = blend(
      &BoxShadow {
        inset: false,
        offset_x: Length::Px(0.0),
        offset_y: Length::Px(10.0),
        blur_radius: Length::Px(20.0),
        spread_radius: Length::Px(30.0),
        color: ColorInput::from(Color([0, 0, 0, 255])),
      },
      &BoxShadow {
        inset: false,
        offset_x: Length::Px(20.0),
        offset_y: Length::Px(30.0),
        blur_radius: Length::Px(40.0),
        spread_radius: Length::Px(50.0),
        color: ColorInput::from(Color([200, 100, 50, 255])),
      },
      0.5,
    );

    assert_eq!(
      target,
      BoxShadow {
        inset: false,
        offset_x: Length::Px(10.0),
        offset_y: Length::Px(20.0),
        blur_radius: Length::Px(30.0),
        spread_radius: Length::Px(40.0),
        color: ColorInput::from(Color([100, 50, 25, 255])),
      }
    );
  }

  #[test]
  fn text_shadow_interpolates_lengths_and_color() {
    let target = blend(
      &TextShadow {
        offset_x: Length::Px(0.0),
        offset_y: Length::Px(10.0),
        blur_radius: Length::Px(20.0),
        color: ColorInput::from(Color([0, 0, 0, 255])),
      },
      &TextShadow {
        offset_x: Length::Px(20.0),
        offset_y: Length::Px(30.0),
        blur_radius: Length::Px(40.0),
        color: ColorInput::from(Color([200, 100, 50, 255])),
      },
      0.5,
    );

    assert_eq!(
      target,
      TextShadow {
        offset_x: Length::Px(10.0),
        offset_y: Length::Px(20.0),
        blur_radius: Length::Px(30.0),
        color: ColorInput::from(Color([100, 50, 25, 255])),
      }
    );
  }

  #[test]
  fn filter_blur_interpolates_lengths() {
    let target = blend(
      &Filter::Blur(Length::Px(4.0)),
      &Filter::Blur(Length::Px(12.0)),
      0.5,
    );

    assert_eq!(target, Filter::Blur(Length::Px(8.0)));
  }

  #[test]
  fn backwards_fill_samples_from_before_the_active_phase() {
    let sample = sample_animation_progress(
      0.0,
      1000.0,
      500.0,
      AnimationIterationCount::Number(1.0),
      AnimationDirection::Normal,
      AnimationFillMode::Backwards,
    )
    .expect("backwards fill applies during the delay");

    assert_eq!(sample.progress, 0.0);
    assert!(sample.before);
  }

  #[test]
  fn animation_progress_uses_next_iteration_start_at_boundaries() {
    let progress = sample_animation_progress(
      1000.0,
      1000.0,
      0.0,
      AnimationIterationCount::Infinite,
      AnimationDirection::Alternate,
      AnimationFillMode::Both,
    );

    assert_eq!(progress.map(|sample| sample.progress), Some(1.0));
  }

  #[test]
  fn animation_progress_keeps_final_state_after_finite_completion() {
    let progress = sample_animation_progress(
      2000.0,
      1000.0,
      0.0,
      AnimationIterationCount::Number(2.0),
      AnimationDirection::Alternate,
      AnimationFillMode::Forwards,
    );

    assert_eq!(progress.map(|sample| sample.progress), Some(0.0));
  }

  #[test]
  fn animation_progress_keeps_fractional_final_iteration_state() {
    let progress = sample_animation_progress(
      1500.0,
      1000.0,
      0.0,
      AnimationIterationCount::Number(1.5),
      AnimationDirection::Normal,
      AnimationFillMode::Forwards,
    );

    assert_eq!(progress.map(|sample| sample.progress), Some(0.5));
  }

  /// <https://w3.org/TR/web-animations-1/#calculating-the-simple-iteration-progress>
  #[test]
  fn animation_progress_starts_the_next_iteration_at_an_inner_boundary() {
    let progress = sample_animation_progress(
      1000.0,
      1000.0,
      0.0,
      AnimationIterationCount::Infinite,
      AnimationDirection::Normal,
      AnimationFillMode::Both,
    );

    assert_eq!(progress.map(|sample| sample.progress), Some(0.0));
  }

  /// <https://w3.org/TR/web-animations-1/#calculating-the-simple-iteration-progress>
  #[test]
  fn a_zero_iteration_animation_fills_forwards_with_its_start() {
    let sample = |direction| {
      sample_animation_progress(
        500.0,
        1000.0,
        0.0,
        AnimationIterationCount::Number(0.0),
        direction,
        AnimationFillMode::Forwards,
      )
      .map(|sample| sample.progress)
    };

    assert_eq!(sample(AnimationDirection::Normal), Some(0.0));
    assert_eq!(sample(AnimationDirection::Reverse), Some(1.0));
  }

  #[test]
  fn a_zero_duration_animation_fills_only_forwards() {
    let sample = |fill_mode| {
      sample_animation_progress(
        0.0,
        0.0,
        0.0,
        AnimationIterationCount::Number(1.0),
        AnimationDirection::Normal,
        fill_mode,
      )
      .map(|sample| sample.progress)
    };

    assert_eq!(sample(AnimationFillMode::None), None);
    assert_eq!(sample(AnimationFillMode::Backwards), None);
    assert_eq!(sample(AnimationFillMode::Forwards), Some(1.0));
    assert_eq!(sample(AnimationFillMode::Both), Some(1.0));
  }

  #[test]
  fn the_winning_rule_is_selected_for_each_viewport() {
    let css = "
      @layer first, second;
      @layer second { @keyframes pulse { from { opacity: 0 } } }
      @layer first { @keyframes pulse { 10% { opacity: 0 } } }
      @supports (display: grid) { @keyframes pulse { 20% { opacity: 0 } } }
      @supports (unknown-prop: nope) { @keyframes pulse { 25% { opacity: 0 } } }
      @media (min-width: 100px) { @keyframes pulse { 40% { opacity: 0 } } }
      @media (min-width: 200px) { @keyframes pulse { 60% { opacity: 0 } } }
    ";
    let sheet = StyleSheet::parse(css).unwrap();
    let offset = |sheet: &StyleSheet, width| {
      find_keyframes(sheet, "pulse", Viewport::new((width, 100)))
        .unwrap()
        .merged()
        .points[0]
        .offset
    };

    for (width, expected) in [(150, 0.4), (250, 0.6), (250, 0.6), (150, 0.4), (50, 0.2)] {
      assert_eq!(offset(&sheet, width), expected);
      assert_eq!(
        offset(&sheet, width),
        offset(&StyleSheet::parse(css).unwrap(), width)
      );
    }
  }

  #[test]
  fn indexed_keyframes_preserve_source_order_in_layers() {
    let sheet = StyleSheet::parse(
      "@layer first, second;
       @layer second { @keyframes pulse { from { opacity: 0 } } }
       @layer first { @keyframes pulse { 25% { opacity: 0 } } }",
    )
    .unwrap();
    let rule = find_keyframes(&sheet, "pulse", sizing().viewport).unwrap();
    assert_eq!(rule.merged().points[0].offset, 0.25);
  }

  /// Blink's `StyleResolver::FindKeyframesRule` matches a keyframes name exactly.
  #[test]
  fn a_keyframes_name_matches_case_sensitively() {
    let stylesheet = StyleSheet::parse("@keyframes Fade { from { opacity: 0 } }").unwrap();
    let viewport = sizing().viewport;

    assert!(find_keyframes(&stylesheet, "Fade", viewport).is_some());
    assert!(find_keyframes(&stylesheet, "fade", viewport).is_none());
    assert!(find_keyframes(&stylesheet, "Spin", viewport).is_none());
  }

  #[test]
  fn the_animations_of_tailwinds_theme_have_keyframes() {
    let stylesheet = StyleSheet::default();

    for name in ["spin", "ping", "pulse", "bounce"] {
      assert!(
        find_keyframes(&stylesheet, name, sizing().viewport).is_some(),
        "{name}"
      );
    }
  }

  #[test]
  fn vec_animates_pairwise() {
    let values = blend(
      &vec![Length::Px(0.0), Length::Px(10.0)],
      &vec![Length::Px(20.0), Length::Px(30.0)],
      0.5,
    );

    assert_eq!(values, vec![Length::Px(10.0), Length::Px(20.0)]);
  }

  #[test]
  fn boxed_background_lists_animate_repeatable_lists_to_lcm_length() {
    let values: Box<[BackgroundSize]> = blend(
      &[BackgroundSize::Explicit {
        width: Length::Px(10.0),
        height: Length::Px(20.0),
      }]
      .into(),
      &[
        BackgroundSize::Explicit {
          width: Length::Px(30.0),
          height: Length::Px(40.0),
        },
        BackgroundSize::Explicit {
          width: Length::Px(50.0),
          height: Length::Px(60.0),
        },
      ]
      .into(),
      0.5,
    );

    assert_eq!(
      values,
      [
        BackgroundSize::Explicit {
          width: Length::Px(20.0),
          height: Length::Px(30.0),
        },
        BackgroundSize::Explicit {
          width: Length::Px(30.0),
          height: Length::Px(40.0),
        },
      ]
      .into()
    );
  }

  #[test]
  fn gradient_lists_of_other_lengths_animate_discretely_as_a_whole() {
    let list = |length| {
      BackgroundImages::from_css_str(&vec!["linear-gradient(red, blue)"; length].join(","))
        .expect("parses")
    };

    assert_eq!(blend(&list(31), &list(32), 0.25), list(31));
    assert_eq!(blend(&list(31), &list(32), 0.5), list(32));
  }

  #[test]
  fn boxed_transform_lists_pad_to_longest_with_neutral_values() {
    let values: Box<[Transform]> = blend(
      &[Transform::Scale(1.0, 1.0)].into(),
      &[Transform::Scale(2.0, 2.0), Transform::Scale(4.0, 4.0)].into(),
      0.5,
    );

    assert_eq!(
      values,
      [Transform::Scale(1.5, 1.5), Transform::Scale(2.5, 2.5)].into()
    );
  }

  #[test]
  fn apply_interpolated_properties_only_updates_masked_fields() {
    let mut base_style = styled(|style| {
      style.box_data_mut().width = Length::Px(10.0).into();
      style.box_data_mut().height = Length::Px(20.0).into();
    });
    let from = styled(|style| {
      style.box_data_mut().width = Length::Px(10.0).into();
      style.box_data_mut().height = Length::Px(100.0).into();
    });
    let to = styled(|style| {
      style.box_data_mut().width = Length::Px(30.0).into();
      style.box_data_mut().height = Length::Px(200.0).into();
    });

    apply(&mut base_style, &from, &to, LonghandId::Width, 0.5);

    assert_eq!(base_style.box_data.width, Length::Px(20.0).into());
    assert_eq!(base_style.box_data.height, Length::Px(20.0).into());
  }

  /// Blink's `InterpolableLength` blends a math function before the property's range applies, so
  /// `calc(10% - 100px)` at a 200px basis takes part as -80px, and the result clamps at 0.
  #[test]
  fn a_non_negative_length_interpolates_unclamped_then_clamps() {
    let padding = |padding_left: Length| {
      styled(|style| {
        style.box_data_mut().padding_left = padding_left;
      })
    };
    let Some(Some(negative)) = Length::from_css_str("calc(10% - 100px)")
      .ok()
      .map(NonNegative::non_negative)
    else {
      panic!("calc(10% - 100px) did not parse");
    };
    let interpolated = |from: &ComputedStyle, to: &ComputedStyle, progress: f32| {
      let mut style = ComputedStyle::default();

      apply(&mut style, from, to, LonghandId::PaddingLeft, progress);
      style.box_data.padding_left.clone()
    };

    let to = padding(Length::Px(100.0));
    let blended =
      |progress| interpolated(&padding(negative.clone()), &to, progress).to_px(&sizing(), 200.0);

    assert_eq!(blended(0.5), 10.0);
    assert_eq!(blended(0.25), 0.0);
    assert_eq!(
      interpolated(&padding(Length::Px(0.0)), &padding(Length::Px(100.0)), -0.5),
      Length::Px(0.0)
    );
  }

  #[test]
  fn apply_interpolated_properties_interpolates_rotate_from_implicit_none() {
    let mut base_style = ComputedStyle::default();
    let from = ComputedStyle::default();
    let to = styled(|style| {
      style.misc3_data_mut().rotate = Some(Angle::new(45.0));
    });

    apply(&mut base_style, &from, &to, LonghandId::Rotate, 0.5);

    assert_eq!(base_style.misc3_data.rotate, Some(Angle::new(22.5)));
  }

  #[test]
  fn apply_interpolated_properties_interpolates_flex_grow_from_implicit_zero() {
    let mut base_style = ComputedStyle::default();
    let from = ComputedStyle::default();
    let to = styled(|style| {
      style.misc1_data_mut().flex_grow = Some(FlexGrow(4.0));
    });

    apply(&mut base_style, &from, &to, LonghandId::FlexGrow, 0.5);

    assert_eq!(base_style.misc1_data.flex_grow, Some(FlexGrow(2.0)));
  }

  #[test]
  fn apply_interpolated_properties_interpolates_flex_shrink_from_implicit_one() {
    let mut base_style = ComputedStyle::default();
    let from = ComputedStyle::default();
    let to = styled(|style| {
      style.misc2_data_mut().flex_shrink = Some(FlexGrow(3.0));
    });

    apply(&mut base_style, &from, &to, LonghandId::FlexShrink, 0.5);

    assert_eq!(base_style.misc2_data.flex_shrink, Some(FlexGrow(2.0)));
  }

  #[test]
  fn apply_interpolated_properties_interpolates_text_stroke_width_from_implicit_zero() {
    let mut base_style = ComputedStyle::default();
    let from = ComputedStyle::default();
    let to = styled(|style| {
      style.misc_inherited1_data_mut().webkit_text_stroke_width = Some(Length::Px(6.0));
    });

    for (progress, expected) in [(0.5, 3.0), (-0.5, 0.0)] {
      apply(
        &mut base_style,
        &from,
        &to,
        LonghandId::WebkitTextStrokeWidth,
        progress,
      );

      assert_eq!(
        base_style.misc_inherited1_data.webkit_text_stroke_width,
        Some(Length::Px(expected))
      );
    }
  }

  #[test]
  fn apply_interpolated_properties_interpolates_text_stroke_color_from_current_color() {
    let mut base_style = ComputedStyle::default();
    let from = ComputedStyle::default();
    let to = styled(|style| {
      style.misc_inherited1_data_mut().webkit_text_stroke_color =
        Some(ColorInput::from(Color([110, 120, 130, 255])));
    });

    apply(
      &mut base_style,
      &from,
      &to,
      LonghandId::WebkitTextStrokeColor,
      0.5,
    );

    assert_eq!(
      base_style.misc_inherited1_data.webkit_text_stroke_color,
      Some(ColorInput::from(Color([60, 70, 80, 255])))
    );
  }

  #[test]
  fn apply_interpolated_properties_interpolates_text_fill_color_from_style_color() {
    let mut base_style = ComputedStyle::default();
    let from = styled(|style| {
      style.inherited_data_mut().color = ColorInput::from(Color([20, 40, 60, 255]));
    });
    let to = styled(|style| {
      style.inherited_data_mut().color = ColorInput::from(Color([20, 40, 60, 255]));
      style.misc_inherited1_data_mut().webkit_text_fill_color =
        Some(ColorInput::from(Color([120, 140, 160, 255])));
    });

    apply(
      &mut base_style,
      &from,
      &to,
      LonghandId::WebkitTextFillColor,
      0.5,
    );

    assert_eq!(
      base_style.misc_inherited1_data.webkit_text_fill_color,
      Some(ColorInput::from(Color([70, 90, 110, 255])))
    );
  }

  #[test]
  fn text_indent_interpolates_amount_continuously() {
    let from = TextIndent {
      amount: Length::Px(10.0),
      each_line: false,
      hanging: false,
    };
    let to = TextIndent {
      amount: Length::Px(30.0),
      each_line: true,
      hanging: true,
    };

    let target = blend(&from, &to, 0.25);
    assert_eq!(target.amount, Length::Px(15.0));
    assert!(!target.each_line);
    assert!(!target.hanging);

    let target = blend(&from, &to, 0.75);
    assert_eq!(target.amount, Length::Px(25.0));
    assert!(target.each_line);
    assert!(target.hanging);
  }

  #[test]
  fn resolved_animation_spans_matches_keyframe_lookup_and_delayed_zero_duration_fills() {
    use super::{AnimationSpan, resolved_animation_spans};

    let sheet = StyleSheet::parse_loosy(
      r#"
      @keyframes show { to { opacity: 1; } }
      @media print { @keyframes print-only { to { opacity: 1; } } }
      "#,
    );

    let screen_sizing = SizingContext::for_media(Viewport::new((400, 300)));
    let print_sizing = SizingContext::for_media(Viewport::print_page(crate::geometry::Size {
      width: 400.0,
      height: 300.0,
    }));

    let mut style = ComputedStyle::default();
    let misc = &mut **Rc::make_mut(&mut style.misc1_data);
    misc.animation_name = Box::new([
      Some("missing".to_owned()),
      Some("print-only".to_owned()),
      Some("show".to_owned()),
      Some("show".to_owned()),
      Some("spin".to_owned()),
    ]);
    misc.animation_duration = Box::new([
      AnimationTime::Seconds(10.0),
      AnimationTime::Seconds(2.0),
      AnimationTime::Seconds(0.0),
      AnimationTime::Seconds(0.0),
      AnimationTime::Seconds(1.0),
    ]);
    misc.animation_delay = Box::new([
      AnimationTime::Seconds(0.0),
      AnimationTime::Seconds(0.0),
      AnimationTime::Seconds(1.0),
      AnimationTime::Seconds(1.0),
      AnimationTime::Seconds(0.0),
    ]);
    misc.animation_fill_mode = Box::new([
      AnimationFillMode::None,
      AnimationFillMode::Forwards,
      AnimationFillMode::Forwards,
      AnimationFillMode::None,
      AnimationFillMode::None,
    ]);
    misc.animation_iteration_count = Box::new([
      AnimationIterationCount::Number(1.0),
      AnimationIterationCount::Number(1.0),
      AnimationIterationCount::Number(1.0),
      AnimationIterationCount::Number(1.0),
      AnimationIterationCount::Infinite,
    ]);

    let screen_spans: Vec<AnimationSpan> =
      resolved_animation_spans(&style, &sheet, &screen_sizing).collect();
    assert_eq!(
      screen_spans,
      vec![
        AnimationSpan::Finite {
          start_ms: 1000,
          end_ms: 1000,
        },
        AnimationSpan::Static,
        AnimationSpan::Infinite {
          start_ms: 0,
          cycle_ms: 1000,
          aligned: true,
        },
      ]
    );

    let print_spans: Vec<AnimationSpan> =
      resolved_animation_spans(&style, &sheet, &print_sizing).collect();
    assert_eq!(
      print_spans[0],
      AnimationSpan::Finite {
        start_ms: 0,
        end_ms: 2000,
      }
    );
  }

  #[test]
  fn finite_span_end_agrees_with_sampler_after_phase_under_f32_rounding() {
    use super::{AnimationPhase, AnimationSpan, AnimationTiming};

    // In f32, `999.0 + 1.00001` rounds down to `1000.0`, yet `1000.0 - 999.0 == 1.0 < 1.00001`
    // stays in the Active phase (where `step-end` still holds the start value). The span's
    // `end_ms` must land at 1001ms where the sampler actually reaches `After`.
    let timing = AnimationTiming {
      duration_ms: 1.00001,
      delay_ms: 999.0,
      iteration_count: AnimationIterationCount::Number(1.0),
      direction: AnimationDirection::Normal,
      fill_mode: AnimationFillMode::Forwards,
      play_state: AnimationPlayState::Running,
    };
    assert_eq!(timing.phase(1000.0), AnimationPhase::Active);
    assert_eq!(timing.phase(1001.0), AnimationPhase::After);
    assert_eq!(
      timing.span(),
      AnimationSpan::Finite {
        start_ms: 999,
        end_ms: 1001,
      }
    );
    let settled = timing.sample_at(1001).unwrap();
    assert_eq!(settled.progress, 1.0);
    assert!(!settled.before);
  }
}
