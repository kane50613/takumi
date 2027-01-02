//! The only way a document reaches outside itself: reads of local files under the granted roots,
//! `data:` URLs, and (when opened) `http:`/`https:` URLs, within a shared budget.
//!
//! Each local root is an open directory handle, and every read resolves relative to one through
//! `cap-std`, so neither `..`, a symlink, nor a file swapped for a symlink between a check and
//! the read can step outside it, and nothing outside a root is opened or probed.

use std::{
  fmt, fs,
  io::{self, Read},
  path::{self, Component, Path, PathBuf, Prefix},
  sync::{
    Arc, OnceLock,
    atomic::{AtomicUsize, Ordering},
  },
  thread,
};

use cap_std::{
  ambient_authority,
  fs::{Dir, OpenOptions},
};
use takumi_core::resources::data_url::DataUrl;
use url::{Position, Url};

use crate::{
  net::{Budget, MAX_CONCURRENT_REQUESTS, NetClient, NetPolicy},
  shell::Shell,
};

/// The most bytes one resource may hold.
pub(crate) const MAX_RESOURCE_BYTES: u64 = 32 << 20;

/// The most bytes all the resources of one render may hold together.
pub(crate) const MAX_TOTAL_BYTES: u64 = 256 << 20;

/// The most resources one render may load.
pub(crate) const MAX_RESOURCES: usize = 1024;

#[derive(Debug)]
pub(crate) enum Failure {
  Denied { path: PathBuf, has_roots: bool },
  Escapes,
  LocalFromNetwork,
  Network,
  BlockedAddress(String),
  Http(String),
  UnsupportedScheme,
  InvalidData,
  Io(io::Error),
  OverBudget,
  TooManyResources,
  ImportTooDeep,
}

#[derive(Debug)]
pub(crate) struct ResourceError {
  pub(crate) url: Url,
  pub(crate) reason: Failure,
}

impl ResourceError {
  pub(crate) fn fails_render(&self) -> bool {
    matches!(self.reason, Failure::OverBudget)
  }

  pub(crate) fn listing_status(&self) -> &'static str {
    match &self.reason {
      Failure::Io(error) if error.kind() == io::ErrorKind::NotFound => "missing",
      _ => "blocked",
    }
  }
}

fn is_filesystem_root(path: &Path) -> bool {
  matches!(
    path.components().next_back(),
    Some(Component::RootDir | Component::Prefix(_))
  )
}

impl fmt::Display for ResourceError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let Self { url, reason } = self;
    match reason {
      Failure::Denied { path, has_roots } => {
        let parent = path.parent().unwrap_or(path);
        if is_filesystem_root(parent) {
          if *has_roots {
            write!(
              f,
              "{url} is outside the readable directories. A leading `/` resolves from the filesystem root, not the input directory. Use a relative path instead."
            )
          } else {
            write!(
              f,
              "{url} cannot be read, as standard input grants no directory. A leading `/` resolves from the filesystem root. Use a relative path and pass `--root <dir>`."
            )
          }
        } else {
          let directory = Shell::NATIVE.quote(&parent.to_string_lossy());

          if *has_roots {
            write!(
              f,
              "{url} is outside the readable directories. Pass `--allow-read {directory}` to allow it."
            )
          } else {
            let root = std::env::current_dir()
              .ok()
              .filter(|cwd| parent.starts_with(cwd))
              .map_or_else(|| directory.clone(), |_| ".".to_owned());
            write!(
              f,
              "{url} cannot be read, as standard input grants no directory. Pass `--root {root}` to allow it."
            )
          }
        }
      }
      Failure::Escapes => write!(
        f,
        "{url} is an absolute symlink, or one that leads out of its readable directory, and takumi follows neither, even into another readable directory. Make the symlink relative, reference the file it points to, or pass a `--root` that holds both."
      ),
      Failure::LocalFromNetwork => write!(
        f,
        "{url} is a local file, which a page from the network cannot read."
      ),
      Failure::Network => write!(
        f,
        "{url} needs the network. Pass `--allow-net` to allow it."
      ),
      Failure::BlockedAddress(ip) => write!(
        f,
        "{url} resolves to a non-public address ({ip}), which takumi blocks."
      ),
      Failure::Http(detail) => write!(f, "{url} could not be fetched: {detail}"),
      Failure::UnsupportedScheme => write!(f, "{url} has a scheme takumi cannot load."),
      Failure::InvalidData => write!(f, "{url} is not a valid data: URL."),
      Failure::Io(error) => write!(f, "{url} could not be read: {error}"),
      Failure::OverBudget => write!(
        f,
        "{url} goes past the limit of {} MiB per resource or {} MiB in total.",
        MAX_RESOURCE_BYTES >> 20,
        MAX_TOTAL_BYTES >> 20
      ),
      Failure::TooManyResources => write!(
        f,
        "{url} was skipped because the render reached the limit of {MAX_RESOURCES} resources."
      ),

      Failure::ImportTooDeep => write!(
        f,
        "{url} is nested deeper than {} `@import` levels, so takumi left it out.",
        crate::stylesheet::MAX_IMPORT_DEPTH
      ),
    }
  }
}

