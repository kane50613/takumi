//! Runs `takumi` against a local HTTP test server (never the real internet).

use std::{
  fs,
  io::{Read, Write},
  net::{SocketAddr, TcpListener},
  sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
  },
  thread::{self, JoinHandle},
  time::Duration,
};

use crate::common::TempDir;

/// A 1×1 red PNG.
const RED_PNG: &[u8] = &[
  137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0,
  0, 144, 119, 83, 222, 0, 0, 0, 12, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 0, 0, 3, 1, 1, 0,
  201, 254, 146, 239, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

const FONT_BYTES: &[u8] = include_bytes!("../../assets/Geist[wght].woff2");

/// Minimal single-threaded HTTP/1.1 test server on `127.0.0.1:0`.
struct TestServer {
  addr: SocketAddr,
  stop: Arc<AtomicBool>,
  handle: Option<JoinHandle<()>>,
}

impl TestServer {
  fn start(
    handler: impl Fn(&str) -> (u16, Vec<(&'static str, String)>, Vec<u8>) + Send + Sync + 'static,
  ) -> Self {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let handler = Arc::new(handler);

    let handle = thread::spawn(move || {
      while !stop_flag.load(Ordering::Relaxed) {
        match listener.accept() {
          Ok((mut stream, _)) => {
            let handler = Arc::clone(&handler);
            thread::spawn(move || {
              let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
              let mut buf = [0u8; 4096];
              let Ok(n) = stream.read(&mut buf) else {
                return;
              };
              let req = String::from_utf8_lossy(&buf[..n]);
              let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
              let (status, headers, body) = handler(path);
              let reason = match status {
                200 => "OK",
                302 => "Found",
                404 => "Not Found",
                _ => "Status",
              };
              let mut head = format!(
                "HTTP/1.1 {status} {reason}\r\nConnection: close\r\nContent-Length: {}\r\n",
                body.len()
              );
              for (k, v) in headers {
                head.push_str(&format!("{k}: {v}\r\n"));
              }
              head.push_str("\r\n");
              let _ = stream.write_all(head.as_bytes());
              let _ = stream.write_all(&body);
            });
          }
          Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
            thread::sleep(Duration::from_millis(5));
          }
          Err(_) => break,
        }
      }
    });

    Self {
      addr,
      stop,
      handle: Some(handle),
    }
  }

  fn url(&self, path: &str) -> String {
    format!("http://{}{}", self.addr, path)
  }
}

impl Drop for TestServer {
  fn drop(&mut self) {
    self.stop.store(true, Ordering::Relaxed);
    if let Some(handle) = self.handle.take() {
      let _ = handle.join();
    }
  }
}

#[test]
fn renders_http_page_with_stylesheet_font_image_and_redirect() {
  let server = TestServer::start(|path| match path {
    "/old" => (302, vec![("Location", "/site/index.html".into())], vec![]),
    "/site/index.html" => (
      200,
      vec![("Content-Type", "text/html; charset=utf-8".into())],
      br#"<!doctype html>
<html>
<head><link rel="stylesheet" href="style.css"></head>
<body><h1>Hello</h1><img src="red.png"></body>
</html>"#
        .to_vec(),
    ),
    "/site/style.css" => (
      200,
      vec![("Content-Type", "text/css".into())],
      br#"@font-face { font-family: TestFont; src: url(font.woff2); }
body { font-family: TestFont; background: #fff; }"#
        .to_vec(),
    ),
    "/site/font.woff2" => (
      200,
      vec![("Content-Type", "font/woff2".into())],
      FONT_BYTES.to_vec(),
    ),
    "/site/red.png" => (
      200,
      vec![("Content-Type", "image/png".into())],
      RED_PNG.to_vec(),
    ),
    _ => (404, vec![], b"not found".to_vec()),
  });

  let dir = TempDir::new("net-full");
  let url = server.url("/old");

  // Short form PNG
  let png = dir.takumi(&[&url, "-o", "out.png", "--log", "debug", "--deny-warnings"]);
  let stderr = String::from_utf8_lossy(&png.stderr);
  assert!(png.status.success(), "{stderr}");
  assert!(
    fs::read(dir.join("out.png"))
      .unwrap()
      .starts_with(b"\x89PNG")
  );
  assert!(stderr.contains("style.css"), "{stderr}");
  assert!(stderr.contains("font.woff2"), "{stderr}");
  assert!(stderr.contains("red.png"), "{stderr}");

  // Short form PDF
  let pdf = dir.takumi(&[&url, "-o", "out.pdf", "--deny-warnings"]);
  assert!(
    pdf.status.success(),
    "{}",
    String::from_utf8_lossy(&pdf.stderr)
  );
  assert!(fs::read(dir.join("out.pdf")).unwrap().starts_with(b"%PDF-"));

  // Explicit `paint` with URL
  let paint = dir.takumi(&["paint", &url, "-o", "-"]);
  let stdout = String::from_utf8_lossy(&paint.stdout);
  assert!(
    paint.status.success(),
    "{}",
    String::from_utf8_lossy(&paint.stderr)
  );
  assert!(stdout.contains("\"Hello\""), "{stdout}");
}

#[test]
fn decodes_http_charset_from_content_type_header() {
  let server = TestServer::start(|_| {
    // "Caf\xe9" in windows-1252 -> "Café"
    let mut body = b"<p>Caf".to_vec();
    body.push(0xe9);
    body.extend_from_slice(b"</p>");
    (
      200,
      vec![("Content-Type", "text/html; charset=windows-1252".into())],
      body,
    )
  });

  let dir = TempDir::new("net-charset");
  let output = dir.takumi(&["paint", &server.url("/"), "-o", "-"]);
  let stdout = String::from_utf8_lossy(&output.stdout);
  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );
  assert!(stdout.contains("Caf\u{00e9}"), "{stdout}");
}

#[test]
fn stops_on_too_many_redirects_and_oversized_response() {
  let server = TestServer::start(|path| match path {
    "/loop" => (302, vec![("Location", "/loop".into())], vec![]),
    "/huge" => (
      200,
      vec![("Content-Type", "text/html".into())],
      // Advertise > 32 MiB via Content-Length by returning a large body?
      // Better: send a 33 MiB Content-Length header on a small write, or real 33 MiB.
      vec![b'a'; 33 * 1024 * 1024],
    ),
    _ => (404, vec![], vec![]),
  });

  let dir = TempDir::new("net-limits");

  let loop_out = dir.takumi(&[&server.url("/loop"), "-o", "loop.png"]);
  let loop_err = String::from_utf8_lossy(&loop_out.stderr);
  assert!(!loop_out.status.success());
  assert!(loop_err.contains("too many redirects"), "{loop_err}");

  let huge_out = dir.takumi(&[&server.url("/huge"), "-o", "huge.png"]);
  let huge_err = String::from_utf8_lossy(&huge_out.stderr);
  assert!(!huge_out.status.success());
  assert!(huge_err.contains("32 MiB"), "{huge_err}");
}

#[test]
fn blocks_redirect_to_another_private_address() {
  let server = TestServer::start(|path| match path {
    "/bounce" => (
      302,
      vec![(
        "Location",
        "http://169.254.169.254/latest/meta-data/".into(),
      )],
      vec![],
    ),
    _ => (404, vec![], vec![]),
  });

  let dir = TempDir::new("net-ssrf");
  let out = dir.takumi(&[&server.url("/bounce"), "-o", "out.png"]);
  let err = String::from_utf8_lossy(&out.stderr);
  assert!(!out.status.success());
  assert!(err.contains("non-public address"), "{err}");
}

#[test]
fn local_file_keeps_network_closed_and_names_allow_net() {
  let dir = TempDir::new("net-local-closed");
  fs::write(
    dir.join("page.html"),
    r#"<img src="https://example.com/a.png"><p>Hi</p>"#,
  )
  .unwrap();

  let out = dir.takumi(&["page.html", "-o", "out.png"]);
  let err = String::from_utf8_lossy(&out.stderr);
  assert!(out.status.success(), "{err}");
  assert!(err.contains("--allow-net"), "{err}");
}

#[test]
fn remote_page_never_reads_local_files() {
  let dir = TempDir::new("net-no-local");
  let secret = dir.join("secret.png");
  fs::write(&secret, RED_PNG).unwrap();
  let file_url = format!("file://{}", secret.display());

  let server = TestServer::start(move |_| {
    (
      200,
      vec![("Content-Type", "text/html".into())],
      format!(r#"<img src="{file_url}"><p>Hi</p>"#).into_bytes(),
    )
  });

  let out = dir.takumi(&[&server.url("/"), "-o", "out.png"]);
  let err = String::from_utf8_lossy(&out.stderr);
  assert!(out.status.success(), "{err}");
  assert!(
    err.contains("local file, which a page from the network cannot read"),
    "{err}"
  );
}

#[test]
fn remote_script_only_page_warns_that_javascript_is_not_run() {
  let server = TestServer::start(|req| {
    match req {
    "/spa" => (
      200,
      vec![("Content-Type", "text/html".into())],
      b"<!doctype html><html><head><title>App</title><script type=module src=/app.js></script></head><body><div id=root></div></body></html>".to_vec(),
    ),
    "/with-text" => (
      200,
      vec![("Content-Type", "text/html".into())],
      b"<!doctype html><html><head><script src=/app.js></script></head><body><p>Hello</p></body></html>".to_vec(),
    ),
    "/with-svg" => (
      200,
      vec![("Content-Type", "text/html".into())],
      b"<!doctype html><html><head><script src=/app.js></script></head><body><svg width=20 height=20><rect width=20 height=20 fill=red/></svg></body></html>".to_vec(),
    ),
    "/comment-only" => (
      200,
      vec![("Content-Type", "text/html".into())],
      b"<!doctype html><html><body><!-- <script>x()</script> --><div id=root></div></body></html>".to_vec(),
    ),
    _ => (404, vec![], vec![]),
  }
  });

  let dir = TempDir::new("net-script-only");
  let expected = "this page builds its content with JavaScript, which takumi does not run, so the picture is empty";

  let spa = dir.takumi(&[&server.url("/spa"), "-o", "spa.png"]);
  let spa_err = String::from_utf8_lossy(&spa.stderr);
  assert!(spa.status.success(), "{spa_err}");
  assert!(spa_err.contains(expected), "{spa_err}");
  assert!(spa_err.trim_end().ends_with(", 1 warning)"), "{spa_err}");

  let denied = dir.takumi(&[&server.url("/spa"), "-o", "denied.png", "--deny-warnings"]);
  assert!(!denied.status.success());

  for path in ["/with-text", "/with-svg", "/comment-only"] {
    let out = dir.takumi(&[&server.url(path), "-o", "ok.png"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{path}: {err}");
    assert!(!err.contains(expected), "{path}: {err}");
  }

  fs::write(
    dir.join("local.html"),
    "<!doctype html><html><head><script src=app.js></script></head><body><div id=root></div></body></html>",
  )
  .unwrap();
  let local = dir.takumi(&["local.html", "-o", "local.png"]);
  let local_err = String::from_utf8_lossy(&local.stderr);
  assert!(local.status.success(), "{local_err}");
  assert!(!local_err.contains(expected), "{local_err}");
}
