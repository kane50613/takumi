//! Blink's [`StyleResolver`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/css/resolver/style_resolver.h):
//! the style an element computes under its parent.

#[cfg(feature = "fragmentation")]
use std::sync::Arc;
use std::{borrow::Cow, rc::Rc};

use crate::{
  context::{BoxStyle, ResolvedStyle},
  fonts::{font_description::FontFallbackKey, font_fallback_list::FontFallbackList},
  layout::{
    node::{HtmlTag, Node, NodeStyleLayers},
    table::TABLE_CELL_TAGS,
  },
  matching::{MatchedDeclarations, MatchedDeclarationsView},
  resources::font::PrimaryFontMetrics,
  style::{
    AbsoluteColor, AnimationOrigin, CascadeOrigin, CascadeSource, ComputedStyle, ComputedValue,
    ElementAnimations, FontUnits, HostReads, Length, LineHeight, LonghandId, MatchResult,
    MatchedStyle, MatchedStyleCache, MatchedStyleKey, PropertyMask, Registrations, SizingContext,
    StyleDeclaration,
  },
  viewport::ColorScheme,
};
#[cfg(feature = "fragmentation")]
use crate::{
  layout::node::NodeKind,
  matching::{MatchRoot, match_stylesheets_in_containers, page_root_is_local},
  style::{Display, Style as NodeStyle, StyleDeclarationBlock, rules::page_rule::PageContext},
};

pub(super) fn registered_custom_property_parent_style<'a>(
  parent_style: &'a ComputedStyle,
  registrations: &Registrations,
) -> Cow<'a, ComputedStyle> {
  // Every element below the first to take the registrations carries them already, and
  // `inherited` hands a child each one's value from there.
  if registrations.is_empty() || parent_style.custom_properties.registers(registrations) {
    return Cow::Borrowed(parent_style);
  }

  let mut adjusted_parent = parent_style.clone();

  adjusted_parent
    .custom_properties
    .register_in_scope(registrations);
  Cow::Owned(adjusted_parent)
}

#[cfg(feature = "animation")]
struct StartingStyleContext<'a, 'b, 'c, 's> {
  layers: &'a NodeStyleLayers,
  directions: &'b [Option<StyleDeclaration>; 4],
  matched: MatchedDeclarationsView<'a>,
  declarations: &'c MatchResult<'b>,
  animations: Option<&'c ElementAnimations<'s>>,
  inherited_parent: &'c ComputedStyle,
  is_document_root: bool,
}

impl BoxStyle {
  /// The fallback list of `style`'s font at `font_size`, shared across the render.
  pub(crate) fn fallback_list(
    &self,
    style: &ComputedStyle,
    font_size: f32,
  ) -> Rc<FontFallbackList> {
    self.resources.font_fallback_list(&FontFallbackKey {
      family: style.inherited_data.font_family.clone(),
      selection: style.font_selection(font_size, self.zoom()),
      computed_size: font_size,
      specified_size: font_size,
    })
  }

  /// Blink's `ComputedStyle::GetFontHeight` source: the metrics of `style`'s primary font at
  /// `font_size`.
  pub(crate) fn primary_font_metrics(
    &self,
    style: &ComputedStyle,
    font_size: f32,
  ) -> Option<PrimaryFontMetrics> {
    self
      .fallback_list(style, font_size)
      .primary_simple_font_data()?
      .font_metrics()
  }

  #[inline(always)]
  fn resolve_line_height(style: &mut ComputedStyle, sizing: &SizingContext) {
    if let LineHeight::Length(length) = &style.inherited_data.line_height
      && !matches!(length, Length::Px(_))
    {
      style.inherited_data_mut().line_height =
        LineHeight::Length(Length::Px(sizing.to_css(sizing.line_height)));
    }
  }