impl std::error::Error for ResourceError {}

/// A loaded resource, its optional HTTP `Content-Type` charset label, and its final URL.
pub(crate) struct LoadedResource {
  pub(crate) bytes: Vec<u8>,
  pub(crate) charset: Option<String>,
  pub(crate) final_url: Url,
}

/// A granted directory: its absolute path, to match a URL against by name, and its handle.
#[derive(Debug)]
struct Root {
  path: PathBuf,
  /// The path with its symlinks followed, when that differs: a document named through the
  /// working directory carries this name, as macOS reports `/private/tmp` for `/tmp`.
  resolved: Option<PathBuf>,
  dir: Dir,
}

impl Root {
  fn open(root: &Path) -> io::Result<Self> {
    let with_path =
      |error: io::Error| io::Error::new(error.kind(), format!("{}: {error}", root.display()));
    let path = absolute_path(root).map_err(with_path)?;
    let dir = Dir::open_ambient_dir(&path, ambient_authority()).map_err(with_path)?;
    let resolved = fs::canonicalize(&path)
      .ok()
      .and_then(|resolved| lexical(&resolved))
      .filter(|resolved| *resolved != path);

    Ok(Self {
      path,
      resolved,
      dir,
    })
  }

  /// The path of `file` inside the directory, under either name of the directory.
  fn relative(&self, file: &Path) -> Option<PathBuf> {
    file
      .strip_prefix(&self.path)
      .ok()
      .or_else(|| file.strip_prefix(self.resolved.as_ref()?).ok())
      .map(Path::to_path_buf)
  }
}

/// The directories and network policy a document may read through, and what it has read so far.
#[derive(Debug)]
pub(crate) struct Sandbox {
  roots: Vec<Root>,
  from_network: bool,
  net: NetClient,
  budget: Arc<Budget>,
}

impl Sandbox {
  /// A sandbox reading under `roots` with the network closed.
  #[cfg(test)]
  pub(crate) fn new(roots: impl IntoIterator<Item = PathBuf>) -> io::Result<Self> {
    Self::new_local(roots, false)
  }

  /// A sandbox for a local HTML file or standard input.
  pub(crate) fn new_local(
    roots: impl IntoIterator<Item = PathBuf>,
    allow_net: bool,
  ) -> io::Result<Self> {
    let roots = roots
      .into_iter()
      .map(|root| Root::open(&root))
      .collect::<io::Result<_>>()?;

    let policy = if allow_net {
      NetPolicy::PublicOnly
    } else {
      NetPolicy::Closed
    };

    Ok(Self {
      roots,
      from_network: false,
      net: NetClient::new(policy),
      budget: Arc::new(Budget::default()),
    })
  }

  /// A sandbox for an HTML page fetched from `initial_url`. It never reads local files.
  pub(crate) fn new_remote(initial_url: &Url) -> Self {
    Self {
      roots: Vec::new(),
      from_network: true,
      net: NetClient::new(NetPolicy::for_input_url(initial_url)),
      budget: Arc::new(Budget::default()),
    }
  }

