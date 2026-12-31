//! Work side by side, or in turn without the `rayon` feature.

#[cfg(feature = "rayon")]
pub(crate) use rayon::join;

/// Runs both closures in turn, standing in for `rayon::join` without the `rayon` feature.
#[cfg(not(feature = "rayon"))]
pub(crate) fn join<A, B>(a: impl FnOnce() -> A, b: impl FnOnce() -> B) -> (A, B) {
  (a(), b())
}
