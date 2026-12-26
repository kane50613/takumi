//! Words quoted for the shell a reader pastes them into.

/// The shell a shown command is quoted for.
#[derive(Clone, Copy)]
pub(crate) enum Shell {
  /// A POSIX shell such as bash or zsh.
  Posix,
  /// PowerShell, whose single quotes expand nothing, so `$` and backticks stay.
  /// <https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_quoting_rules>
  PowerShell,
}

/// The characters PowerShell reads as a single quote.
const POWERSHELL_SINGLE_QUOTES: [char; 5] = ['\'', '\u{2018}', '\u{2019}', '\u{201A}', '\u{201B}'];

impl Shell {
  /// The shell takumi quotes shown commands for on this platform.
  pub(crate) const NATIVE: Self = if cfg!(windows) {
    Self::PowerShell
  } else {
    Self::Posix
  };

  /// `argument` as one word that this shell reads back unchanged.
  pub(crate) fn quote(self, argument: &str) -> String {
    let plain = !argument.is_empty()
      && argument
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./:=@+,".contains(c));

    match self {
      Self::Posix if plain => argument.to_owned(),
      Self::Posix => format!("'{}'", argument.replace('\'', r"'\''")),
      // A leading `@` splats a variable, and a comma joins words into an array.
      Self::PowerShell if plain && !argument.starts_with('@') && !argument.contains(',') => {
        argument.to_owned()
      }
      Self::PowerShell => {
        let mut quoted = String::from("'");

        for c in argument.chars() {
          if POWERSHELL_SINGLE_QUOTES.contains(&c) {
            quoted.push(c);
          }

          quoted.push(c);
        }

        quoted.push('\'');
        quoted
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::Shell;

  #[test]
  fn quotes_what_a_posix_shell_would_split() {
    assert_eq!(Shell::Posix.quote("/opt/it's here"), r"'/opt/it'\''s here'");
    assert_eq!(Shell::Posix.quote(""), "''");
    assert_eq!(Shell::Posix.quote("@release,next"), "@release,next");
  }

  #[test]
  fn a_powershell_quote_expands_nothing() {
    assert_eq!(
      Shell::PowerShell.quote(r"C:\tools\$build"),
      r"'C:\tools\$build'"
    );
    assert_eq!(Shell::PowerShell.quote("it's"), "'it''s'");
    assert_eq!(
      Shell::PowerShell.quote("C:\\Users\\O\u{2019}Connor\\.cargo"),
      "'C:\\Users\\O\u{2019}\u{2019}Connor\\.cargo'"
    );
  }

  #[test]
  fn powershell_quotes_a_splat_or_an_array() {
    assert_eq!(Shell::PowerShell.quote("@release"), "'@release'");
    assert_eq!(Shell::PowerShell.quote("a,b"), "'a,b'");
    assert_eq!(Shell::PowerShell.quote("--branch"), "--branch");
  }
}
