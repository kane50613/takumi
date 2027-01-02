//! Timed subtrees driven by `data-start` and `data-duration` HTML attributes.

#[cfg(feature = "timeline")]
mod imp {
  use std::{cell::Cell, rc::Rc};

  use rustc_hash::FxHashMap;

  use crate::{
    context::{BoxStyle, RenderResources, ResolvedStyle},
    diagnostics::{WarningKind, Warnings},
    layout::{
      node::{Name, Node, NodeKind},
      tree::Boxes,
    },
    render_options::RenderOptions,
    style::AnimationSpan,
  };

  /// Sentinel `end_ms` meaning no explicit or inferred end (open until enclosing parent or film end).
  const OPEN: u32 = u32::MAX;
  const NONE: u32 = u32::MAX;
  /// High bit marking a probe-time entry index stored in [`TimedWindow`] before windows resolve.
  const PROBE_TAG: u32 = 1 << 31;
  const WARN_CYCLE: &str = "ignored cyclic `data-start` reference";
  const WARN_ATTR: &str = "ignored invalid `data-start` or `data-duration`";

  /// Active document-clock half-open window `(start_ms, end_ms)` (`OPEN` = unbounded).
  pub(crate) type TimedWindowValue = (u32, u32);

  /// Cache key component for an animated image's local sample time (`()` when `timeline` is off).
  #[derive(Clone, Copy, PartialEq, Eq, Hash)]
  pub struct LocalTimeKey(Option<u64>);

  impl LocalTimeKey {
    #[inline(always)]
    pub(crate) fn for_box(context: &BoxStyle, animated: bool) -> Self {
      Self(animated.then(|| context.time_ms()))
    }
  }

  /// Records whether a node or tree carries any `data-start` or `data-duration` attribute.
  #[derive(Clone, Copy, Debug, Default)]
  pub(crate) struct TimedFlag(bool);

  impl TimedFlag {
    #[inline]
    pub(crate) fn from_attributes(attrs: &[(Name, Box<str>)]) -> Self {
      Self(attrs.iter().any(|(name, _)| {
        (name.len() == 10 && name.eq_ignore_ascii_case("data-start"))
          || (name.len() == 13 && name.eq_ignore_ascii_case("data-duration"))
      }))
    }

    #[inline(always)]
    pub(crate) fn or_assign(&mut self, other: Self) {
      self.0 |= other.0;
    }

    #[inline(always)]
    pub(crate) fn any(self) -> bool {
      self.0
    }
  }

  /// Whether inactive timed subtrees are omitted from the box tree.
  #[derive(Clone, Copy)]
  pub(crate) struct TimedCull(bool);

  impl Default for TimedCull {
    fn default() -> Self {
      Self(true)
    }
  }

  impl TimedCull {
    pub(crate) fn disable_on(resolved: &mut Rc<ResolvedStyle>) {
      if let Some(shared) = Rc::get_mut(&mut Rc::make_mut(resolved).resources) {
        shared.cull_timed.0 = false;
      }
    }

    pub(crate) fn into_unculled_render_tree(options: RenderOptions<'_>) -> Boxes {
      let style = options.root_style(options.viewport).without_timed_culling();
      Boxes::from_node(&style, options.node)
    }
  }

  /// Previous window index saved before temporarily overriding a parent's window.
  pub(crate) struct SavedWindow(u32);

  impl SavedWindow {
    #[inline(always)]
    pub(crate) fn none() -> Self {
      Self(NONE)
    }

    #[inline(always)]
    pub(crate) fn restore(self, window: &TimedWindow) {
      if self.0 != NONE {
        window.set(self.0);
      }
    }
  }

  /// Nearest enclosing timed window carried by a [`BoxStyle`] (0 = untimed, else 1-based index
  /// into [`RenderResources`]'s registered windows).
  #[derive(Clone, Default)]
  pub(crate) struct TimedWindow(Cell<u32>);

  impl TimedWindow {
    #[inline(always)]
    fn is_window(idx: u32) -> bool {
      idx != 0 && (idx & PROBE_TAG) == 0
    }

    #[inline(always)]
    pub(crate) fn probe_owner(&self) -> Option<usize> {
      let idx = self.0.get();
      ((idx & PROBE_TAG) != 0).then_some((idx & !PROBE_TAG) as usize)
    }