  #[cfg(feature = "animation")]
  #[inline(never)]
  fn resolve_starting_style_transitions(
    &self,
    style: &mut ComputedStyle,
    sizing: &mut SizingContext,
    ctx: StartingStyleContext<'_, '_, '_, '_>,
  ) -> crate::style::TransitionSpan {
    let before_decls = Self::match_result(ctx.layers, ctx.directions, ctx.matched, true);
    let (mut before, before_set) =
      before_decls.cascade(ctx.inherited_parent, ctx.is_document_root, None);
    let before_sizing = self.child_sizing(&before, self.cascade_sizing(), ctx.is_document_root);
    Self::resolve_line_height(&mut before, &before_sizing);
    before.make_computed(&before_sizing, &before_set);

    let active_keyframes = ctx
      .animations
      .map(|animations| {
        let rtl = style.inherited_data.direction == crate::style::Direction::Rtl;
        let mut mask = PropertyMask::new();
        for longhand in animations.longhands().iter() {
          mask.insert(longhand.physical(rtl));
        }
        let mut important = PropertyMask::new();
        for longhand in ctx.declarations.important_longhands().iter() {
          important.insert(longhand.physical(rtl));
        }
        mask.difference(&important);
        mask
      })
      .unwrap_or_default();
    let hp0 = LonghandId::HIGH_PRIORITY[0];
    let hp1 = LonghandId::HIGH_PRIORITY[1];
    let is_high_priority = |longhand: LonghandId| {
      hp0.contains(&longhand) || hp1.contains(&longhand) || longhand == LonghandId::LineHeight
    };
    let keyframes_touch_sizing = active_keyframes.intersects(&hp0)
      || active_keyframes.intersects(&hp1)
      || active_keyframes.contains(&LonghandId::LineHeight);

    let (after, after_sizing) = if keyframes_touch_sizing {
      let (mut after_base, after_set) =
        ctx
          .declarations
          .cascade(ctx.inherited_parent, ctx.is_document_root, None);
      let base_sizing = self.child_sizing(&after_base, self.cascade_sizing(), ctx.is_document_root);
      Self::resolve_line_height(&mut after_base, &base_sizing);
      after_base.make_computed(&base_sizing, &after_set);
      (after_base, Some(base_sizing))
    } else {
      (style.clone(), None)
    };
    let pending = crate::style::collect_starting_transitions(
      &before,
      &after,
      &active_keyframes,
      after_sizing.as_ref().unwrap_or(sizing),
    );
    if pending.is_empty() {
      return Default::default();
    }

    let live_backup = keyframes_touch_sizing.then(|| style.clone());

    self.timed_window.sample_time(&self.resources, |time_ms| {
      let now = time_ms as f32;
      let mut applier = crate::style::TransitionApplier::new(&before, &after, time_ms);
      let has_active_hp = pending
        .iter()
        .any(|entry| now < entry.total && is_high_priority(entry.longhand));
      let mut applied_hp = false;

      if has_active_hp {
        let (base, base_set) =
          ctx
            .declarations
            .cascade(ctx.inherited_parent, ctx.is_document_root, None);
        let (mut working, working_set) = match ctx.animations {
          Some(animations) => self.animated_style(
            ctx.declarations,
            base,
            animations,
            ctx.inherited_parent,
            ctx.is_document_root,
          ),
          None => (base, base_set),
        };
        let raw_backup = working.clone();

        for entry in pending.iter().filter(|e| hp0.contains(&e.longhand)) {
          applied_hp |= applier.apply(
            &mut working,
            &raw_backup,
            entry,
            self.cascade_sizing(),
            self.current_color(),
          );
        }

        let phase1_sizing = self
          .cascade_sizing()
          .clone()
          .with_color_scheme(self.used_color_scheme(&working));
        for entry in pending.iter().filter(|e| hp1.contains(&e.longhand)) {
          applied_hp |= applier.apply(
            &mut working,
            &raw_backup,
            entry,
            &phase1_sizing,
            self.current_color(),
          );
        }

        if pending.iter().any(|e| e.longhand == LonghandId::LineHeight) {
          let lh_sizing = self.child_sizing(&working, self.cascade_sizing(), ctx.is_document_root);
          let lh_color = self.child_current_color(&working, &lh_sizing);
          for entry in pending
            .iter()
            .filter(|e| e.longhand == LonghandId::LineHeight)
          {
            applied_hp |= applier.apply(&mut working, &raw_backup, entry, &lh_sizing, lh_color);
          }
        }

        // Release backup Rc handles before `make_computed`, which relies on `Rc::get_mut`.
        drop(raw_backup);

        if applied_hp {
          let new_sizing = self.child_sizing(&working, self.cascade_sizing(), ctx.is_document_root);
          Self::resolve_line_height(&mut working, &new_sizing);
          working.make_computed(&new_sizing, &working_set);
          *style = working;
          *sizing = new_sizing;
        }
      } else {
        let hp_sizing = after_sizing.as_ref().unwrap_or(sizing);
        let after_color = self.child_current_color(&after, hp_sizing);
        let restore_hp = live_backup.as_ref().unwrap_or(&after);
        for entry in pending.iter().filter(|e| is_high_priority(e.longhand)) {
          applier.apply(style, restore_hp, entry, hp_sizing, after_color);
        }
      }

      let restore_normal = if applied_hp {
        style.clone()
      } else if let Some(live) = live_backup {
        live
      } else {
        after.clone()
      };
      let normal_color = self.child_current_color(style, sizing);
      for entry in pending.iter().filter(|e| !is_high_priority(e.longhand)) {
        applier.apply(style, &restore_normal, entry, sizing, normal_color);
      }

      applier.finish()
    })
  }

