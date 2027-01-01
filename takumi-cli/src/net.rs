//! Blocking HTTP/HTTPS resource loader with rustls, SSRF address filtering, redirect cap,
//! compression (`gzip`, `br`), response charset extraction, and byte limits.

use std::{
  io::{self, Read},
  net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs},
  sync::{Arc, Mutex},
  time::Duration,
};

use brotli_decompressor::Decompressor;
use ureq::{
  Agent, Proxy,
  config::Config,
  http::{self, StatusCode, Uri},
  tls::{RootCerts, TlsConfig, TlsProvider},
  unversioned::{
    resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
    transport::{DefaultConnector, NextTimeout},
  },
};
use url::Url;

use crate::sandbox::{Failure, MAX_RESOURCE_BYTES, MAX_RESOURCES, MAX_TOTAL_BYTES};

/// Per-request timeout (connect, headers, and body).
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// Maximum number of HTTP redirects followed per request.
pub(crate) const MAX_REDIRECTS: usize = 5;

/// Maximum number of concurrent HTTP requests for one render.
pub(crate) const MAX_CONCURRENT_REQUESTS: usize = 16;

const USER_AGENT: &str = concat!("takumi/", env!("CARGO_PKG_VERSION"));

/// Shared byte and resource count accounting across local and network loads in one render.
#[derive(Debug, Default)]
pub(crate) struct Budget {
  state: Mutex<BudgetState>,
}

#[derive(Debug, Default)]
struct BudgetState {
  bytes: u64,
  resources: usize,
}

impl Budget {
  /// Maximum bytes one resource may still take without exceeding either per-resource or total
  /// limits, or `Err(Failure::OverBudget)` when the budget is already exhausted.
  pub(crate) fn remaining_for_one(&self) -> Result<u64, Failure> {
    let state = self
      .state
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner);
    if state.resources >= MAX_RESOURCES || state.bytes >= MAX_TOTAL_BYTES {
      return Err(Failure::OverBudget);
    }
    Ok(MAX_RESOURCE_BYTES.min(MAX_TOTAL_BYTES - state.bytes))
  }

  /// Records one resource of `size` bytes, failing with `Failure::OverBudget` if any limit would
  /// be exceeded.
  pub(crate) fn record(&self, size: u64) -> Result<(), Failure> {
    let mut state = self
      .state
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner);
    if size > MAX_RESOURCE_BYTES
      || state.bytes.saturating_add(size) > MAX_TOTAL_BYTES
      || state.resources >= MAX_RESOURCES
    {
      return Err(Failure::OverBudget);
    }
    state.bytes += size;
    state.resources += 1;
    Ok(())
  }
}

/// Which network addresses the sandbox may reach.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NetPolicy {
  /// Network access is disabled (default for local files and stdin).
  Closed,
  /// Only public IP addresses are reachable (loopback, private, link-local, etc. are blocked).
  PublicOnly,
  /// Public IP addresses plus the specific non-public host the user passed on the command line.
  PublicAndHost(String),
}

impl NetPolicy {
  /// Picks the network policy for a URL input passed on the command line.
  ///
  /// When the input host itself resolves to a loopback or private address, that own host is
  /// allowed while other non-public addresses remain blocked. Link-local and cloud metadata
  /// addresses are never allowed, even as the input URL.
  pub(crate) fn for_input_url(url: &Url) -> Self {
    let Some(host) = normalized_host(url) else {
      return Self::PublicOnly;
    };

    if let Ok(ip) = host.parse::<IpAddr>() {
      return if is_public_ip(ip) || is_always_blocked_ip(ip) {
        Self::PublicOnly
      } else {
        Self::PublicAndHost(host)
      };
    }

    let port = url.port_or_known_default().unwrap_or(80);
    if let Ok(addrs) = (host.as_str(), port).to_socket_addrs() {
      let mut has_local = false;
      for addr in addrs {
        if is_always_blocked_ip(addr.ip()) {
          return Self::PublicOnly;
        }
        if !is_public_ip(addr.ip()) {
          has_local = true;
        }
      }
      if has_local {
        return Self::PublicAndHost(host);
      }
    }

    Self::PublicOnly
  }