    #[cfg(any(
      feature = "png",
      feature = "gif",
      feature = "webp",
      feature = "animation"
    ))]
    #[inline]
    pub(crate) fn start_ms(&self, resources: &RenderResources) -> u64 {
      let idx = self.0.get();
      if !Self::is_window(idx) {
        return 0;
      }
      u64::from(resources.timed_window_value(idx).0)
    }

    #[inline]
    pub(crate) fn bounds(&self, resources: &RenderResources) -> (u64, Option<u64>) {
      let idx = self.0.get();
      if !Self::is_window(idx) {
        return (0, None);
      }
      let (start, end) = resources.timed_window_value(idx);
      (u64::from(start), (end != OPEN).then_some(u64::from(end)))
    }

    #[inline]
    pub(crate) fn replace(&self, idx: u32) -> SavedWindow {
      SavedWindow(self.0.replace(idx))
    }

    #[inline]
    pub(crate) fn set(&self, idx: u32) {
      self.0.set(idx);
    }

    #[inline]
    pub(crate) fn local_time_ms(&self, resources: &RenderResources) -> u64 {
      let idx = self.0.get();
      if !Self::is_window(idx) {
        return resources.document_time_ms();
      }
      let offset = u64::from(resources.timed_window_value(idx).0);
      resources.document_time_ms().saturating_sub(offset)
    }

    #[cfg(any(
      feature = "png",
      feature = "gif",
      feature = "webp",
      feature = "animation"
    ))]
    #[inline]
    pub(crate) fn sample_time<T>(
      &self,
      resources: &RenderResources,
      sample: impl FnOnce(u64) -> (T, u64),
    ) -> T {
      let offset = self.start_ms(resources);
      if offset == 0 {
        return resources.sample_document_time(sample);
      }
      resources.sample_document_time(|doc_ms| {
        let (value, until) = sample(doc_ms.saturating_sub(offset));
        (
          value,
          if until == 0 {
            0
          } else {
            until.saturating_add(offset)
          },
        )
      })
    }
  }

  /// Position into [`TimedSchedule`] during a tree walk.
  #[derive(Default)]
  pub(crate) struct ScheduleCursor(usize);

  /// Resolved document-clock windows of every timed element in a node tree, sorted by `source_order`.
  #[derive(Clone, Debug, Default)]
  pub(crate) struct TimedSchedule {
    entries: Vec<(u32, TimedWindowValue)>,
    base_idx: u32,
    probing: bool,
  }

  impl TimedSchedule {
    pub(crate) fn is_empty(&self) -> bool {
      self.entries.is_empty()
    }

    #[inline(always)]
    pub(crate) fn has_entries(&self) -> bool {
      !self.entries.is_empty()
    }

    pub(crate) fn extend(&mut self, other: Self) {
      if self.entries.is_empty() {
        *self = other;
      } else if !other.entries.is_empty() {
        self.entries.extend(other.entries);
      }
    }

    pub(crate) fn windows(&self) -> impl Iterator<Item = (u64, Option<u64>)> + '_ {
      self
        .entries
        .iter()
        .map(|&(_, (s, e))| (u64::from(s), (e != OPEN).then_some(u64::from(e))))
    }

    /// Collects and resolves timed elements under `node`, probing animations when needed.
    #[inline(never)]
    pub(crate) fn build(
      parent_context: &BoxStyle,
      node: &Node,
      probe: impl FnOnce(Self) -> Boxes,
    ) -> Self {
      let Some(resolver) = Resolver::collect(node, parent_context.resources.warnings()) else {
        return Self::default();
      };
      let probed = resolver.needs_probe().then(|| {
        let saved = parent_context.resources.valid_until_ms();
        let boxes = probe(resolver.probe_schedule());
        parent_context.resources.restore_valid_until(saved);
        boxes
      });
      let mut schedule = resolver.resolve(probed.as_ref());
      if !schedule.entries.is_empty() {
        schedule.base_idx = parent_context
          .resources
          .register_timed_windows(schedule.entries.iter().map(|&(_, w)| w));
      }
      schedule
    }

    /// Advances `cursor` to `order`, culls inactive subtrees when enabled, and returns the 1-based
    /// window index (or inherits `parent_context`'s index).
    pub(crate) fn check(
      &self,
      cursor: &mut ScheduleCursor,
      parent_context: &BoxStyle,
      source_order: usize,
    ) -> Option<u32> {
      let fallback = parent_context.timed_window.0.get();
      let Some((idx, (start, end))) = self.next_at(&mut cursor.0, source_order) else {
        return Some(fallback);
      };
      if self.probing {
        return Some(PROBE_TAG | (idx as u32));
      }
      if parent_context.resources.cull_timed.0 {
        let doc_time = parent_context.resources.raw_time_ms();
        let (s, e) = (u64::from(start), u64::from(end));
        if end != OPEN && (end <= start || doc_time >= e) {
          return None;
        }
        if doc_time < s {
          parent_context.resources.hold_until(s);
          return None;
        }
        if end != OPEN {
          parent_context.resources.hold_until(e);
        }
      }
      Some(self.base_idx + idx as u32 + 1)
    }

    fn next_at(&self, cursor: &mut usize, order: usize) -> Option<(usize, TimedWindowValue)> {
      let target = order as u32;
      while self.entries.get(*cursor).is_some_and(|&(o, _)| o < target) {
        *cursor += 1;
      }
      self
        .entries
        .get(*cursor)
        .filter(|&&(o, _)| o == target)
        .map(|&(_, w)| (*cursor, w))
    }
  }

  /// Parses a non-negative time (`"3"`, `"0.5"`, `"3s"`, `"500ms"`) into whole milliseconds.
  pub(crate) fn parse_time_ms(raw: &str) -> Option<u32> {
    let mut b = raw.trim_ascii().as_bytes();
    let mut frac = 3_i8;
    if b.len() >= 2 && (b[b.len() - 2] | 32) == b'm' && (b[b.len() - 1] | 32) == b's' {
      b = &b[..b.len() - 2];
      frac = 0;
    } else if b.last().is_some_and(|c| (c | 32) == b's') {
      b = &b[..b.len() - 1];
    }
    let (mut val, mut seen, mut dot) = (0_u32, false, false);
    for &c in b {
      if c == b'.' && !dot {
        dot = true;
      } else if c.is_ascii_digit() {
        seen = true;
        let d = u32::from(c - b'0');
        if !dot || frac > 0 {
          val = val.checked_mul(10)?.checked_add(d).filter(|&v| v < OPEN)?;
          frac -= i8::from(dot);
        } else if frac == 0 {
          if d >= 5 {
            val = val.checked_add(1).filter(|&v| v < OPEN)?;
          }
          frac = -1;
        }
      } else {
        return None;
      }
    }
    seen.then_some(())?;
    while frac > 0 {
      val = val.checked_mul(10).filter(|&v| v < OPEN)?;
      frac -= 1;
    }
    Some(val)
  }

  fn is_ref_id(s: &str) -> bool {
    !s.is_empty()
      && s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
  }

  /// Parses `data-start` in HyperFrames order: absolute time, plain ID (`scene-1`), then `<id> ± <time>`.
  fn parse_start_expr(raw: &str) -> Option<(Option<&str>, u32, bool)> {
    let s = raw.trim_ascii();
    if let Some(ms) = parse_time_ms(s) {
      return Some((None, ms, false));
    }
    if is_ref_id(s) {
      return Some((Some(s), 0, false));
    }
    let pos = s.find('+').or_else(|| s.rfind('-'))?;
    let id = s[..pos].trim_ascii();
    let off = parse_time_ms(&s[pos + 1..])?;
    is_ref_id(id).then_some((Some(id), off, s.as_bytes()[pos] == b'-'))
  }

  fn add_ms(a: u32, b: u32) -> u32 {
    a.saturating_add(b).min(OPEN - 1)
  }

  fn bump_max(slot: &mut u32, value: u32) {
    if *slot == OPEN || value > *slot {
      *slot = value;
    }
  }

  #[derive(Clone, Copy)]
  struct Entry<'a> {
    source_order: u32,
    parent: u32,
    clip_anc: u32,
    /// Preceding timed sibling during collection; resolved end-dependency target during solving.
    dep: u32,
    off: u32,
    explicit_dur: u32,
    finite_dur: u32,
    infinite_dur: u32,
    start: u32,
    end: u32,
    neg: bool,
    has_own_end: bool,
    id: Option<&'a str>,
    start_attr: Option<&'a str>,
  }

  struct WalkFrame<'a> {
    children: &'a [Node],
    next: usize,
    parent: u32,
    last_sibling: u32,
  }

  /// Collects and resolves timed elements iteratively in linear time.
  pub(crate) struct Resolver<'a, 'w> {
    entries: Vec<Entry<'a>>,
    warnings: &'w Warnings,
  }

  impl<'a, 'w> Resolver<'a, 'w> {
    /// Collects timed elements from `root` iteratively, returning `None` when absent.
    #[inline(never)]
    pub(crate) fn collect(root: &'a Node, warnings: &'w Warnings) -> Option<Self> {
      let mut r = Self {
        entries: Vec::new(),
        warnings,
      };
      let mut cursor = 0_u32;
      let mut stack = Vec::new();
      let root_own = r.push_entry(root, cursor, NONE, NONE);
      cursor += 1;

      if let NodeKind::Container { children } = &root.kind
        && !children.is_empty()
      {
        stack.push(WalkFrame {
          children,
          next: 0,
          parent: root_own,
          last_sibling: NONE,
        });
      }

      while let Some(frame) = stack.last_mut() {
        if frame.next >= frame.children.len() {
          stack.pop();
          continue;
        }
        let node = &frame.children[frame.next];
        frame.next += 1;
        let source_order = cursor;
        cursor += 1;
        let parent = frame.parent;
        let prev_sibling = frame.last_sibling;
        let own = r.push_entry(node, source_order, parent, prev_sibling);
        if own != NONE {
          frame.last_sibling = own;
        }
        if let NodeKind::Container { children } = &node.kind
          && !children.is_empty()
        {
          stack.push(WalkFrame {
            children,
            next: 0,
            parent: if own != NONE { own } else { parent },
            last_sibling: NONE,
          });
        }
      }

      (!r.entries.is_empty()).then_some(r)
    }

    pub(crate) fn needs_probe(&self) -> bool {
      self.entries.iter().any(|e| e.explicit_dur == OPEN)
    }

    pub(crate) fn probe_schedule(&self) -> TimedSchedule {
      TimedSchedule {
        entries: self
          .entries
          .iter()
          .map(|e| (e.source_order, (0, OPEN)))
          .collect(),
        base_idx: 0,
        probing: true,
      }
    }

    fn push_entry(
      &mut self,
      node: &'a Node,
      source_order: u32,
      parent: u32,
      prev_sibling: u32,
    ) -> u32 {
      if !node.metadata.has_timed.any() {
        return NONE;
      }
      let (mut start_attr, mut dur_attr) = (None, None);
      if let Some(attrs) = node.metadata.attributes.as_deref() {
        for (name, value) in attrs {
          if name.len() == 10 && name.eq_ignore_ascii_case("data-start") {
            start_attr = Some(value.as_ref());
          } else if name.len() == 13 && name.eq_ignore_ascii_case("data-duration") {
            dur_attr = Some(value.as_ref());
          }
        }
      }
      if start_attr.is_none() && dur_attr.is_none() {
        return NONE;
      }
      let explicit_dur = dur_attr.map_or(OPEN, |raw| {
        parse_time_ms(raw).unwrap_or_else(|| {
          self.warn(WARN_ATTR);
          OPEN
        })
      });
      let clip_anc = if parent == NONE {
        NONE
      } else if self.entries[parent as usize].explicit_dur != OPEN {
        parent
      } else {
        self.entries[parent as usize].clip_anc
      };
      let idx = self.entries.len() as u32;
      self.entries.push(Entry {
        source_order,
        parent,
        clip_anc,
        dep: prev_sibling,
        off: 0,
        explicit_dur,
        finite_dur: OPEN,
        infinite_dur: OPEN,
        start: 0,
        end: OPEN,
        neg: false,
        has_own_end: false,
        id: node.id(),
        start_attr,
      });
      idx
    }

    /// Resolves all timed windows in one linear topological pass without recursion.
    #[inline(never)]
    pub(crate) fn resolve(mut self, probe: Option<&Boxes>) -> TimedSchedule {
      if let Some(boxes) = probe {
        self.collect_probe_spans(boxes);
      }

      let n = self.entries.len();
      for i in (0..n).rev() {
        let e = self.entries[i];
        let own =
          e.has_own_end || e.explicit_dur != OPEN || e.finite_dur != OPEN || e.infinite_dur != OPEN;
        self.entries[i].has_own_end = own;
        if own && e.parent != NONE {
          self.entries[e.parent as usize].has_own_end = true;
        }
      }
      // The element whose end each one takes, and the last one inside each.
      let mut ends_with = vec![NONE; n];
      let mut last_inside = (0..n as u32).collect::<Vec<_>>();
      for i in (0..n).rev() {
        let parent = self.entries[i].parent;
        if parent != NONE {
          last_inside[parent as usize] = last_inside[parent as usize].max(last_inside[i]);
        }
      }
      for i in 0..n {
        let e = self.entries[i];
        ends_with[i] = if e.has_own_end {
          i as u32
        } else if e.parent != NONE {
          ends_with[e.parent as usize]
        } else {
          NONE
        };
        let prev = self.entries[i].dep;
        if prev != NONE && !self.entries[prev as usize].has_own_end {
          self.entries[i].dep = self.entries[prev as usize].dep;
        }
      }
      let mut id_first: FxHashMap<&'a str, usize> = FxHashMap::default();
      let mut id_scoped: FxHashMap<u64, usize> = FxHashMap::default();
      for (i, e) in self.entries.iter().enumerate() {
        if let Some(id) = e.id {
          let first = *id_first.entry(id).or_insert(i);
          if first != i {
            id_scoped
              .entry(((first as u64) << 32) | u64::from(self.entries[first].parent))
              .or_insert(first);
            id_scoped
              .entry(((first as u64) << 32) | u64::from(e.parent))
              .or_insert(i);
          }
        }
      }

      let nodes = 2 * n;
      let mut indeg = vec![0_u32; nodes];
      let mut head = vec![NONE; nodes];
      let mut edges: Vec<u32> = Vec::with_capacity(nodes * 4);
      let mut add_edge = |from: u32, to: u32| {
        let edge_idx = edges.len() as u32;
        edges.push(to);
        edges.push(head[from as usize]);
        head[from as usize] = edge_idx;
        indeg[to as usize] += 1;
      };

      for i in 0..n {
        let e = self.entries[i];
        let s_node = (2 * i) as u32;
        let e_node = s_node + 1;

        if e.parent != NONE {
          add_edge(2 * e.parent, s_node);
        }

        let (dep, off, neg) = if let Some(raw) = e.start_attr {
          match parse_start_expr(raw) {
            None => {
              self.warn(WARN_ATTR);
              (NONE, 0, false)
            }
            Some((None, ms, _)) => (NONE, ms, false),
            Some((Some(id), off, neg)) => match id_first.get(id).copied() {
              Some(first) => {
                let target = if id_scoped.is_empty() {
                  first
                } else {
                  id_scoped
                    .get(&(((first as u64) << 32) | u64::from(e.parent)))
                    .copied()
                    .unwrap_or(first)
                };
                let end = ends_with[target];
                // It lasts as long as an element around both, whose length waits for this one. An
                // element without an end of its own, or inside a fixed duration, adds no length.
                let never_ends = end != target as u32
                  && end != NONE
                  && e.has_own_end
                  && (e.clip_anc == NONE || e.clip_anc < end)
                  && self.entries[end as usize].explicit_dur == OPEN
                  && (end..=last_inside[end as usize]).contains(&(i as u32));
                if never_ends {
                  self.warn(WARN_ATTR);
                  (NONE, 0, false)
                } else {
                  (target as u32, off, neg)
                }
              }
              None => {
                self.warn(WARN_ATTR);
                (NONE, 0, false)
              }
            },
          }
        } else {
          (e.dep, 0, false)
        };
        if dep != NONE {
          add_edge(2 * dep + 1, s_node);
        }
        self.entries[i].dep = dep;
        self.entries[i].off = off;
        self.entries[i].neg = neg;

        add_edge(s_node, e_node);

        if e.has_own_end {
          if e.clip_anc != NONE {
            add_edge(2 * e.clip_anc + 1, e_node);
          }
          if e.parent != NONE && self.entries[e.parent as usize].explicit_dur == OPEN {
            add_edge(e_node, 2 * e.parent + 1);
          }
        } else if e.parent != NONE {
          add_edge(2 * e.parent + 1, e_node);
        }
      }

      let mut queue: Vec<u32> = Vec::with_capacity(nodes);
      for (u, &deg) in indeg.iter().enumerate() {
        if deg == 0 {
          queue.push(u as u32);
        }
      }
      let mut resolved = 0usize;

      loop {
        while let Some(u) = queue.pop() {
          resolved += 1;
          let i = (u / 2) as usize;
          if u & 1 == 0 {
            let e = self.entries[i];
            let origin = if e.parent != NONE {
              self.entries[e.parent as usize].start
            } else {
              0
            };
            let start = if e.dep != NONE {
              let base = self.entries[e.dep as usize].end;
              if base != OPEN {
                (if e.neg {
                  base.saturating_sub(e.off)
                } else {
                  add_ms(base, e.off)
                })
                .max(origin)
              } else {
                self.warn(WARN_ATTR);
                origin
              }
            } else {
              add_ms(origin, e.off)
            };
            self.entries[i].start = start;
          } else {
            self.finish_end(i);
          }

          let mut edge = head[u as usize];
          while edge != NONE {
            let to = edges[edge as usize];
            let next = edges[edge as usize + 1];
            if (u & 1 == 1) && (to & 1 == 0) && self.entries[(to / 2) as usize].dep == NONE {
              edge = next;
              continue;
            }
            indeg[to as usize] -= 1;
            if indeg[to as usize] == 0 {
              queue.push(to);
            }
            edge = next;
          }
        }

        if resolved == nodes {
          break;
        }

        self.warn(WARN_CYCLE);
        self.cut_cycle_deps(&head, &edges, &mut indeg, &mut queue);
        if queue.is_empty() {
          break;
        }
      }
      debug_assert_eq!(resolved, nodes);

      let mut out = Vec::with_capacity(n);
      for e in &self.entries {
        let (mut s, mut end) = (e.start, e.end);
        if let Some(&(_, (_, p_end))) = out.get(e.parent as usize)
          && p_end != OPEN
        {
          end = end.min(p_end);
          s = s.min(p_end);
        }
        out.push((e.source_order, (s, end)));
      }
      TimedSchedule {
        entries: out,
        base_idx: 0,
        probing: false,
      }
    }

    #[inline(never)]
    fn cut_cycle_deps(
      &mut self,
      head: &[u32],
      edges: &[u32],
      indeg: &mut [u32],
      queue: &mut Vec<u32>,
    ) {
      let nodes = indeg.len();
      let mut outdeg = vec![0_u32; nodes];
      let mut rhead = vec![NONE; nodes];
      let mut redges = Vec::new();

      for u in 0..nodes {
        if indeg[u] == 0 {
          continue;
        }
        let mut e = head[u];
        while e != NONE {
          let to = edges[e as usize];
          if indeg[to as usize] > 0 {
            outdeg[u] += 1;
            let idx = redges.len() as u32;
            redges.push(u as u32);
            redges.push(rhead[to as usize]);
            rhead[to as usize] = idx;
          }
          e = edges[e as usize + 1];
        }
      }

      for (u, &deg) in outdeg.iter().enumerate() {
        if indeg[u] > 0 && deg == 0 {
          queue.push(u as u32);
        }
      }
      while let Some(u) = queue.pop() {
        let mut e = rhead[u as usize];
        while e != NONE {
          let from = redges[e as usize] as usize;
          outdeg[from] -= 1;
          if outdeg[from] == 0 {
            queue.push(from as u32);
          }
          e = redges[e as usize + 1];
        }
      }

      for (i, entry) in self.entries.iter_mut().enumerate() {
        let s = 2 * i;
        // The order of siblings alone never makes a circle, so only references are cut.
        if indeg[s] > 0 && outdeg[s] > 0 && entry.start_attr.is_some() && entry.dep != NONE {
          let d = 2 * entry.dep as usize + 1;
          if indeg[d] > 0 && outdeg[d] > 0 {
            entry.dep = NONE;
            entry.off = 0;
            indeg[s] -= 1;
            if indeg[s] == 0 {
              queue.push(s as u32);
            }
          }
        }
      }
    }

    #[inline(never)]
    fn collect_probe_spans(&mut self, boxes: &Boxes) {
      for box_ref in boxes.root().descendants() {
        let Some(owner) = box_ref.context.timed_window.probe_owner() else {
          continue;
        };
        let entry = &mut self.entries[owner];
        for span in box_ref.context.animation_spans() {
          match span {
            AnimationSpan::Static => {}
            AnimationSpan::Finite { end_ms, .. } => bump_max(
              &mut entry.finite_dur,
              end_ms.min(u64::from(OPEN - 1)) as u32,
            ),
            AnimationSpan::Infinite {
              start_ms, cycle_ms, ..
            } => bump_max(
              &mut entry.infinite_dur,
              start_ms.saturating_add(cycle_ms).min(u64::from(OPEN - 1)) as u32,
            ),
          }
        }
      }
    }

    fn finish_end(&mut self, i: usize) {
      let e = self.entries[i];
      if !e.has_own_end {
        if e.parent != NONE {
          self.entries[i].end = self.entries[e.parent as usize].end;
        }
        return;
      }
      let mut end = if e.explicit_dur != OPEN {
        add_ms(e.start, e.explicit_dur)
      } else {
        let mut best = e.end;
        if e.finite_dur != OPEN {
          bump_max(&mut best, add_ms(e.start, e.finite_dur));
        }
        if best == OPEN && e.infinite_dur != OPEN {
          best = add_ms(e.start, e.infinite_dur);
        }
        best
      };
      if e.clip_anc != NONE {
        let p_end = self.entries[e.clip_anc as usize].end;
        if p_end != OPEN {
          end = end.min(p_end);
        }
      }
      self.entries[i].end = end;
      if e.parent != NONE && self.entries[e.parent as usize].explicit_dur == OPEN && end != OPEN {
        bump_max(&mut self.entries[e.parent as usize].end, end);
      }
    }

    #[inline(never)]
    fn warn(&self, msg: &'static str) {
      self.warnings.push_once(msg, || WarningKind::DroppedValue {
        message: msg.to_owned(),
      });
    }
  }

  #[cfg(test)]
  mod tests {
    use std::{collections::BTreeMap, sync::Arc};

    use super::*;
    use crate::{
      context::{BoxStyle, RenderResources},
      diagnostics::Warnings,
      layout::{node::MAXIMUM_DOM_TREE_DEPTH, tree::Boxes},
      resources::font::Fonts,
      style::{Length, Size, SizingContext, StyleSheet},
      viewport::Viewport,
    };

    fn timed(
      id: Option<&str>,
      start: Option<&str>,
      duration: Option<&str>,
      children: impl IntoIterator<Item = Node>,
    ) -> Node {
      let mut node =
        Node::container(children.into_iter().collect::<Vec<_>>()).with_tag_name("section");
      if let Some(id) = id {
        node = node.with_id(id);
      }
      let mut attrs = BTreeMap::new();
      if let Some(start) = start {
        attrs.insert(Box::from("data-start"), Box::from(start));
      }
      if let Some(duration) = duration {
        attrs.insert(Box::from("data-duration"), Box::from(duration));
      }
      if !attrs.is_empty() {
        node = node.with_attributes(attrs);
      }
      node
    }

    fn build_at(css: &str, root: Node, time_ms: u64, warnings: Warnings) -> Boxes {
      let context = BoxStyle::root(
        RenderResources::builder()
          .warnings(warnings)
          .fonts(Fonts::default().snapshot())
          .stylesheet(Arc::new(StyleSheet::parse(css).expect("css parses")))
          .time_ms(time_ms)
          .build(),
        SizingContext::builder()
          .viewport(Viewport::new((800, 600)))
          .build(),
      );
      Boxes::from_node(&context, root)
    }

    #[test]
    fn parses_time_values_and_start_expressions() {
      assert_eq!(parse_time_ms("0"), Some(0));
      assert_eq!(parse_time_ms("3"), Some(3000));
      assert_eq!(parse_time_ms("0.5"), Some(500));
      assert_eq!(parse_time_ms(".25"), Some(250));
      assert_eq!(parse_time_ms("2.5s"), Some(2500));
      assert_eq!(parse_time_ms("500ms"), Some(500));
      assert_eq!(parse_time_ms("500.6ms"), Some(501));
      assert_eq!(parse_time_ms("1.2345"), Some(1235));
      assert_eq!(parse_time_ms("-1"), None);
      assert_eq!(parse_time_ms("abc"), None);

      assert_eq!(parse_start_expr("2.5"), Some((None, 2500, false)));
      assert_eq!(
        parse_start_expr("scene-1"),
        Some((Some("scene-1"), 0, false))
      );
      assert_eq!(
        parse_start_expr("intro - 0.5"),
        Some((Some("intro"), 500, true))
      );
      assert_eq!(
        parse_start_expr("scene-1 + 500ms"),
        Some((Some("scene-1"), 500, false))
      );
      assert_eq!(parse_start_expr("bad id + 1"), None);
    }

    #[test]
    fn sequential_overlap_nested_and_hyphenated_ids_resolve() {
      let root = Node::container([
        timed(Some("scene-1"), None, Some("3"), []),
        timed(
          Some("scene-2"),
          Some("scene-1 - 0.5"),
          Some("4"),
          [
            timed(None, Some("0.5"), Some("2"), []),
            timed(None, None, Some("5"), []),
          ],
        ),
        timed(Some("scene-3"), None, Some("2"), []),
      ]);

      let (windows, warnings) = Warnings::collect(|warnings| {
        let resolver = Resolver::collect(&root, warnings).expect("has timed elements");
        assert!(!resolver.needs_probe());
        resolver.resolve(None).windows().collect::<Vec<_>>()
      });
      assert!(warnings.is_empty());
      assert_eq!(
        windows,
        vec![
          (0, Some(3000)),
          (2500, Some(6500)),
          (3000, Some(5000)),
          (5000, Some(6500)),
          (6500, Some(8500)),
        ]
      );

      // Duplicate IDs resolve to same-parent sibling first, else first global occurrence.
      let dup = Node::container([
        timed(
          Some("p1"),
          Some("0"),
          Some("10"),
          [
            timed(Some("x"), Some("0"), Some("1"), []),
            timed(None, Some("x"), Some("1"), []),
          ],
        ),
        timed(
          Some("p2"),
          Some("0"),
          Some("10"),
          [
            timed(Some("x"), Some("0"), Some("3"), []),
            timed(None, Some("x"), Some("1"), []),
          ],
        ),
        timed(None, Some("x"), Some("1"), []),
      ]);
      let (dup_w, dup_warn) = Warnings::collect(|warnings| {
        Resolver::collect(&dup, warnings)
          .expect("timed")
          .resolve(None)
          .windows()
          .collect::<Vec<_>>()
      });
      assert!(dup_warn.is_empty());
      assert_eq!(
        dup_w,
        vec![
          (0, Some(10000)),
          (0, Some(1000)),
          (1000, Some(2000)),
          (0, Some(10000)),
          (0, Some(3000)),
          (3000, Some(4000)),
          (1000, Some(2000)),
        ]
      );
    }

    #[test]
    fn missing_and_cyclic_references_warn_and_fallback_to_zero() {
      let root = Node::container([
        timed(Some("a"), Some("b"), Some("2"), []),
        timed(Some("b"), Some("a"), Some("2"), []),
        timed(Some("c"), Some("nope"), Some("1"), []),
      ]);
      let (windows, warnings) = Warnings::collect(|warnings| {
        Resolver::collect(&root, warnings)
          .expect("timed")
          .resolve(None)
          .windows()
          .collect::<Vec<_>>()
      });
      assert_eq!(
        windows,
        vec![(0, Some(2000)), (0, Some(2000)), (0, Some(1000))]
      );
      assert!(!warnings.is_empty());
    }

    #[test]
    fn omitted_duration_uses_finite_over_infinite_and_clocks_local_time() {
      let css = r#"
        @keyframes grow { from { width: 100px; } to { width: 200px; } }
        @keyframes pulse { from { opacity: 0.5; } to { opacity: 1; } }
        .finite { animation: grow 2s linear both; }
        .loop { animation: pulse 1s linear infinite; }
      "#;
      let scene1 = timed(
        Some("s1"),
        Some("0"),
        None,
        [
          Node::container([]).with_class_name("finite"),
          Node::container([]).with_class_name("loop"),
        ],
      );
      let scene2 = timed(
        Some("s2"),
        None,
        Some("3"),
        [Node::container([]).with_class_name("finite")],
      );
      let root = Node::container([scene1, scene2]);

      let at_1s = build_at(css, root.clone(), 1000, Warnings::empty());
      let windows_1s: Vec<_> = at_1s.timed_windows().collect();
      assert_eq!(windows_1s, vec![(0, Some(2000)), (2000, Some(5000))]);
      let widths_1s: Vec<f32> = at_1s
        .root()
        .descendants()
        .filter(|b| b.node.as_ref().and_then(Node::class_name) == Some("finite"))
        .map(|b| match b.context.style.box_data.width {
          Size::Length(Length::Px(px)) => px,
          _ => 0.0,
        })
        .collect();
      assert_eq!(widths_1s, vec![150.0]);

      let at_3s = build_at(css, root, 3000, Warnings::empty());
      let widths_3s: Vec<f32> = at_3s
        .root()
        .descendants()
        .filter(|b| b.node.as_ref().and_then(Node::class_name) == Some("finite"))
        .map(|b| match b.context.style.box_data.width {
          Size::Length(Length::Px(px)) => px,
          _ => 0.0,
        })
        .collect();
      assert_eq!(widths_3s, vec![150.0]);
    }

    #[test]
    fn static_timed_scenes_hold_valid_until_next_cut() {
      let root = Node::container([
        timed(Some("a"), None, Some("3"), []),
        timed(Some("b"), None, Some("4"), []),
      ]);

      let at_0 = build_at("", root.clone(), 0, Warnings::empty());
      assert_eq!(at_0.root().context.resources.valid_until_ms(), 3000);

      let at_4s = build_at("", root.clone(), 4000, Warnings::empty());
      assert_eq!(at_4s.root().context.resources.valid_until_ms(), 7000);

      let at_8s = build_at("", root, 8000, Warnings::empty());
      assert_eq!(at_8s.root().context.resources.valid_until_ms(), u64::MAX);
    }

    #[test]
    fn parent_without_duration_spans_timed_children_and_static_start_stays_open() {
      let root = Node::container([
        timed(
          Some("chapter"),
          Some("0"),
          None,
          [
            timed(None, Some("0.5"), Some("1.5"), []),
            timed(None, Some("1"), None, []),
          ],
        ),
        timed(Some("after"), Some("chapter"), Some("2"), []),
      ]);

      let boxes = build_at("", root, 1000, Warnings::empty());
      let windows: Vec<_> = boxes.timed_windows().collect();
      assert_eq!(
        windows,
        vec![
          (0, Some(2000)),
          (500, Some(2000)),
          (1000, Some(2000)),
          (2000, Some(4000)),
        ]
      );

      let open = Node::container([timed(Some("badge"), Some("1"), None, [])]);
      let open_boxes = build_at("", open, 5000, Warnings::empty());
      let open_windows: Vec<_> = open_boxes.timed_windows().collect();
      assert_eq!(open_windows, vec![(1000, None)]);
    }

    #[test]
    fn hundred_thousand_flat_siblings_first_refers_to_last_without_stack_overflow() {
      const COUNT: usize = 100_000;
      let mut children = Vec::with_capacity(COUNT);
      let last_id = format!("s{}", COUNT - 1);
      children.push(timed(Some("s0"), Some(&last_id), Some("10ms"), []));
      children.push(timed(Some("s1"), Some("0"), Some("10ms"), []));
      for i in 2..COUNT {
        let id = (i + 1 == COUNT).then_some(last_id.as_str());
        children.push(timed(id, None, Some("10ms"), []));
      }
      let root = Node::container(children);

      let (windows, warnings) = Warnings::collect(|warnings| {
        Resolver::collect(&root, warnings)
          .expect("timed")
          .resolve(None)
          .windows()
          .collect::<Vec<_>>()
      });
      assert!(warnings.is_empty(), "{warnings:?}");
      assert_eq!(windows.len(), COUNT);
      assert_eq!(windows[1], (0, Some(10)));
      let last_end = ((COUNT - 1) as u64) * 10;
      assert_eq!(windows[COUNT - 1], (last_end - 10, Some(last_end)));
      assert_eq!(windows[0], (last_end, Some(last_end + 10)));
    }

    #[test]
    fn hundred_thousand_id_references_resolve_in_linear_time() {
      const COUNT: usize = 100_000;
      let mut children = Vec::with_capacity(COUNT);
      for i in 0..COUNT {
        let id = format!("n{i}");
        let start = if i + 1 == COUNT {
          "0".to_owned()
        } else {
          format!("n{}", i + 1)
        };
        children.push(timed(Some(&id), Some(&start), Some("10ms"), []));
      }
      let root = Node::container(children);

      let (windows, warnings) = Warnings::collect(|warnings| {
        Resolver::collect(&root, warnings)
          .expect("timed")
          .resolve(None)
          .windows()
          .collect::<Vec<_>>()
      });
      assert!(warnings.is_empty(), "{warnings:?}");
      assert_eq!(windows.len(), COUNT);
      assert_eq!(windows[COUNT - 1], (0, Some(10)));
      assert_eq!(
        windows[0],
        (((COUNT - 1) as u64) * 10, Some((COUNT as u64) * 10))
      );
    }

    #[test]
    fn deep_nesting_to_parser_limit_resolves_iteratively() {
      // One outer root plus MAXIMUM_DOM_TREE_DEPTH - 1 nested timed containers.
      let depth = MAXIMUM_DOM_TREE_DEPTH;
      let mut inner = timed(None, Some("10ms"), Some("50ms"), []);
      for _ in 1..depth {
        inner = timed(None, Some("10ms"), None, [inner]);
      }

      let (windows, warnings) = Warnings::collect(|warnings| {
        Resolver::collect(&inner, warnings)
          .expect("timed")
          .resolve(None)
          .windows()
          .collect::<Vec<_>>()
      });
      assert!(warnings.is_empty(), "{warnings:?}");
      assert_eq!(windows.len(), depth);
      let expected_end = (depth as u64) * 10 + 50;
      assert_eq!(windows[0], (10, Some(expected_end)));
      assert_eq!(
        windows[depth - 1],
        ((depth as u64) * 10, Some(expected_end))
      );
    }

    #[test]
    fn pseudo_element_animations_infer_scene_duration() {
      let css = r#"
        @keyframes fade { from { opacity: 0; } to { opacity: 1; } }
        .a::before { content: "hi"; animation: fade 2s linear forwards; }
        .b::after { content: "ok"; animation: fade 1500ms linear forwards; }
      "#;
      let root = Node::container([
        timed(Some("a"), Some("0"), None, []).with_class_name("a"),
        timed(Some("b"), Some("a"), None, []).with_class_name("b"),
        timed(Some("c"), None, Some("1"), []),
      ]);

      let boxes = build_at(css, root, 0, Warnings::empty());
      let windows: Vec<_> = boxes.timed_windows().collect();
      assert_eq!(
        windows,
        vec![(0, Some(2000)), (2000, Some(3500)), (3500, Some(4500)),]
      );
    }

    #[test]
    fn reopen_and_double_reopen_preserve_timed_schedule() {
      use crate::layout::tree::BoxBuilder;

      let root = Node::container([
        timed(Some("a"), None, Some("2"), []),
        timed(Some("b"), None, Some("3"), []),
      ]);
      let boxes = build_at("", root, 0, Warnings::empty());
      assert_eq!(
        boxes.timed_windows().collect::<Vec<_>>(),
        vec![(0, Some(2000)), (2000, Some(5000))]
      );

      // Single reopen + finish_apart (as take_repeating_fixed does).
      let mut builder = BoxBuilder::default();
      let reopened_root = builder.reopen(boxes);
      let (reopened, _) = builder.finish_apart(reopened_root, &[]);
      assert!(reopened.has_timed_elements());
      assert_eq!(
        reopened.timed_windows().collect::<Vec<_>>(),
        vec![(0, Some(2000)), (2000, Some(5000))]
      );

      // Double reopen (as page_root does: untimed wrapper + timed child).
      let untimed_wrapper = build_at("", Node::container([]), 0, Warnings::empty());
      let mut page_builder = BoxBuilder::default();
      let area = page_builder.reopen(untimed_wrapper);
      let child = page_builder.reopen(reopened);
      page_builder.children_mut(area).push(child);
      let wrapped = page_builder.finish(area);
      assert!(wrapped.has_timed_elements());
      assert_eq!(
        wrapped.timed_windows().collect::<Vec<_>>(),
        vec![(0, Some(2000)), (2000, Some(5000))]
      );
    }

    #[test]
    fn cycles_of_two_and_many_warn_and_preserve_parent_origin() {
      // Cycle of two inside a parent starting at 5s.
      let two = Node::container([timed(
        Some("p"),
        Some("5"),
        Some("10"),
        [
          timed(Some("a"), Some("b"), Some("2"), []),
          timed(Some("b"), Some("a"), Some("3"), []),
        ],
      )]);
      let (w2, warn2) = Warnings::collect(|warnings| {
        Resolver::collect(&two, warnings)
          .expect("timed")
          .resolve(None)
          .windows()
          .collect::<Vec<_>>()
      });
      assert_eq!(
        w2,
        vec![(5000, Some(15000)), (5000, Some(7000)), (5000, Some(8000))]
      );
      assert!(
        warn2
          .iter()
          .any(|w| w.to_string().contains("cyclic `data-start`")),
        "{warn2:?}"
      );

      // Cycle of 10,000 timed siblings where each refers to the next and the last refers to 0.
      const MANY: usize = 10_000;
      let mut ring = Vec::with_capacity(MANY);
      for i in 0..MANY {
        let id = format!("r{i}");
        let next = format!("r{}", (i + 1) % MANY);
        ring.push(timed(Some(&id), Some(&next), Some("100ms"), []));
      }
      let root = Node::container(ring);
      let (w_many, warn_many) = Warnings::collect(|warnings| {
        Resolver::collect(&root, warnings)
          .expect("timed")
          .resolve(None)
          .windows()
          .collect::<Vec<_>>()
      });
      assert_eq!(w_many.len(), MANY);
      assert!(w_many.iter().all(|&w| w == (0, Some(100))));
      assert!(
        warn_many
          .iter()
          .any(|w| w.to_string().contains("cyclic `data-start`")),
        "{warn_many:?}"
      );
    }

    #[test]
    fn references_to_static_children_read_parent_inherited_end() {
      let resolve = |root: Node| {
        Warnings::collect(|warnings| {
          Resolver::collect(&root, warnings)
            .expect("timed")
            .resolve(None)
            .windows()
            .collect::<Vec<_>>()
        })
      };

      // Static child inherits inferred parent end.
      let inferred = Node::container([
        timed(
          None,
          Some("0"),
          None,
          [
            timed(Some("a"), Some("0"), None, []),
            timed(None, Some("0"), Some("2"), []),
          ],
        ),
        timed(None, Some("a"), Some("1"), []),
      ]);
      let (w, warns) = resolve(inferred);
      assert!(warns.is_empty(), "{warns:?}");
      assert_eq!(
        w,
        vec![
          (0, Some(2000)),
          (0, Some(2000)),
          (0, Some(2000)),
          (2000, Some(3000)),
        ]
      );

      // Same two levels deep.
      let nested = Node::container([
        timed(
          None,
          Some("0"),
          None,
          [
            timed(
              None,
              Some("0"),
              None,
              [timed(Some("a"), Some("0"), None, [])],
            ),
            timed(None, Some("0"), Some("2"), []),
          ],
        ),
        timed(None, Some("a"), Some("1"), []),
      ]);
      let (w, warns) = resolve(nested);
      assert!(warns.is_empty(), "{warns:?}");
      assert_eq!(w.last().copied(), Some((2000, Some(3000))));

      // Negative offset from inherited end (`a - 0.5`).
      let overlap = Node::container([
        timed(
          None,
          Some("0"),
          None,
          [
            timed(Some("a"), Some("0"), None, []),
            timed(None, Some("0"), Some("2"), []),
          ],
        ),
        timed(None, Some("a - 0.5"), Some("1"), []),
      ]);
      let (w, warns) = resolve(overlap);
      assert!(warns.is_empty(), "{warns:?}");
      assert_eq!(w.last().copied(), Some((1500, Some(2500))));

      // Parent with explicit duration.
      let explicit = Node::container([
        timed(
          None,
          Some("0"),
          Some("2"),
          [timed(Some("a"), Some("0"), None, [])],
        ),
        timed(None, Some("a"), Some("1"), []),
      ]);
      let (w, warns) = resolve(explicit);
      assert!(warns.is_empty(), "{warns:?}");
      assert_eq!(w.last().copied(), Some((2000, Some(3000))));

      // Parent without any end still warns and starts follower at 0.
      let open_parent = Node::container([
        timed(
          None,
          Some("0"),
          None,
          [timed(Some("a"), Some("0"), None, [])],
        ),
        timed(None, Some("a"), Some("1"), []),
      ]);
      let (w, warns) = resolve(open_parent);
      assert_eq!(w, vec![(0, None), (0, None), (0, Some(1000))]);
      assert!(
        warns
          .iter()
          .any(|w| w.to_string().contains("invalid `data-start`")),
        "{warns:?}"
      );

      // Sequential children inside an inferred parent do not form a false cycle.
      let seq_in_inferred = Node::container([timed(
        None,
        Some("0"),
        None,
        [
          timed(Some("a"), Some("0"), Some("2"), []),
          timed(None, Some("a"), Some("1"), []),
        ],
      )]);
      let (w, warns) = resolve(seq_in_inferred);
      assert!(warns.is_empty(), "{warns:?}");
      assert_eq!(
        w,
        vec![(0, Some(3000)), (0, Some(2000)), (2000, Some(3000))]
      );

      // Static siblings without an own end are skipped by implicit sequential order,
      // both when `c` omits `data-start` and when `c` uses `data-start="b"`.
      for c_start in [None, Some("b")] {
        let static_before_seq = Node::container([timed(
          None,
          Some("0"),
          None,
          [
            timed(Some("a"), Some("0"), None, []),
            timed(Some("b"), None, Some("2"), []),
            timed(Some("c"), c_start, Some("1"), []),
          ],
        )]);
        let (w, warns) = resolve(static_before_seq);
        assert!(warns.is_empty(), "c_start={c_start:?}: {warns:?}");
        assert_eq!(
          w,
          vec![
            (0, Some(3000)),
            (0, Some(3000)),
            (0, Some(2000)),
            (2000, Some(3000)),
          ],
          "c_start={c_start:?}"
        );
      }

      // A static sibling between two timed children is also skipped by implicit order.
      let static_between = Node::container([timed(
        None,
        Some("0"),
        None,
        [
          timed(Some("b"), None, Some("2"), []),
          timed(Some("bg"), Some("0"), None, []),
          timed(Some("c"), None, Some("1"), []),
        ],
      )]);
      let (w, warns) = resolve(static_between);
      assert!(warns.is_empty(), "{warns:?}");
      assert_eq!(
        w,
        vec![
          (0, Some(3000)),
          (0, Some(2000)),
          (0, Some(3000)),
          (2000, Some(3000)),
        ]
      );

      // A static sibling ends with the parent, whose length waits for this one, so nothing can follow it.
      let cycle_in_inferred = Node::container([timed(
        None,
        Some("0"),
        None,
        [
          timed(Some("a"), Some("0"), None, []),
          timed(None, Some("a"), Some("1"), []),
        ],
      )]);
      let (w, warns) = resolve(cycle_in_inferred);
      assert_eq!(w, vec![(0, Some(1000)), (0, Some(1000)), (0, Some(1000))]);
      assert!(
        warns
          .iter()
          .any(|w| w.to_string().contains("invalid `data-start`")),
        "{warns:?}"
      );

      // Followers outside a parent whose children cycle still resolve after the parent ends,
      // both with an explicit `data-start="P"` reference and as a sequential sibling.
      for follower_start in [Some("P"), None] {
        let child_cycle = Node::container([
          timed(
            Some("P"),
            Some("0"),
            None,
            [
              timed(Some("a"), Some("0"), None, []),
              timed(Some("b"), Some("a"), Some("1"), []),
            ],
          ),
          timed(None, follower_start, Some("1"), []),
        ]);
        let (w, warns) = resolve(child_cycle);
        assert_eq!(
          w,
          vec![
            (0, Some(1000)),
            (0, Some(1000)),
            (0, Some(1000)),
            (1000, Some(2000)),
          ],
          "follower_start={follower_start:?}"
        );
        assert!(
          warns
            .iter()
            .any(|w| w.to_string().contains("invalid `data-start`")),
          "{warns:?}"
        );

        let mutual_child_cycle = Node::container([
          timed(
            Some("P"),
            Some("0"),
            None,
            [
              timed(Some("a"), Some("b"), Some("1"), []),
              timed(Some("b"), Some("a"), Some("1"), []),
            ],
          ),
          timed(None, follower_start, Some("1"), []),
        ]);
        let (w, warns) = resolve(mutual_child_cycle);
        assert_eq!(
          w,
          vec![
            (0, Some(1000)),
            (0, Some(1000)),
            (0, Some(1000)),
            (1000, Some(2000)),
          ],
          "mutual follower_start={follower_start:?}"
        );
        assert!(
          warns
            .iter()
            .any(|w| w.to_string().contains("cyclic `data-start`")),
          "{warns:?}"
        );
      }

      for c_start in [None, Some("b")] {
        let (w, warns) = resolve(Node::container([timed(
          None,
          Some("0"),
          None,
          [
            timed(Some("a"), Some("0"), None, []),
            timed(Some("b"), Some("a"), Some("1"), []),
            timed(None, c_start, Some("1"), []),
          ],
        )]));
        assert_eq!(
          w,
          vec![
            (0, Some(2000)),
            (0, Some(2000)),
            (0, Some(1000)),
            (1000, Some(2000)),
          ],
          "c_start={c_start:?}"
        );
        assert_eq!(warns.len(), 1, "{warns:?}");
      }

      let (w, warns) = resolve(Node::container([timed(
        None,
        Some("0"),
        None,
        [
          timed(Some("a"), Some("0"), None, []),
          timed(Some("b"), Some("c"), Some("1"), []),
          timed(Some("c"), Some("a"), Some("1"), []),
        ],
      )]));
      assert_eq!(
        w,
        vec![
          (0, Some(2000)),
          (0, Some(2000)),
          (1000, Some(2000)),
          (0, Some(1000)),
        ]
      );
      assert_eq!(warns.len(), 1, "{warns:?}");

      let (w, warns) = resolve(Node::container([
        timed(
          None,
          Some("0"),
          None,
          [
            timed(Some("a"), Some("0"), None, []),
            timed(None, Some("c"), Some("1"), []),
            timed(None, None, Some("1"), []),
          ],
        ),
        timed(
          None,
          Some("0"),
          None,
          [
            timed(Some("c"), Some("0"), None, []),
            timed(None, Some("a"), Some("1"), []),
          ],
        ),
      ]));
      assert_eq!(
        w,
        vec![
          (0, Some(2000)),
          (0, Some(2000)),
          (0, Some(1000)),
          (1000, Some(2000)),
          (0, Some(1000)),
          (0, Some(1000)),
          (0, Some(1000)),
        ]
      );
      assert_eq!(warns.len(), 1, "{warns:?}");

      let scene = |id, start, still| {
        timed(
          Some(id),
          Some(start),
          None,
          [
            timed(Some(still), Some("0"), None, []),
            timed(None, Some(still), Some("1"), []),
          ],
        )
      };
      let (w, _) = resolve(Node::container([
        scene("P", "0", "a"),
        scene("Q", "P", "c"),
      ]));
      assert_eq!(
        w,
        [vec![(0, Some(1000)); 3], vec![(1000, Some(2000)); 3]].concat()
      );

      let early = |duration| timed(Some("b"), Some("a - 0.5"), duration, []);
      for (last, windows) in [
        (early(None), vec![(1500, Some(2000))]),
        (
          timed(None, Some("0"), Some("3"), [early(Some("1"))]),
          vec![(0, Some(2000)), (1500, Some(2000))],
        ),
      ] {
        let (w, warns) = resolve(timed(
          None,
          Some("0"),
          Some("2"),
          [timed(
            Some("P"),
            Some("0"),
            None,
            [
              timed(Some("a"), Some("0"), None, []),
              timed(None, Some("0"), Some("2"), []),
              last,
            ],
          )],
        ));
        assert_eq!(w, [vec![(0, Some(2000)); 4], windows].concat());
        assert!(warns.is_empty(), "{warns:?}");
      }
    }
  }
}