  fn err(url: &Url) -> impl FnOnce(Failure) -> ResourceError + '_ {
    move |reason| ResourceError {
      url: url.clone(),
      reason,
    }
  }

  #[cfg(test)]
  pub(crate) fn read(&self, url: &Url) -> Result<Vec<u8>, ResourceError> {
    self.read_with_charset(url).map(|loaded| loaded.bytes)
  }

  pub(crate) fn read_with_charset(&self, url: &Url) -> Result<LoadedResource, ResourceError> {
    self.load(url).map_err(Self::err(url))
  }

  /// Reads multiple resources, fetching `http:`/`https:` URLs in parallel up to
  /// [`MAX_CONCURRENT_REQUESTS`] at once, and returns results in the exact input order. Nothing
  /// more is read once one is over the budget, which the rest then report.
  pub(crate) fn read_many(&self, urls: &[Url]) -> Vec<Result<Vec<u8>, ResourceError>> {
    let over_budget = OnceLock::new();
    let read = |url: &Url| {
      if let Some(url) = over_budget.get() {
        return Err(Self::err(url)(Failure::OverBudget));
      }
      let bytes = self.load(url).map(|loaded| loaded.bytes);
      if matches!(bytes, Err(Failure::OverBudget)) {
        let _ = over_budget.set(url.clone());
      }
      bytes.map_err(Self::err(url))
    };
    let (network, local): (Vec<_>, Vec<_>) = urls
      .iter()
      .enumerate()
      .partition(|(_, url)| matches!(url.scheme(), "http" | "https"));
    let mut results = local
      .into_iter()
      .map(|(index, url)| (index, read(url)))
      .collect::<Vec<_>>();
    let next = AtomicUsize::new(0);

    thread::scope(|scope| {
      let workers = (0..network.len().min(MAX_CONCURRENT_REQUESTS))
        .map(|_| {
          scope.spawn(|| {
            let mut fetched = Vec::new();
            while let Some(&(index, url)) = network.get(next.fetch_add(1, Ordering::Relaxed)) {
              fetched.push((index, read(url)));
            }
            fetched
          })
        })
        .collect::<Vec<_>>();
      for worker in workers {
        results.extend(worker.join().expect("a fetch does not panic"));
      }
    });
    results.sort_unstable_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
  }

  fn load(&self, url: &Url) -> Result<LoadedResource, Failure> {
    if matches!(url.scheme(), "http" | "https") {
      let response = self.net.fetch(url, &self.budget)?;
      return Ok(LoadedResource {
        bytes: response.bytes,
        charset: response.charset,
        final_url: response.final_url,
      });
    }

    self.budget.start()?;
    let bytes = match self.resource(url)? {
      Resource::Data(bytes) => bytes,
      Resource::File(root, relative, _) => {
        let mut bytes = Vec::new();
        Self::open(root, relative)?
          .take(MAX_RESOURCE_BYTES + 1)
          .read_to_end(&mut bytes)
          .map_err(Failure::Io)?;
        bytes
      }
      Resource::Network => unreachable!("handled above"),
    };

    self.budget.add(bytes.len() as u64)?;
    Ok(LoadedResource {
      bytes,
      charset: None,
      final_url: url.clone(),
    })
  }

  pub(crate) fn check(&self, url: &Url) -> Result<(), ResourceError> {
    self
      .resource(url)
      .and_then(|resource| match resource {
        Resource::Data(bytes) => {
          if bytes.len() as u64 > MAX_RESOURCE_BYTES {
            Err(Failure::OverBudget)
          } else {
            Ok(())
          }
        }
        Resource::File(_, _, size) => {
          if size > MAX_RESOURCE_BYTES {
            Err(Failure::OverBudget)
          } else {
            Ok(())
          }
        }
        Resource::Network => self.net.check(url),
      })
      .map_err(Self::err(url))
  }

  fn resource(&self, url: &Url) -> Result<Resource<'_>, Failure> {
    match url.scheme() {
      "data" => decode_data(url).map(Resource::Data),
      "file" if self.from_network => Err(Failure::LocalFromNetwork),
      "file" => self.regular_file(url),
      "http" | "https" => Ok(Resource::Network),
      _ => Err(Failure::UnsupportedScheme),
    }
  }

  /// The file `url` names, opened through the root whose path holds it. Only a regular file
  /// opens, so a FIFO or a device under a root cannot hold the render up.
  fn open(root: &Root, relative: PathBuf) -> Result<cap_std::fs::File, Failure> {
    let mut options = OpenOptions::new();

    options.read(true);

    // A file swapped for a FIFO after the check above still cannot block the open.
    #[cfg(unix)]
    {
      use cap_std::fs::OpenOptionsExt;

      options.custom_flags(libc::O_NONBLOCK);
    }

    let file = root
      .dir
      .open_with(&relative, &options)
      .map_err(open_error)?;

    if !file.metadata().map_err(open_error)?.is_file() {
      return Err(not_a_file());
    }

    Ok(file)
  }

  /// The root holding the regular file `url` names, the file's path inside it, and its size, read
  /// from its metadata without opening it. A URL naming another machine never reaches it.
  fn regular_file(&self, url: &Url) -> Result<Resource<'_>, Failure> {
    if url
      .host_str()
      .is_some_and(|host| !host.is_empty() && !host.eq_ignore_ascii_case("localhost"))
    {
      return Err(Failure::Network);
    }

    if has_illegal_encoded_byte(url) {
      return Err(Failure::Io(io::Error::new(
        io::ErrorKind::InvalidInput,
        "an encoded slash, backslash, or NUL cannot be part of a file name",
      )));
    }

    let path = url
      .to_file_path()
      .ok()
      .and_then(|path| lexical(&path))
      .ok_or(Failure::UnsupportedScheme)?;
    let mut grants: Vec<(&Root, PathBuf)> = self
      .roots
      .iter()
      .filter_map(|root| Some((root, root.relative(&path)?)))
      .filter(|(_, relative)| !relative.as_os_str().is_empty())
      .collect();

    // The deepest grant tries first, so a symlink granted inside another grant opens through its
    // own handle, and an outer grant still reads a symlink whose target leaves the inner one.
    grants.sort_by_key(|(_, relative)| relative.components().count());

    let mut escaped = Failure::Denied {
      path,
      has_roots: !self.roots.is_empty(),
    };

    for (root, relative) in grants {
      match root.dir.metadata(&relative).map_err(open_error) {
        Ok(metadata) if metadata.is_file() => {
          return Ok(Resource::File(root, relative, metadata.len()));
        }
        Ok(_) => return Err(not_a_file()),
        Err(error @ Failure::Escapes) => escaped = error,
        Err(error) => return Err(error),
      }
    }

    Err(escaped)
  }
}