  pub(crate) fn is_open(&self) -> bool {
    !matches!(self, Self::Closed)
  }

  fn allows_local_host(&self, host: &str) -> bool {
    match self {
      Self::PublicAndHost(allowed) => strip_brackets(host).eq_ignore_ascii_case(allowed),
      Self::Closed | Self::PublicOnly => false,
    }
  }
}

/// A fetched resource, its optional `Content-Type` charset label, and its final URL after
/// redirects.
#[derive(Debug)]
pub(crate) struct NetResponse {
  pub(crate) bytes: Vec<u8>,
  pub(crate) charset: Option<String>,
  pub(crate) final_url: Url,
}

/// Blocking HTTP/HTTPS client configured with rustls and [`NetPolicy`].
#[derive(Clone, Debug)]
pub(crate) struct NetClient {
  policy: NetPolicy,
  agent: Option<Agent>,
  timeout: Duration,
}

impl NetClient {
  pub(crate) fn new(policy: NetPolicy) -> Self {
    Self::with_timeout(policy, REQUEST_TIMEOUT)
  }

  pub(crate) fn with_timeout(policy: NetPolicy, timeout: Duration) -> Self {
    let proxy = Proxy::try_from_env();
    Self::with_proxy(policy, timeout, proxy)
  }

  fn with_proxy(policy: NetPolicy, timeout: Duration, proxy: Option<Proxy>) -> Self {
    let agent = policy
      .is_open()
      .then(|| build_agent(policy.clone(), timeout, proxy));
    Self {
      policy,
      agent,
      timeout,
    }
  }

  /// Checks whether `url` is permitted by the network policy without performing a request.
  ///
  /// Called before the initial request and before every redirect, with or without a proxy.
  pub(crate) fn check(&self, url: &Url) -> Result<(), Failure> {
    if !self.policy.is_open() {
      return Err(Failure::Network);
    }
    validate_http_url(url)?;
    if let Some(host) = normalized_host(url) {
      if let Ok(ip) = host.parse::<IpAddr>() {
        if is_always_blocked_ip(ip) || (!is_public_ip(ip) && !self.policy.allows_local_host(&host))
        {
          return Err(Failure::BlockedAddress(ip.to_string()));
        }
      } else if is_localhost_name(&host) && !self.policy.allows_local_host(&host) {
        return Err(Failure::BlockedAddress(host));
      }
    }
    Ok(())
  }

  /// Fetches `url`, following up to [`MAX_REDIRECTS`] hops and enforcing `budget`.
  pub(crate) fn fetch(&self, url: &Url, budget: &Budget) -> Result<NetResponse, Failure> {
    if !self.policy.is_open() {
      return Err(Failure::Network);
    }
    let Some(agent) = &self.agent else {
      return Err(Failure::Network);
    };

    let mut current = url.clone();

    for hop in 0..=MAX_REDIRECTS {
      self.check(&current)?;

      let response = agent
        .get(current.as_str())
        .header("User-Agent", USER_AGENT)
        .header("Accept", "*/*")
        .header("Accept-Encoding", "gzip, br")
        .call()
        .map_err(|error| map_ureq_error(error, self.timeout))?;

      let status = response.status();
      if is_redirect(status)
        && let Some(location) = response
          .headers()
          .get(http::header::LOCATION)
          .and_then(|value| value.to_str().ok())
      {
        if hop == MAX_REDIRECTS {
          return Err(Failure::Http(format!(
            "too many redirects (limit is {MAX_REDIRECTS})"
          )));
        }
        let next = current
          .join(location)
          .map_err(|error| Failure::Http(format!("invalid redirect URL: {error}")))?;
        self.check(&next)?;
        current = next;
        continue;
      }

      if !status.is_success() {
        let reason = status.canonical_reason().unwrap_or("");
        let detail = if reason.is_empty() {
          format!("HTTP {}", status.as_u16())
        } else {
          format!("HTTP {} {reason}", status.as_u16())
        };
        return Err(Failure::Http(detail));
      }

      let max_bytes = budget.remaining_for_one()?;

      if let Some(declared) = response
        .headers()
        .get(http::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        && declared > max_bytes
      {
        return Err(Failure::OverBudget);
      }

      let charset = response
        .headers()
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(parse_content_type_charset);

      let is_brotli = response
        .headers()
        .get(http::header::CONTENT_ENCODING)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|enc| enc.trim().eq_ignore_ascii_case("br"));

      let reader = response.into_body().into_reader();
      let mut bytes = Vec::new();
      let read_result = if is_brotli {
        let decoder = Decompressor::new(reader, 4096);
        decoder.take(max_bytes + 1).read_to_end(&mut bytes)
      } else {
        reader.take(max_bytes + 1).read_to_end(&mut bytes)
      };

      read_result.map_err(|error| map_read_error(error, self.timeout))?;

      if bytes.len() as u64 > max_bytes {
        return Err(Failure::OverBudget);
      }

      budget.record(bytes.len() as u64)?;

      return Ok(NetResponse {
        bytes,
        charset,
        final_url: current,
      });
    }

    Err(Failure::Http(format!(
      "too many redirects (limit is {MAX_REDIRECTS})"
    )))
  }
}

