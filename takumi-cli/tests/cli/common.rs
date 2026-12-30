//! What the integration tests share.

use std::{
  env, fs,
  path::{Path, PathBuf},
  process::{self, Command, Output},
};

/// A directory of the system's temporary directory, empty when made and removed when dropped, so
/// no run reads what an earlier one left.
pub struct TempDir(PathBuf);

impl TempDir {
  pub fn new(name: &str) -> Self {
    Self::inside(&env::temp_dir(), name)
  }

  /// A directory on the file system of the built `takumi`, which can be hard linked into it.
  pub fn beside_takumi(name: &str) -> Self {
    Self::inside(Path::new(env!("CARGO_TARGET_TMPDIR")), name)
  }

  fn inside(parent: &Path, name: &str) -> Self {
    let path = parent.join(format!("takumi-cli-{name}-{}", process::id()));

    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    Self(path)
  }

  pub fn join(&self, path: impl AsRef<Path>) -> PathBuf {
    self.0.join(path)
  }

  /// Runs `takumi` in the directory, so its arguments name files inside it.
  pub fn takumi(&self, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_takumi"))
      .current_dir(&self.0)
      .args(arguments)
      .output()
      .expect("runs takumi")
  }
}

impl Drop for TempDir {
  fn drop(&mut self) {
    let _ = fs::remove_dir_all(&self.0);
  }
}

/// Draws `html` into `out.png` of a directory of its own.
pub fn image(name: &str, html: impl AsRef<[u8]>, arguments: &[&str]) -> (Output, TempDir) {
  let dir = TempDir::new(name);

  fs::write(dir.join("page.html"), html).unwrap();
  (
    dir.takumi(&[&["image", "page.html", "-o", "out.png"], arguments].concat()),
    dir,
  )
}
