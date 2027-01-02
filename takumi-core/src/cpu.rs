//! Runs a loop with the widest vectors the CPU has.

#[cfg(all(test, target_arch = "x86_64"))]
use std::sync::atomic::{AtomicU8, Ordering};

/// The instruction sets a loop is compiled for besides the target's own.
#[cfg(target_arch = "x86_64")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Level {
  Baseline,
  Avx2,
  Avx512,
}

#[cfg(target_arch = "x86_64")]
impl Level {
  /// What this CPU has. The standard library remembers the answer.
  #[inline]
  pub(crate) fn detect() -> Self {
    let level = if is_x86_feature_detected!("avx512f")
      && is_x86_feature_detected!("avx512bw")
      && is_x86_feature_detected!("avx512dq")
      && is_x86_feature_detected!("avx512vl")
    {
      Self::Avx512
    } else if is_x86_feature_detected!("avx2") {
      Self::Avx2
    } else {
      Self::Baseline
    };

    #[cfg(test)]
    let level = match CAP.load(Ordering::Relaxed) {
      0 => Self::Baseline,
      1 => level.min(Self::Avx2),
      _ => level,
    };

    level
  }
}

/// Runs `work` compiled for the widest vectors the CPU has. The closure and what it calls need
/// `#[inline(always)]`, as code that stays outside keeps the target's own vectors.
#[inline(always)]
pub fn dispatch<T>(work: impl FnOnce() -> T) -> T {
  #[cfg(target_arch = "x86_64")]
  {
    #[target_feature(enable = "avx2")]
    fn avx2<T>(work: impl FnOnce() -> T) -> T {
      work()
    }

    #[target_feature(enable = "avx512f,avx512bw,avx512dq,avx512vl")]
    fn avx512<T>(work: impl FnOnce() -> T) -> T {
      work()
    }

    match Level::detect() {
      // SAFETY: The CPU has every feature the function enables.
      Level::Avx512 => return unsafe { avx512(work) },
      // SAFETY: As above.
      Level::Avx2 => return unsafe { avx2(work) },
      Level::Baseline => {}
    }
  }
  work()
}

/// The highest level tests let [`dispatch`] use. Other tests may run at a lower one meanwhile,
/// which gives them the same results.
#[cfg(all(test, target_arch = "x86_64"))]
static CAP: AtomicU8 = AtomicU8::new(u8::MAX);

/// What `work` returns at each level this CPU has.
#[cfg(all(test, target_arch = "x86_64"))]
pub(crate) fn at_each_level<T>(work: impl Fn() -> T) -> Vec<T> {
  let results = [0, 1, u8::MAX].map(|cap| {
    CAP.store(cap, Ordering::Relaxed);
    work()
  });

  results.into()
}