fn build_agent(policy: NetPolicy, timeout: Duration, proxy: Option<Proxy>) -> Agent {
  let tls = TlsConfig::builder()
    .provider(TlsProvider::Rustls)
    .root_certs(RootCerts::WebPki)
    .unversioned_rustls_crypto_provider({
      #[expect(
        deprecated,
        reason = "ring avoids aws-lc-sys and cmake build requirements"
      )]
      let provider = rustls::crypto::ring::default_provider();
      Arc::new(provider)
    })
    .build();
  let config = Config::builder()
    .tls_config(tls)
    .proxy(proxy)
    .timeout_global(Some(timeout))
    .max_redirects(0)
    .http_status_as_error(false)
    .build();

  Agent::with_parts(
    config,
    DefaultConnector::default(),
    SafeResolver {
      inner: DefaultResolver::default(),
      policy,
    },
  )
}

/// DNS resolver wrapper that rejects any resolved loopback, private, or link-local IP unless
/// [`NetPolicy`] explicitly permits that host, while trusting the configured proxy's own address.
#[derive(Debug)]
struct SafeResolver {
  inner: DefaultResolver,
  policy: NetPolicy,
}

const BLOCKED_PREFIX: &str = "blocked non-public address: ";

impl Resolver for SafeResolver {
  fn resolve(
    &self,
    uri: &Uri,
    config: &Config,
    timeout: NextTimeout,
  ) -> Result<ResolvedSocketAddrs, ureq::Error> {
    let addrs = self.inner.resolve(uri, config, timeout)?;

    if let Some(proxy) = config.proxy()
      && is_proxy_uri(uri, proxy)
    {
      return Ok(addrs);
    }

    let host = uri.host().unwrap_or_default();
    let host_allowed = self.policy.allows_local_host(host);

    for addr in &addrs {
      let ip = addr.ip();
      if is_always_blocked_ip(ip) || (!is_public_ip(ip) && !host_allowed) {
        return Err(ureq::Error::Io(io::Error::new(
          io::ErrorKind::PermissionDenied,
          format!("{BLOCKED_PREFIX}{ip}"),
        )));
      }
    }

    Ok(addrs)
  }
}

fn is_proxy_uri(uri: &Uri, proxy: &Proxy) -> bool {
  let Some(proxy_host) = proxy.uri().host() else {
    return false;
  };
  let Some(uri_host) = uri.host() else {
    return false;
  };
  strip_brackets(uri_host).eq_ignore_ascii_case(strip_brackets(proxy_host))
    && uri.port_u16() == proxy.uri().port_u16()
}

fn is_localhost_name(host: &str) -> bool {
  host.eq_ignore_ascii_case("localhost") || host.ends_with(".localhost")
}

fn validate_http_url(url: &Url) -> Result<(), Failure> {
  if !matches!(url.scheme(), "http" | "https") {
    return Err(Failure::UnsupportedScheme);
  }
  if !url.username().is_empty() || url.password().is_some() {
    return Err(Failure::Http(
      "URLs with embedded credentials are not allowed".into(),
    ));
  }
  if url.host_str().is_none() {
    return Err(Failure::Http("URL has no host".into()));
  }
  Ok(())
}