  /// What applies to a child with `layers` that matched `matched`, in cascade order.
  #[cfg_attr(feature = "animation", inline(never))]
  fn match_result<'a>(
    layers: &'a NodeStyleLayers,
    directions: &'a [Option<StyleDeclaration>; 4],
    matched: MatchedDeclarationsView<'a>,
    #[cfg(feature = "animation")] include_starting_style: bool,
  ) -> MatchResult<'a> {
    // A matched rule keeps one identity across its normal and important blocks, after the
    // identities of the blocks that are no stylesheet's rule.
    const STYLE_ATTRIBUTE: usize = 4;

    let source = |origin, layer, rule| CascadeSource {
      origin,
      layer,
      rule,
    };
    let [isolate, plaintext, auto, direction] = directions;
    let mut result = MatchResult::new(layers.lang.as_ref());

    // html.css's bidi rules, around the preset so `bdo`'s override wins.
    // <https://html.spec.whatwg.org/multipage/rendering.html#bidi-rendering>
    result.extend(isolate, source(CascadeOrigin::UserAgent, 0, 0));
    if let Some(preset) = &layers.preset {
      result.extend_block(&preset.declarations, source(CascadeOrigin::UserAgent, 0, 1));
    }
    result.extend(plaintext, source(CascadeOrigin::UserAgent, 0, 2));

    // Blink's `StyleResolver::MatchPresentationalHints`, `dir` among them.
    let hint = source(CascadeOrigin::PresentationalHint, 0, 3);

    result.extend(auto, hint);
    if let Some(presentation) = &layers.presentation {
      result.extend_block(&presentation.declarations, hint);
    }
    result.extend(direction, hint);

    // An element's own declarations outrank selector-based ones at the same importance.
    let inline = layers.inline.as_deref().map(|inline| &inline.declarations);

    if let Some(inline) = inline {
      result.take_element_state(inline);
    }
    for (origin, important) in [
      (CascadeOrigin::Author, false),
      (CascadeOrigin::AuthorImportant, true),
    ] {
      for matched in matched.blocks(important) {
        #[cfg(feature = "animation")]
        if !include_starting_style && matched.starting_style {
          continue;
        }
        result.extend_block(
          matched.block,
          source(
            origin,
            matched.layer,
            STYLE_ATTRIBUTE + 1 + matched.position,
          ),
        );
      }
      if let Some(inline) = inline {
        result.extend(
          inline.with_importance(important),
          source(origin, usize::MAX, STYLE_ATTRIBUTE),
        );
      }
    }
    result
  }

  /// This style as a child inherits it, with the stylesheet's registered custom properties.
  fn inherited_style(&self) -> Cow<'_, ComputedStyle> {
    if self.resources.stylesheet().property_rules().is_empty() {
      return Cow::Borrowed(&self.style);
    }

    // Registrations come only from this render's stylesheet, so a style that carries any carries
    // them all, and its descendants take them through `inherited`.
    let mut style = if self.style.custom_properties.has_registrations() {
      Cow::Borrowed(&self.style)
    } else {
      self.registered_inherited_style()
    };

    if let Some(custom_properties) = style
      .custom_properties
      .with_computed_values(self.cascade_sizing())
    {
      style.to_mut().custom_properties = custom_properties;
    }
    style
  }

  /// [`Self::inherited_style`] for a style the stylesheet's `@property` rules have not reached yet,
  /// out of line so the common path stays small.
  #[inline(never)]
  fn registered_inherited_style(&self) -> Cow<'_, ComputedStyle> {
    let registrations = self
      .resources
      .stylesheet()
      .active_registrations(self.cascade_sizing().viewport);

    registered_custom_property_parent_style(&self.style, &registrations)
  }

  /// The context of a box of the page context that `declarations` style under this one, as
  /// Blink's `StyleForPage` and `StyleForPageMargins` cascade them.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn for_page_box(&self, declarations: StyleDeclarationBlock) -> Self {
    let layers = NodeStyleLayers {
      inline: Some(Arc::new(NodeStyle::from(declarations))),
      ..NodeStyleLayers::default()
    };
    let (resolved, _) =
      self.resolve_uncached_child_style(&layers, MatchedDeclarationsView::default(), false);

    Self::from_resolved(self, Rc::new(resolved))
  }

  /// Resolves a generated box's style and sizing from its matched declarations.
  pub(in crate::layout) fn resolve_pseudo_style(
    &self,
    pseudo_matched: MatchedDeclarationsView<'_>,
  ) -> ResolvedStyle {
    self
      .resolve_uncached_child_style(&NodeStyleLayers::default(), pseudo_matched, false)
      .0
  }

  /// Resolves a child's style and sizing from its matched declarations, sharing the style a box
  /// with the same declarations resolved to under an equal parent.
  pub(crate) fn resolve_child_style(
    &self,
    node: &mut Node,
    source_order: usize,
    matched_declarations: &MatchedDeclarations<'_>,
    cache: Option<&mut MatchedStyleCache>,
  ) -> Rc<ResolvedStyle> {
    let matched = matched_declarations
      .get(source_order)
      .map(|matched| matched.element())
      .unwrap_or_default();
    // `rem` resolves against the viewport in a tree built in code, and the `<html>` element in a
    // parsed document.
    let is_document_root = source_order == 0 && node.is_element(HtmlTag::Html);
    let mut layers = node.take_style_layers();

    if let Some(cell_style) = &self.table_cell_style
      && node
        .html_tag()
        .is_some_and(|tag| TABLE_CELL_TAGS.contains(&tag))
    {
      layers
        .presentation
        .get_or_insert_default()
        .append_block(cell_style.declarations.clone());
    }

    // A context noting reads of the parent's colour resolves every style itself, so that a shared
    // style cannot skip the note.
    let mut cache = cache.filter(|_| {
      !is_document_root && !layers.is_inline_unique && self.cascade_sizing().host_reads.is_none()
    });
    let key = cache
      .is_some()
      .then(|| MatchedStyleKey::new(matched, &layers, self));

    if let (Some(cache), Some(key)) = (&cache, &key)
      && let Some(resolved) = cache.get(key, self, &layers)
    {
      return resolved;
    }

    let (resolved, inherits_explicitly) =
      self.resolve_uncached_child_style(&layers, matched, is_document_root);
    let resolved = Rc::new(resolved);

    // A style an animation, starting-style transition, or query container decided holds for this box alone.
    #[cfg(feature = "animation")]
    let has_starting = matched.has_starting_style();
    #[cfg(not(feature = "animation"))]
    let has_starting = false;
    if let (Some(cache), Some(key)) = (&mut cache, key)
      && resolved.style.misc1_data.animation_name.is_empty()
      && !has_starting
      && !resolved.cascade_sizing().container_read.get()
    {
      cache.insert(
        key,
        MatchedStyle {
          parent: Rc::clone(&self.resolved),
          layers,
          inherits_explicitly,
          resolved: Rc::clone(&resolved),
        },
      );
    }

    resolved
  }

  /// Resolves a child's style and sizing from its style layers and matched declarations, and
  /// whether a declaration may copy a non-inherited value from this style.
  #[inline(never)]
  fn resolve_uncached_child_style(
    &self,
    layers: &NodeStyleLayers,
    matched: MatchedDeclarationsView<'_>,
    is_document_root: bool,
  ) -> (ResolvedStyle, bool) {
    let unstyled = NodeStyleLayers::default();
    let (layers, matched) = if self.resources.style_lists_spent() {
      (&unstyled, MatchedDeclarationsView::default())
    } else {
      (layers, matched)
    };
    // What reads the container through the parent's sizing while the child resolves is the
    // child's read.
    let parent_read = self.cascade_sizing().container_read.take();

    let directions = layers.direction.declarations();
    let declarations = Self::match_result(
      layers,
      &directions,
      matched,
      #[cfg(feature = "animation")]
      false,
    );
    let inherited_parent = self.inherited_style();
    let (mut base, set) = declarations.cascade(&inherited_parent, is_document_root, None);
    let animations = declarations.may_animate().then(|| {
      let base_sizing = self.child_sizing(&base, self.cascade_sizing(), is_document_root);
      // Blink computes an animation's times against the element's base style, and the animated
      // style keeps them, whatever font size it animates to.
      let times = base.misc1_data_mut();

      times.animation_duration.make_computed(&base_sizing);
      times.animation_delay.make_computed(&base_sizing);
      ElementAnimations::new(
        &base,
        self.resources.stylesheet(),
        self.local_time_ms(),
        &base_sizing,
      )
    });
    let animations = animations.flatten();
    let (mut style, set) = match animations.as_ref() {
      Some(animations) => self.animated_style(
        &declarations,
        base,
        animations,
        &inherited_parent,
        is_document_root,
      ),
      None => (base, set),
    };
    #[cfg(feature = "animation")]
    let mut sizing = self.child_sizing(&style, self.cascade_sizing(), is_document_root);
    #[cfg(not(feature = "animation"))]
    let sizing = self.child_sizing(&style, self.cascade_sizing(), is_document_root);

    // `sizing` makes the element's own line height the `lh` basis, against which its specified
    // line height would resolve again.
    Self::resolve_line_height(&mut style, &sizing);
    style.make_computed(&sizing, &set);
    #[cfg(feature = "animation")]
    let transition_span = if matched.has_starting_style()
      && crate::style::has_active_transition_spec(&style, &sizing)
    {
      self.resolve_starting_style_transitions(
        &mut style,
        &mut sizing,
        StartingStyleContext {
          layers,
          directions: &directions,
          matched,
          declarations: &declarations,
          animations: animations.as_ref(),
          inherited_parent: &inherited_parent,
          is_document_root,
        },
      )
    } else {
      Default::default()
    };
    if self.cascade_sizing().container_read.replace(parent_read) {
      sizing.container_read.set(true);
    }
    self.resources.charge_style_lists(&style, &inherited_parent);
    let current_color = style.inherited_data.color.resolve(self.current_color());

    // Blink's `Color::ApplyValue`: `currentColor` in a colour function of `color` is the parent's
    // colour, so the function resolves when `color` computes.
    if style.inherited_data.color.is_unresolved_color_function() {
      self.cascade_sizing().note_host_reads(HostReads {
        color: true,
        ..HostReads::default()
      });
    }
    let resolved = ResolvedStyle::new(self, style, sizing, current_color);
    #[cfg(all(feature = "animation", feature = "timeline"))]
    let resolved = resolved.with_transition_span(transition_span);
    #[cfg(all(feature = "animation", not(feature = "timeline")))]
    let () = transition_span;

    (resolved, declarations.inherits_explicitly())
  }

  /// The style `declarations` cascade to, and the longhands they set, with `animations`, as Blink's `ApplyAnimatedStyle`
  /// cascades an element again with its animations once `base`, its style without them, decided
  /// them. The animation longhands keep their values in `base`, as Blink's `kNotAnimation` filter
  /// keeps them.
  fn animated_style(
    &self,
    declarations: &MatchResult<'_>,
    base: ComputedStyle,
    animations: &ElementAnimations<'_>,
    inherited_parent: &ComputedStyle,
    is_document_root: bool,
  ) -> (ComputedStyle, PropertyMask) {
    // The cascade decides which animated longhands an important declaration hides; the preview
    // that samples the custom properties leaves out the ones any does.
    let longhands = animations.longhands();
    let mut previewed = longhands;

    previewed.difference(&declarations.important_longhands());

    let preview = self.previewed_style(&base, animations, &previewed);
    let cascade = |custom_properties| {
      let origin = AnimatedStyle {
        context: self,
        animations,
        longhands,
        custom_properties,
      };

      declarations.cascade(inherited_parent, is_document_root, Some(&origin))
    };
    let sampled = self.sampled_custom_properties(&preview, animations);
    let (mut style, mut set) = cascade(sampled.clone());

    if !sampled.is_empty() {
      // A registered value reads the font size, colour scheme, and colour the cascade ends with,
      // which a longhand reading an animated custom property through `var()` still changes, as
      // Blink applies the custom properties an element's other longhands read after them. It
      // interpolates from the custom properties before the animations, as the preview holds them.
      let mut reference = style.clone();

      reference.custom_properties = preview.custom_properties.clone();

      let resampled = self.sampled_custom_properties(&reference, animations);

      if resampled != sampled {
        (style, set) = cascade(resampled);
      }
    }

    style.copy_longhands(&LonghandId::animation(), &base);
    (style, set)
  }

  /// `base` once its high-priority `longhands` animate, so a keyframed `light-dark()` resolves in
  /// the animated colour scheme.
  fn previewed_style(
    &self,
    base: &ComputedStyle,
    animations: &ElementAnimations<'_>,
    longhands: &PropertyMask,
  ) -> ComputedStyle {
    let mut style = base.clone();

    for (phase, mut group) in LonghandId::HIGH_PRIORITY.into_iter().enumerate() {
      group.intersect(longhands);
      self.apply_animations(animations, &mut style, &group, phase);
    }
    style
  }

  /// The custom properties `animations` set, sampled against the font and colour of `style`.
  fn sampled_custom_properties(
    &self,
    style: &ComputedStyle,
    animations: &ElementAnimations<'_>,
  ) -> Vec<(String, String)> {
    let sizing = self.child_sizing(style, self.cascade_sizing(), false);

    animations.custom_properties(style, &sizing, self.child_current_color(style, &sizing))
  }

  /// Applies the animations of `longhands` to `style` in `phase` of the cascade: `color-scheme`
  /// against the parent, `color` and the fonts against the parent in the scheme the element uses,
  /// the rest against the element's own font and colour.
  fn apply_animations(
    &self,
    animations: &ElementAnimations<'_>,
    style: &mut ComputedStyle,
    longhands: &PropertyMask,
    phase: usize,
  ) {
    match phase {
      0 => animations.apply(
        style,
        longhands,
        self.cascade_sizing(),
        self.current_color(),
      ),
      1 => {
        let sizing = self
          .cascade_sizing()
          .clone()
          .with_color_scheme(self.used_color_scheme(style));

        animations.apply(style, longhands, &sizing, self.current_color());
      }
      _ => {
        let sizing = self.child_sizing(style, self.cascade_sizing(), false);
        let current_color = self.child_current_color(style, &sizing);

        animations.apply(style, longhands, &sizing, current_color);
        if sizing.container_read.get() {
          self.cascade_sizing().container_read.set(true);
        }
      }
    }
  }

  /// The colour scheme a child with `style` uses.
  fn used_color_scheme(&self, style: &ComputedStyle) -> ColorScheme {
    style
      .inherited_data
      .color_scheme
      .used(self.cascade_sizing().viewport.color_scheme)
  }

  /// The `currentColor` of a child with `style` resolving against `sizing`.
  fn child_current_color(&self, style: &ComputedStyle, sizing: &SizingContext) -> AbsoluteColor {
    style
      .inherited_data
      .color
      .resolve_color_value(sizing.color_scheme)
      .resolve(self.current_color())
  }

  /// The sizing a child with `style` resolves against. Its font size resolves in
  /// `font_size_basis`, and a document root sets the root font metrics itself.
  fn child_sizing(
    &self,
    style: &ComputedStyle,
    font_size_basis: &SizingContext,
    is_document_root: bool,
  ) -> SizingContext {
    // Only the initial context has no root cap height yet. It has read no font, so the top node's
    // `cap` and `rcap` read the initial font here, before any length resolves.
    let initial_cap = self
      .cascade_sizing()
      .root_cap
      .is_none()
      .then(|| self.initial_cap());
    let initial_basis = initial_cap.map(|cap| SizingContext {
      cap,
      root_cap: Some(cap),
      ..font_size_basis.clone()
    });
    let basis = initial_basis.as_ref().unwrap_or(font_size_basis);
    let font_size = style
      .inherited_data
      .font_size
      .to_px(basis, font_size_basis.font_size);
    if basis.container_read.get() {
      font_size_basis.container_read.set(true);
    }
    let fallback_list = self.fallback_list(style, font_size);
    let metrics = fallback_list
      .primary_simple_font_data()
      .and_then(|font| font.font_metrics());
    // Blink's `ComputedStyleUtils::ZeroInlineSize`: `ch` reads `PrimaryFontWithDigitZero`.
    let ch = fallback_list
      .primary_simple_font_data_with_digit_zero()
      .and_then(|font| font.font_metrics())
      .map_or(0.0, |metrics| metrics.zero_width);
    // Blink's `FontSizes::Ex`: the x-height of the primary font, or half an em when it has none.
    let ex = metrics
      .and_then(|metrics| metrics.x_height)
      .unwrap_or(font_size / 2.0);
    // Blink's `FontSizes::Cap`: the cap height of the primary font, or zero without one.
    let cap = metrics.map_or(0.0, |metrics| metrics.cap_height);
    let normal_basis = match style.inherited_data.line_height {
      LineHeight::Normal => metrics.map_or(font_size, PrimaryFontMetrics::line_spacing),
      _ => 0.0,
    };
    let mut sizing = self.cascade_sizing().with_font_metrics(
      font_size,
      self
        .cascade_sizing()
        .root_font_size
        .or_else(|| is_document_root.then_some(font_size)),
      self.cascade_sizing().line_height,
      self.cascade_sizing().root_line_height,
      FontUnits { ch, ex, cap },
    );
    // A tree built in code has no `<html>` root, so `rcap` reads the initial font at the
    // viewport's font size, as `rem` reads the viewport's font size.
    sizing.root_cap = sizing.root_cap.or(if is_document_root {
      Some(cap)
    } else {
      initial_cap
    });
    // Blink's `CSSToLengthConversionData::LineHeightSize`: `lh` reads the element's own line
    // height, which resolves against its own font size.
    let line_height = style
      .inherited_data
      .line_height
      .to_px(&sizing, normal_basis);

    sizing.line_height = line_height;
    sizing.root_line_height = sizing
      .root_line_height
      .or_else(|| is_document_root.then_some(line_height));
    sizing.with_color_scheme(self.used_color_scheme(style))
  }

  /// The cap height of the font the initial style selects at the viewport's font size.
  fn initial_cap(&self) -> f32 {
    let font_size = self
      .cascade_sizing()
      .to_device(self.cascade_sizing().viewport.font_size);

    self
      .fallback_list(&ComputedStyle::default(), font_size)
      .primary_simple_font_data()
      .and_then(|font| font.font_metrics())
      .map_or(0.0, |metrics| metrics.cap_height)
  }
}