#[cfg(not(feature = "timeline"))]
mod imp {
  use std::rc::Rc;

  use crate::{
    context::{BoxStyle, RenderResources, ResolvedStyle},
    layout::{
      node::{Name, Node},
      tree::Boxes,
    },
    render_options::RenderOptions,
  };

  #[derive(Clone, Copy, Debug, Default)]
  pub(crate) struct TimedFlag(());

  impl TimedFlag {
    #[inline(always)]
    pub(crate) fn from_attributes(_: &[(Name, Box<str>)]) -> Self {
      Self(())
    }

    #[inline(always)]
    pub(crate) fn or_assign(&mut self, _: Self) {}

    #[inline(always)]
    pub(crate) fn any(self) -> bool {
      false
    }
  }

  #[derive(Clone, Copy, Default)]
  pub(crate) struct TimedCull(());

  impl TimedCull {
    #[inline(always)]
    pub(crate) fn disable_on(_: &mut Rc<ResolvedStyle>) {}

    #[inline(always)]
    pub(crate) fn into_unculled_render_tree(options: RenderOptions<'_>) -> Boxes {
      options.into_render_tree()
    }
  }

  #[derive(Clone, Copy, Default)]
  pub(crate) struct SavedWindow(());

  impl SavedWindow {
    #[inline(always)]
    pub(crate) fn none() -> Self {
      Self(())
    }