enum Resource<'a> {
  Data(Vec<u8>),
  File(&'a Root, PathBuf, u64),
  Network,
}

/// Whether `url`'s path encodes a byte no file name can hold, a slash, a NUL, or on Windows a
/// backslash, which Chromium's `FileURLToFilePath` refuses.
/// <https://source.chromium.org/chromium/chromium/src/+/main:net/base/filename_util.cc>
fn has_illegal_encoded_byte(url: &Url) -> bool {
  let path = url.path().to_ascii_lowercase();

  path.contains("%2f") || path.contains("%00") || (cfg!(windows) && path.contains("%5c"))
}

/// The error for a failed open of `url` through a root. cap-std refuses a path that resolves
/// outside the root as permission denied with no OS error code, unlike a file the OS refuses,
/// except on FreeBSD, where a metadata read beneath the root returns the raw `ENOTCAPABLE`.
fn open_error(error: io::Error) -> Failure {
  let escapes = error.kind() == io::ErrorKind::PermissionDenied && error.raw_os_error().is_none();
  #[cfg(target_os = "freebsd")]
  let escapes = escapes || error.raw_os_error() == Some(libc::ENOTCAPABLE);

  if escapes {
    Failure::Escapes
  } else {
    Failure::Io(error)
  }
}

/// The error for `url` naming something other than a regular file.
fn not_a_file() -> Failure {
  Failure::Io(io::Error::new(
    io::ErrorKind::InvalidInput,
    "not a regular file",
  ))
}