/// An element's animations as the animation origin of its cascade.
struct AnimatedStyle<'a> {
  context: &'a BoxStyle,
  animations: &'a ElementAnimations<'a>,
  /// The longhands they set.
  longhands: PropertyMask,
  custom_properties: Vec<(String, String)>,
}

impl AnimationOrigin for AnimatedStyle<'_> {
  fn longhands(&self) -> PropertyMask {
    self.longhands
  }

  fn custom_properties(&self) -> &[(String, String)] {
    &self.custom_properties
  }

  fn apply(&self, style: &mut ComputedStyle, longhands: &PropertyMask, phase: usize) {
    self
      .context
      .apply_animations(self.animations, style, longhands, phase);
  }
}

#[cfg(feature = "fragmentation")]
impl PageContext {
  /// The page context `root` gives as the root element under `parent_context`, as Blink's
  /// `StyleForPage` inherits the root's style. Without an `@page` rule to read it, the root is
  /// not styled and the context is the initial one.
  pub fn from_root(parent_context: &BoxStyle, root: &Node) -> Self {
    let Some(matched) = Self::matched(parent_context, root, MatchRoot::Element) else {
      return Self::default();
    };

    Self::of_root(parent_context, root, 0, &matched)
  }

  /// [`Self::from_root`] for the first root element `initial_containing_block` holds, or the
  /// initial page context when it holds none.
  pub fn from_initial_containing_block(
    parent_context: &BoxStyle,
    initial_containing_block: &Node,
  ) -> Self {
    let Some(matched) = Self::matched(
      parent_context,
      initial_containing_block,
      MatchRoot::InitialContainingBlock,
    ) else {
      return Self::default();
    };
    let resolved = parent_context.resolve_child_style(
      &mut initial_containing_block.without_children_keeping_direction(),
      0,
      &matched,
      None,
    );
    let context = BoxStyle::from_resolved(parent_context, resolved);
    let mut source_order = 1;

    for root in initial_containing_block.children().unwrap_or_default() {
      if !matches!(root.kind, NodeKind::Text(_)) {
        return Self::of_root(&context, root, source_order, &matched);
      }

      source_order += root.subtree_len();
    }

    Self::default()
  }