    #[inline(always)]
    pub(crate) fn restore(self, _: &TimedWindow) {}
  }

  /// Cache key component for an animated image's local sample time (`()` when `timeline` is off).
  #[derive(Clone, Copy, PartialEq, Eq, Hash)]
  pub struct LocalTimeKey(());

  impl LocalTimeKey {
    #[inline(always)]
    pub(crate) fn for_box(_: &BoxStyle, _: bool) -> Self {
      Self(())
    }
  }

  #[derive(Clone, Copy, Default)]
  pub(crate) struct TimedWindowValue(());

  #[derive(Clone, Default)]
  pub(crate) struct TimedWindow(());

  impl TimedWindow {
    #[inline(always)]
    pub(crate) fn bounds(&self, _: &RenderResources) -> (u64, Option<u64>) {
      (0, None)
    }

    #[inline(always)]
    pub(crate) fn replace(&self, _: TimedWindowValue) -> SavedWindow {
      SavedWindow(())
    }

    #[inline(always)]
    pub(crate) fn local_time_ms(&self, resources: &RenderResources) -> u64 {
      resources.document_time_ms()
    }

    #[cfg(any(
      feature = "png",
      feature = "gif",
      feature = "webp",
      feature = "animation"
    ))]
    #[inline(always)]
    pub(crate) fn sample_time<T>(
      &self,
      resources: &RenderResources,
      sample: impl FnOnce(u64) -> (T, u64),
    ) -> T {
      resources.sample_document_time(sample)
    }
  }

  #[derive(Default)]
  pub(crate) struct ScheduleCursor(());

  #[derive(Clone, Default)]
  pub(crate) struct TimedSchedule(());

  impl TimedSchedule {
    #[inline(always)]
    pub(crate) fn is_empty(&self) -> bool {
      true
    }

    #[inline(always)]
    pub(crate) fn has_entries(&self) -> bool {
      false
    }

    #[inline(always)]
    pub(crate) fn extend(&mut self, _: Self) {}

    #[inline(always)]
    pub(crate) fn windows(&self) -> std::iter::Empty<(u64, Option<u64>)> {
      std::iter::empty()
    }

    #[inline(always)]
    pub(crate) fn build(_: &BoxStyle, _: &Node, _: impl FnOnce(Self) -> Boxes) -> Self {
      Self(())
    }

    #[inline(always)]
    pub(crate) fn check(
      &self,
      _: &mut ScheduleCursor,
      parent_context: &BoxStyle,
      _: usize,
    ) -> Option<TimedWindowValue> {
      let _ = &parent_context.resources.cull_timed;
      Some(TimedWindowValue(()))
    }
  }
}

pub use imp::LocalTimeKey;
pub(crate) use imp::*;