fn is_redirect(status: StatusCode) -> bool {
  matches!(
    status,
    StatusCode::MOVED_PERMANENTLY
      | StatusCode::FOUND
      | StatusCode::SEE_OTHER
      | StatusCode::TEMPORARY_REDIRECT
      | StatusCode::PERMANENT_REDIRECT
  )
}

fn map_ureq_error(error: ureq::Error, timeout: Duration) -> Failure {
  match error {
    ureq::Error::Timeout(_) => Failure::Http(format!("timed out after {}s", timeout.as_secs())),
    ureq::Error::Io(io_err) => map_read_error(io_err, timeout),
    ureq::Error::HostNotFound => Failure::Http("host not found".into()),
    ureq::Error::Tls(tls) => Failure::Http(format!("TLS error: {tls}")),
    other => Failure::Http(other.to_string()),
  }
}

fn map_read_error(error: io::Error, timeout: Duration) -> Failure {
  if error.kind() == io::ErrorKind::PermissionDenied {
    let text = error.to_string();
    if let Some(ip) = text.strip_prefix(BLOCKED_PREFIX) {
      return Failure::BlockedAddress(ip.to_owned());
    }
  }
  if matches!(
    error.kind(),
    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
  ) {
    return Failure::Http(format!("timed out after {}s", timeout.as_secs()));
  }
  Failure::Http(error.to_string())
}

fn normalized_host(url: &Url) -> Option<String> {
  let host = url.host_str()?;
  Some(strip_brackets(host).to_ascii_lowercase())
}

fn strip_brackets(host: &str) -> &str {
  host
    .strip_prefix('[')
    .and_then(|rest| rest.strip_suffix(']'))
    .unwrap_or(host)
}

/// Extracts the `charset` parameter from a `Content-Type` header value, if present.
pub(crate) fn parse_content_type_charset(header: &str) -> Option<String> {
  for param in header.split(';').skip(1) {
    let Some((key, value)) = param.split_once('=') else {
      continue;
    };
    if key.trim().eq_ignore_ascii_case("charset") {
      let cleaned = value.trim().trim_matches('"').trim_matches('\'').trim();
      if !cleaned.is_empty() {
        return Some(cleaned.to_owned());
      }
    }
  }
  None
}

/// Extracts an IPv4 address carried inside an IPv6 transition address:
/// `::ffff:a.b.c.d`, `::a.b.c.d`, `64:ff9b::/96`, `64:ff9b:1::/48`, and `2002::/16`.
fn embedded_ipv4(v6: Ipv6Addr) -> Option<Ipv4Addr> {
  if let Some(v4) = v6.to_ipv4_mapped() {
    return Some(v4);
  }
  let seg = v6.segments();
  let tail_v4 = || {
    Ipv4Addr::new(
      (seg[6] >> 8) as u8,
      seg[6] as u8,
      (seg[7] >> 8) as u8,
      seg[7] as u8,
    )
  };
  if seg[0..6] == [0; 6] && !v6.is_unspecified() && !v6.is_loopback() {
    return Some(tail_v4());
  }
  if seg[0..6] == [0x0064, 0xff9b, 0, 0, 0, 0] || seg[0..3] == [0x0064, 0xff9b, 0x0001] {
    return Some(tail_v4());
  }
  if seg[0] == 0x2002 {
    return Some(Ipv4Addr::new(
      (seg[1] >> 8) as u8,
      seg[1] as u8,
      (seg[2] >> 8) as u8,
      seg[2] as u8,
    ));
  }
  None
}

/// Whether `ip` is link-local (`169.254.0.0/16`, `fe80::/10`) or the cloud metadata address
/// `fd00:ec2::254` (including via an IPv6-embedded IPv4 address). Never allowed, even as input.
pub(crate) fn is_always_blocked_ip(ip: IpAddr) -> bool {
  const EC2_METADATA_V6: Ipv6Addr = Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254);

  match ip {
    IpAddr::V4(v4) => v4.is_link_local(),
    IpAddr::V6(v6) => {
      if let Some(v4) = embedded_ipv4(v6) {
        return v4.is_link_local();
      }
      let seg = v6.segments();
      (seg[0] & 0xffc0) == 0xfe80 || v6 == EC2_METADATA_V6
    }
  }
}