  /// The declarations the stylesheet of `parent_context` matches in `tree`, or `None` when it has
  /// no `@page` rule to read a page context.
  fn matched<'s>(
    parent_context: &'s BoxStyle,
    tree: &Node,
    root_kind: MatchRoot,
  ) -> Option<MatchedDeclarations<'s>> {
    let stylesheet = parent_context.resources.stylesheet();

    (!stylesheet.page_rules.is_empty()).then(|| {
      let shell = (root_kind == MatchRoot::Element && page_root_is_local(tree, stylesheet))
        .then(|| tree.without_children_keeping_direction());
      match_stylesheets_in_containers(
        (shell.as_ref().unwrap_or(tree), root_kind),
        &[stylesheet],
        parent_context.cascade_sizing().viewport,
        parent_context.resources.cache().tailwind(),
        None,
        parent_context.style.inherited_language(),
        parent_context.resources.warnings(),
      )
    })
  }

  /// The page context of `root`, the node at `source_order` in `matched`. A `display: none` root
  /// gives the initial one, as Blink's `StyleForPage` does.
  fn of_root(
    context: &BoxStyle,
    root: &Node,
    source_order: usize,
    matched: &MatchedDeclarations<'_>,
  ) -> Self {
    let resolved = context.resolve_child_style(
      &mut root.without_children_keeping_direction(),
      source_order,
      matched,
      None,
    );

    if resolved.style.base_data.display == Display::None {
      return Self::of_hidden_root();
    }

    Self::of_root_context(BoxStyle::from_resolved(context, resolved))
  }
}