/// The bytes a `data:` URL holds.
fn decode_data(url: &Url) -> Result<Vec<u8>, Failure> {
  DataUrl::decode(&url[..Position::AfterQuery])
    .map(|data| data.bytes)
    .map_err(|_| Failure::InvalidData)
}

/// `path` made absolute against the working directory, without `.` and `..`.
pub(crate) fn absolute_path(path: &Path) -> io::Result<PathBuf> {
  lexical(&resolve_parents(&path::absolute(path)?)?).ok_or_else(|| {
    io::Error::new(
      io::ErrorKind::InvalidInput,
      "names another machine or a device, which takumi does not read",
    )
  })
}

/// `path` with everything up to its last `..` resolved as Unix does, which follows a symlink before
/// it steps to the parent. Windows steps up by name, as [`lexical`] does.
fn resolve_parents(path: &Path) -> io::Result<PathBuf> {
  let components: Vec<_> = path.components().collect();
  let last_parent = components
    .iter()
    .rposition(|component| *component == Component::ParentDir);

  match last_parent {
    Some(last) if cfg!(unix) => {
      let (parents, rest) = components.split_at(last + 1);
      let mut resolved = fs::canonicalize(parents.iter().collect::<PathBuf>())?;

      resolved.extend(rest);

      Ok(resolved)
    }
    _ => Ok(path.to_path_buf()),
  }
}

/// `path` with `.` and `..` resolved by name alone, none when it names another machine or a
/// device, as a Windows UNC path does.
fn lexical(path: &Path) -> Option<PathBuf> {
  let mut resolved = PathBuf::new();

  for component in path.components() {
    match component {
      Component::Prefix(prefix) => match prefix.kind() {
        Prefix::Disk(_) => resolved.push(component),
        // `\\?\C:\` names the same directory as `C:\`, which is how a `file:` URL names it.
        Prefix::VerbatimDisk(disk) => resolved.push(format!("{}:", char::from(disk))),
        Prefix::UNC(..) | Prefix::VerbatimUNC(..) | Prefix::Verbatim(_) | Prefix::DeviceNS(_) => {
          return None;
        }
      },
      Component::RootDir => resolved.push(component),
      Component::CurDir => {}
      Component::ParentDir => {
        resolved.pop();
      }
      Component::Normal(name) => resolved.push(name),
    }
  }

  Some(resolved)
}

/// The `file:` URL of a directory, ending in a slash so relative references resolve inside it.
pub(crate) fn directory_url(directory: &Path) -> io::Result<Url> {
  Url::from_directory_path(absolute_path(directory)?)
    .map_err(|()| io::Error::new(io::ErrorKind::InvalidInput, "not an absolute path"))
}

#[cfg(test)]
mod tests {
  use super::*;

  fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("takumi-cli-{name}-{}", std::process::id()));

    fs::create_dir_all(&dir).unwrap();

    dir
  }

  #[test]
  fn reads_a_file_under_a_root() {
    let root = temp_dir("under-root");

    fs::write(root.join("a.css"), "a{}").unwrap();

    let sandbox = Sandbox::new([root.clone()]).unwrap();
    let url = directory_url(&root).unwrap().join("a.css").unwrap();

    assert_eq!(sandbox.read(&url).unwrap(), b"a{}");
  }

  #[cfg(unix)]
  #[test]
  fn the_hint_quotes_a_directory_with_a_space() {
    let denied = ResourceError {
      url: Url::parse("file:///home/me/my%20assets/a.png").unwrap(),
      reason: Failure::Denied {
        path: "/home/me/my assets/a.png".into(),
        has_roots: true,
      },
    };

    assert!(
      denied
        .to_string()
        .contains("`--allow-read '/home/me/my assets'`")
    );
  }

  #[cfg(unix)]
  #[test]
  fn root_relative_denied_does_not_suggest_allowing_root() {
    let with_roots = ResourceError {
      url: Url::parse("file:///photo.png").unwrap(),
      reason: Failure::Denied {
        path: "/photo.png".into(),
        has_roots: true,
      },
    }
    .to_string();

    assert!(!with_roots.contains("--allow-read"), "{with_roots}");
    assert!(with_roots.contains("leading `/`"), "{with_roots}");
    assert!(with_roots.contains("relative path"), "{with_roots}");
    assert!(!with_roots.contains("<base href>"), "{with_roots}");
    assert!(!with_roots.contains("  "), "{with_roots}");

    let from_stdin = ResourceError {
      url: Url::parse("file:///photo.png").unwrap(),
      reason: Failure::Denied {
        path: "/photo.png".into(),
        has_roots: false,
      },
    }
    .to_string();

    assert!(!from_stdin.contains("--root /"), "{from_stdin}");
    assert!(from_stdin.contains("leading `/`"), "{from_stdin}");
    assert!(from_stdin.contains("--root <dir>"), "{from_stdin}");
    assert!(!from_stdin.contains("<base href>"), "{from_stdin}");
    assert!(!from_stdin.contains("  "), "{from_stdin}");
  }

  #[cfg(windows)]
  #[test]
  fn drive_root_denied_does_not_suggest_allowing_drive_root() {
    let denied = ResourceError {
      url: Url::parse("file:///C:/photo.png").unwrap(),
      reason: Failure::Denied {
        path: r"C:\photo.png".into(),
        has_roots: true,
      },
    }
    .to_string();

    assert!(!denied.contains("--allow-read"), "{denied}");
    assert!(denied.contains("leading `/`"), "{denied}");
    assert!(denied.contains("relative path"), "{denied}");
  }

  #[test]
  fn denies_a_file_outside_every_root() {
    let root = temp_dir("outside-root");
    let outside = temp_dir("outside-other");

    fs::write(outside.join("secret.txt"), "secret").unwrap();

    let sandbox = Sandbox::new([root.clone()]).unwrap();
    let url = directory_url(&root)
      .unwrap()
      .join(&format!(
        "../{}/secret.txt",
        outside.file_name().unwrap().to_string_lossy()
      ))
      .unwrap();

    assert!(matches!(
      sandbox.read(&url),
      Err(ResourceError {
        reason: Failure::Denied { .. },
        ..
      })
    ));
  }

  #[cfg(unix)]
  #[test]
  fn denies_a_symlink_that_points_outside_a_root() {
    let root = temp_dir("symlink-root");
    let outside = temp_dir("symlink-outside");

    fs::write(outside.join("secret.txt"), "secret").unwrap();
    let _ = fs::remove_file(root.join("link.txt"));
    std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("link.txt")).unwrap();

    let sandbox = Sandbox::new([root.clone()]).unwrap();
    let url = directory_url(&root).unwrap().join("link.txt").unwrap();

    assert!(matches!(
      sandbox.read(&url),
      Err(ResourceError {
        reason: Failure::Escapes,
        ..
      })
    ));
  }

  #[cfg(unix)]
  #[test]
  fn a_root_named_through_a_symlink_holds_files_named_through_its_target() {
    let target = fs::canonicalize(temp_dir("resolved-target")).unwrap();
    let link = temp_dir("resolved-links").join("link");

    fs::write(target.join("a.css"), "a{}").unwrap();
    let _ = fs::remove_file(&link);
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let sandbox = Sandbox::new([link.clone()]).unwrap();

    for named in [&target, &link] {
      let url = directory_url(named).unwrap().join("a.css").unwrap();

      assert_eq!(sandbox.read(&url).unwrap(), b"a{}", "{url}");
    }
  }

  #[cfg(unix)]
  #[test]
  fn a_parent_of_a_symlink_is_the_parent_of_its_target() {
    let root = temp_dir("symlink-parent");
    let leaf = root.join("site/deep/leaf");
    let link = root.join("site/link");

    fs::create_dir_all(&leaf).unwrap();
    fs::remove_file(&link).ok();
    std::os::unix::fs::symlink("deep/leaf", &link).unwrap();

    assert_eq!(
      absolute_path(&link.join("../../note.html")).unwrap(),
      fs::canonicalize(root.join("site"))
        .unwrap()
        .join("note.html")
    );
  }

  #[test]
  fn a_symlink_granted_inside_another_grant_reads_through_its_own_grant() {
    let outer = temp_dir("nested-grant-outer");
    let shared = temp_dir("nested-grant-shared");
    let link = outer.join("assets");

    fs::write(shared.join("logo.css"), "a{}").unwrap();
    let _ = fs::remove_file(&link);
    std::os::unix::fs::symlink(&shared, &link).unwrap();

    let sandbox = Sandbox::new([outer.clone(), link.clone()]).unwrap();
    let url = directory_url(&link).unwrap().join("logo.css").unwrap();

    assert_eq!(sandbox.read(&url).unwrap(), b"a{}");
  }

  #[cfg(unix)]
  #[test]
  fn an_outer_grant_reads_a_symlink_that_leaves_an_inner_grant() {
    let site = temp_dir("outer-grant-site");
    let assets = site.join("assets");
    let link = assets.join("logo.css");

    fs::create_dir_all(&assets).unwrap();
    fs::create_dir_all(site.join("shared")).unwrap();
    fs::write(site.join("shared/logo.css"), "a{}").unwrap();
    let _ = fs::remove_file(&link);
    std::os::unix::fs::symlink("../shared/logo.css", &link).unwrap();

    let url = directory_url(&assets).unwrap().join("logo.css").unwrap();

    for roots in [
      [site.clone(), assets.clone()],
      [assets.clone(), site.clone()],
    ] {
      let sandbox = Sandbox::new(roots).unwrap();

      assert_eq!(sandbox.read(&url).unwrap(), b"a{}");
    }
  }

  #[cfg(unix)]
  #[test]
  fn refuses_a_fifo_without_blocking() {
    let root = temp_dir("fifo");
    let fifo = root.join("pipe.css");
    let _ = fs::remove_file(&fifo);
    let status = std::process::Command::new("mkfifo")
      .arg(&fifo)
      .status()
      .unwrap();

    assert!(status.success());

    let sandbox = Sandbox::new([root.clone()]).unwrap();
    let url = directory_url(&root).unwrap().join("pipe.css").unwrap();

    assert!(matches!(
      sandbox.read(&url),
      Err(ResourceError {
        reason: Failure::Io(_),
        ..
      })
    ));
    assert!(sandbox.check(&url).is_err());
  }

  #[test]
  fn never_probes_a_missing_file_outside_every_root() {
    let root = temp_dir("probe-root");
    let sandbox = Sandbox::new([root.clone()]).unwrap();
    let url = directory_url(&root)
      .unwrap()
      .join("../takumi-cli-no-such-file")
      .unwrap();

    assert!(matches!(
      sandbox.read(&url),
      Err(ResourceError {
        reason: Failure::Denied { .. },
        ..
      })
    ));
  }

  #[test]
  fn an_encoded_slash_names_no_directory() {
    let root = temp_dir("encoded-slash");

    fs::create_dir_all(root.join("dir")).unwrap();
    fs::write(root.join("dir/style.css"), "a{}").unwrap();

    let sandbox = Sandbox::new([root.clone()]).unwrap();
    let url = directory_url(&root)
      .unwrap()
      .join("dir%2Fstyle.css")
      .unwrap();

    assert!(matches!(
      sandbox.read(&url),
      Err(ResourceError {
        reason: Failure::Io(_),
        ..
      })
    ));
  }

  #[test]
  fn a_file_url_naming_another_machine_never_reaches_it() {
    let sandbox = Sandbox::new([]).unwrap();

    assert!(matches!(
      sandbox.read(&Url::parse("file://attacker.example/share/a.png").unwrap()),
      Err(ResourceError {
        reason: Failure::Network,
        ..
      })
    ));
  }

  #[test]
  fn never_reaches_the_network_without_allow_net() {
    let sandbox = Sandbox::new([]).unwrap();

    for url in ["https://example.com/a.css", "http://169.254.169.254/latest"] {
      let err = sandbox.read(&Url::parse(url).unwrap()).unwrap_err();
      assert!(matches!(err.reason, Failure::Network));
      assert!(err.to_string().contains("--allow-net"), "{err}");
    }
    assert!(matches!(
      sandbox.read(&Url::parse("ftp://example.com/a.css").unwrap()),
      Err(ResourceError {
        reason: Failure::UnsupportedScheme,
        ..
      })
    ));
  }

  #[test]
  fn remote_sandbox_never_reads_local_files() {
    let root = temp_dir("remote-no-local");
    fs::write(root.join("secret.css"), "a{}").unwrap();
    let file_url = directory_url(&root).unwrap().join("secret.css").unwrap();

    let sandbox = Sandbox::new_remote(&Url::parse("https://example.com/").unwrap());
    assert!(matches!(
      sandbox.read(&file_url),
      Err(ResourceError {
        reason: Failure::LocalFromNetwork,
        ..
      })
    ));
  }

  #[test]
  fn checks_a_data_url_payload() {
    let sandbox = Sandbox::new([]).unwrap();

    assert!(matches!(
      sandbox.check(&Url::parse("DATA:image/png;base64,A").unwrap()),
      Err(ResourceError {
        reason: Failure::InvalidData,
        ..
      })
    ));
  }

  #[test]
  fn decodes_a_data_url_with_no_root() {
    let sandbox = Sandbox::new([]).unwrap();
    let url = Url::parse("data:text/css;base64,YXt9").unwrap();

    assert_eq!(sandbox.read(&url).unwrap(), b"a{}");
  }

  #[test]
  fn resources_past_the_limit_skip_with_a_warning() {
    let sandbox = Sandbox::new([]).unwrap();
    let url = Url::parse("data:text/css;base64,YXt9").unwrap();

    for _ in 0..MAX_RESOURCES {
      assert_eq!(sandbox.read(&url).unwrap(), b"a{}");
    }

    let error = sandbox.read(&url).unwrap_err();
    assert!(matches!(error.reason, Failure::TooManyResources));
    assert!(!error.fails_render());
    assert!(error.to_string().contains("skipped"));
  }

  #[test]
  fn a_file_past_the_size_limit_is_over_budget() {
    let root = temp_dir("budget");
    let path = root.join("big.bin");

    fs::File::create(&path)
      .unwrap()
      .set_len(MAX_RESOURCE_BYTES + 1)
      .unwrap();

    let sandbox = Sandbox::new([root.clone()]).unwrap();
    let url = directory_url(&root).unwrap().join("big.bin").unwrap();

    assert!(matches!(
      sandbox.read(&url),
      Err(ResourceError {
        reason: Failure::OverBudget,
        ..
      })
    ));
    assert!(matches!(
      sandbox.check(&url),
      Err(ResourceError {
        reason: Failure::OverBudget,
        ..
      })
    ));
  }

  #[cfg(unix)]
  #[test]
  fn an_unreadable_file_under_a_root_is_skipped_not_an_escape() {
    use std::os::unix::fs::PermissionsExt;

    let root = temp_dir("unreadable");
    let path = root.join("locked.css");

    fs::write(&path, "a{}").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();

    let sandbox = Sandbox::new([root.clone()]).unwrap();
    let url = directory_url(&root).unwrap().join("locked.css").unwrap();
    let result = sandbox.read(&url);

    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();

    // Root reads any file, so only an unprivileged run sees the denial.
    if let Err(error) = result {
      assert!(
        matches!(
          error,
          ResourceError {
            reason: Failure::Io(_),
            ..
          }
        ),
        "{error:?}"
      );
      assert!(!error.fails_render());
    }
  }

  #[cfg(windows)]
  #[test]
  fn a_verbatim_disk_root_matches_its_file_urls() {
    assert_eq!(
      lexical(Path::new(r"\\?\C:\site\a.png")),
      Some(PathBuf::from(r"C:\site\a.png"))
    );
  }
}