/// Whether `ip` is a globally routable public address (not loopback, private, link-local,
/// unspecified, multicast, CGNAT, or reserved).
pub(crate) fn is_public_ip(ip: IpAddr) -> bool {
  match ip {
    IpAddr::V4(v4) => {
      let [a, b, c, _] = v4.octets();
      !(v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_broadcast()
        || v4.is_multicast()
        // 0.0.0.0/8 ("this network")
        || a == 0
        // 100.64.0.0/10 (shared / CGNAT, RFC 6598)
        || (a == 100 && (b & 0xc0) == 64)
        // 192.0.0.0/24 (IETF protocol assignments) and 192.0.2.0/24 (TEST-NET-1)
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        // 198.18.0.0/15 (benchmarking)
        || (a == 198 && (b == 18 || b == 19))
        // 198.51.100.0/24 (TEST-NET-2)
        || (a == 198 && b == 51 && c == 100)
        // 203.0.113.0/24 (TEST-NET-3)
        || (a == 203 && b == 0 && c == 113)
        // 240.0.0.0/4 (reserved)
        || a >= 240)
    }
    IpAddr::V6(v6) => {
      if let Some(v4) = embedded_ipv4(v6) {
        return is_public_ip(IpAddr::V4(v4));
      }
      let seg = v6.segments();
      !(v6.is_loopback()
        || v6.is_unspecified()
        || v6.is_multicast()
        // fc00::/7 (unique local)
        || (seg[0] & 0xfe00) == 0xfc00
        // fe80::/10 (link-local)
        || (seg[0] & 0xffc0) == 0xfe80
        // 2001:db8::/32 (documentation)
        || (seg[0] == 0x2001 && seg[1] == 0x0db8))
    }
  }
}

