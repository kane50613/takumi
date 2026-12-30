//! Panics as errors, for bindings whose callers cannot unwind.

use std::panic::{AssertUnwindSafe, catch_unwind};

/// Runs `op`, and returns what a panic in it said as an error.
pub fn caught<R>(op: impl FnOnce() -> R) -> Result<R, String> {
  catch_unwind(AssertUnwindSafe(op)).map_err(|panic| {
    let message = panic
      .downcast_ref::<String>()
      .map(String::as_str)
      .or_else(|| panic.downcast_ref::<&str>().copied())
      .unwrap_or("unknown cause");

    format!("panicked: {message}")
  })
}

#[cfg(test)]
mod tests {
  use std::panic::panic_any;

  use super::caught;

  #[test]
  fn a_panic_is_an_error_with_its_message() {
    let count = 2;

    assert_eq!(caught(|| count), Ok(2));
    assert_eq!(
      caught(|| panic!("{count} pages")),
      Err::<(), _>("panicked: 2 pages".to_owned())
    );
    assert_eq!(
      caught(|| panic!("no pages")),
      Err::<(), _>("panicked: no pages".to_owned())
    );
    assert_eq!(
      caught(|| panic_any(count)),
      Err::<(), _>("panicked: unknown cause".to_owned())
    );
  }
}