#[cfg(test)]
mod tests {
  use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
  };

  use super::*;

  #[test]
  fn classifies_public_and_non_public_addresses() {
    assert!(is_public_ip(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))));
    assert!(is_public_ip(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))));
    assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::LOCALHOST)));
    assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))));
    assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(172, 16, 0, 1))));
    assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1))));
    assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254))));
    assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1))));
    assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::UNSPECIFIED)));

    assert!(!is_public_ip(IpAddr::V6(Ipv6Addr::LOCALHOST)));
    assert!(!is_public_ip(IpAddr::V6(Ipv6Addr::UNSPECIFIED)));
    assert!(!is_public_ip(IpAddr::V6("fe80::1".parse().unwrap())));
    assert!(!is_public_ip(IpAddr::V6("fc00::1".parse().unwrap())));
    assert!(!is_public_ip(IpAddr::V6(
      "::ffff:127.0.0.1".parse().unwrap()
    )));
    assert!(!is_public_ip(IpAddr::V6(
      "::ffff:169.254.169.254".parse().unwrap()
    )));
    assert!(is_public_ip(IpAddr::V6(
      "2606:2800:220:1:248:1893:25c8:1946".parse().unwrap()
    )));

    // IPv6 carrying IPv4: ::a.b.c.d, 64:ff9b::/96, 64:ff9b:1::/48, 2002::/16.
    for private in [
      "::127.0.0.1",
      "::10.0.0.1",
      "64:ff9b::127.0.0.1",
      "64:ff9b::169.254.169.254",
      "64:ff9b:1::10.0.0.1",
      "2002:7f00:0001::1",
      "2002:a9fe:a9fe::1",
    ] {
      let ip: IpAddr = private.parse().unwrap();
      assert!(!is_public_ip(ip), "{private} should be non-public");
    }
    for public in [
      "::93.184.216.34",
      "64:ff9b::93.184.216.34",
      "64:ff9b:1::1.1.1.1",
      "2002:5db8:d822::1",
    ] {
      let ip: IpAddr = public.parse().unwrap();
      assert!(is_public_ip(ip), "{public} should be public");
    }
  }

  #[test]
  fn link_local_and_metadata_are_never_allowed_even_as_input() {
    for raw in [
      "http://169.254.169.254/latest/meta-data/",
      "http://[fe80::1]/",
      "http://[fd00:ec2::254]/latest/meta-data/",
      "http://[64:ff9b::169.254.169.254]/",
      "http://[2002:a9fe:a9fe::1]/",
    ] {
      let url = Url::parse(raw).unwrap();
      let policy = NetPolicy::for_input_url(&url);
      assert_eq!(policy, NetPolicy::PublicOnly, "{raw}");
      let client = NetClient::with_proxy(policy, REQUEST_TIMEOUT, None);
      assert!(
        matches!(client.check(&url), Err(Failure::BlockedAddress(_))),
        "{raw}"
      );
    }
  }

  #[test]
  fn loopback_proxy_allows_public_name_and_blocks_private_literal_and_redirect() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let server_hits = Arc::clone(&hits);

    let server = thread::spawn(move || {
      // Serve up to 2 requests: /ok and /redir.
      for _ in 0..2 {
        let Ok((mut stream, _)) = listener.accept() else {
          break;
        };
        server_hits.fetch_add(1, Ordering::SeqCst);
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut req_line = String::new();
        let _ = reader.read_line(&mut req_line);
        loop {
          let mut line = String::new();
          if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
          }
        }
        if req_line.contains("/redir") {
          let _ = stream.write_all(
            b"HTTP/1.1 302 Found\r\nLocation: http://10.0.0.1/secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
          );
        } else {
          let body = b"ok via proxy";
          let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
          );
          let _ = stream.write_all(body);
        }
      }
    });

    let proxy = Proxy::new(&format!("http://{proxy_addr}")).unwrap();
    let client = NetClient::with_proxy(NetPolicy::PublicOnly, REQUEST_TIMEOUT, Some(proxy));
    let budget = Budget::default();

    // 1. Public name passes through the loopback proxy.
    let ok = client
      .fetch(&Url::parse("http://example.test/ok").unwrap(), &budget)
      .unwrap();
    assert_eq!(ok.bytes, b"ok via proxy");
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // 2. Private IP literal is refused before hitting the proxy.
    let err = client.fetch(&Url::parse("http://10.0.0.1/secret").unwrap(), &budget);
    assert!(matches!(err, Err(Failure::BlockedAddress(_))), "{err:?}");
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // 3. Redirect to a private IP literal is refused before following the redirect.
    let redir = client.fetch(&Url::parse("http://example.test/redir").unwrap(), &budget);
    assert!(
      matches!(redir, Err(Failure::BlockedAddress(_))),
      "{redir:?}"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 2);

    let _ = server.join();
  }

  #[test]
  fn parses_content_type_charset() {
    assert_eq!(
      parse_content_type_charset("text/html; charset=windows-1252").as_deref(),
      Some("windows-1252")
    );
    assert_eq!(
      parse_content_type_charset("text/css; CHARSET=\"UTF-8\"").as_deref(),
      Some("UTF-8")
    );
    assert_eq!(parse_content_type_charset("text/html"), None);
  }

  #[test]
  fn public_only_policy_blocks_loopback_server() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let client = NetClient::with_proxy(NetPolicy::PublicOnly, REQUEST_TIMEOUT, None);
    let budget = Budget::default();
    let url = Url::parse(&format!("http://{addr}/")).unwrap();

    assert!(matches!(
      client.fetch(&url, &budget),
      Err(Failure::BlockedAddress(_))
    ));
  }

  #[test]
  fn times_out_on_slow_server() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
      if let Ok((mut stream, _)) = listener.accept() {
        thread::sleep(Duration::from_millis(600));
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi");
      }
    });

    let url = Url::parse(&format!("http://{addr}/slow")).unwrap();
    let client = NetClient::with_proxy(
      NetPolicy::PublicAndHost("127.0.0.1".into()),
      Duration::from_millis(150),
      None,
    );
    let budget = Budget::default();
    let result = client.fetch(&url, &budget);

    assert!(
      matches!(&result, Err(Failure::Http(msg)) if msg.contains("timed out")),
      "{result:?}"
    );
    let _ = server.join();
  }
}
