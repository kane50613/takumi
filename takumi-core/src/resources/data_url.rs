//! `data:` URLs, per the [Fetch standard](https://fetch.spec.whatwg.org/#data-urls).

use std::borrow::Cow;

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
/// No six bits: what a byte outside the alphabet stands for.
const NONE: u8 = 0xFF;
/// The six bits each byte of base64 text stands for.
const SIX_BITS: [u8; 256] = {
  let mut table = [NONE; 256];
  let mut index = 0;

  while index < ALPHABET.len() {
    table[ALPHABET[index] as usize] = index as u8;
    index += 1;
  }
  table
};

/// What a `data:` URL holds.
pub struct DataUrl {
  /// The `type/subtype` of its media type, in lowercase.
  pub mime: String,
  /// The decoded body.
  pub bytes: Vec<u8>,
}

/// Why a `data:` URL did not decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataUrlError {
  /// It has another scheme, or no comma before its body.
  Malformed,
  /// Its body is not base64, though its header says so.
  Undecodable,
}

impl DataUrl {
  /// Decodes `url`. A raw `#` is part of the body, as in the markup people paste into one, although
  /// it would start a fragment.
  pub fn decode(url: &str) -> Result<Self, DataUrlError> {
    let (header, body) = url
      .trim_matches(|character| character <= ' ')
      .split_once(',')
      .ok_or(DataUrlError::Malformed)?;
    let header = header.replace(['\t', '\n', '\r'], "");
    let header = header
      .split_at_checked("data:".len())
      .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("data:"))
      .map(|(_, rest)| rest)
      .ok_or(DataUrlError::Malformed)?;
    let (mime, encoding) = header
      .rsplit_once(';')
      .filter(|(_, last)| last.trim().eq_ignore_ascii_case("base64"))
      .map_or((header, None), |(mime, last)| (mime, Some(last)));
    let body = percent_decode(body.as_bytes());

    Ok(Self {
      mime: essence(mime),
      bytes: match encoding {
        Some(_) => decode_base64(&body).ok_or(DataUrlError::Undecodable)?,
        None => body.into_owned(),
      },
    })
  }

  /// Encodes `bytes` as a base64 `data:` URL.
  pub fn encode(mime: &str, bytes: &[u8]) -> String {
    let mut out =
      String::with_capacity("data:;base64,".len() + mime.len() + bytes.len().div_ceil(3) * 4);

    out.push_str("data:");
    out.push_str(mime);
    out.push_str(";base64,");
    for chunk in bytes.chunks(3) {
      let n = u32::from_be_bytes([
        0,
        chunk[0],
        *chunk.get(1).unwrap_or(&0),
        *chunk.get(2).unwrap_or(&0),
      ]);

      for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
        out.push(if index > chunk.len() {
          '='
        } else {
          char::from(ALPHABET[(n >> shift) as usize & 63])
        });
      }
    }
    out
  }
}

/// The `type/subtype` of a media type, `text/plain` when it names none.
fn essence(mime: &str) -> String {
  let is_token = |text: &str| {
    !text.is_empty()
      && text
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
  };
  let essence = mime.split(';').next().unwrap_or_default().trim();

  match essence.split_once('/') {
    Some((kind, subtype)) if is_token(kind) && is_token(subtype) => essence.to_ascii_lowercase(),
    _ => "text/plain".to_owned(),
  }
}

/// The bytes of `text` with its escapes decoded, and without the tabs and newlines a URL drops.
fn percent_decode(text: &[u8]) -> Cow<'_, [u8]> {
  let dropped = |byte: u8| matches!(byte, b'\t' | b'\n' | b'\r');
  let next = |text: &[u8]| text.iter().position(|&byte| byte == b'%' || dropped(byte));
  let escaped = |after: &[u8]| {
    let mut digits = after
      .iter()
      .enumerate()
      .filter(|&(_, &byte)| !dropped(byte))
      .map(|(index, &byte)| Some((index, char::from(byte).to_digit(16)?)));
    let (_, high) = digits.next()??;
    let (last, low) = digits.next()??;

    Some(((high << 4 | low) as u8, last + 1))
  };
  let Some(mut at) = next(text) else {
    return Cow::Borrowed(text);
  };
  let mut out = Vec::with_capacity(text.len());
  let mut rest = text;

  loop {
    out.extend_from_slice(&rest[..at]);
    rest = match rest[at..] {
      [b'%', ref after @ ..] => {
        let (byte, read) = escaped(after).unwrap_or((b'%', 0));

        out.push(byte);
        &after[read..]
      }
      [_, ref after @ ..] => after,
      [] => break,
    };
    at = next(rest).unwrap_or(rest.len());
  }
  Cow::Owned(out)
}

/// [Forgiving-base64 decode](https://infra.spec.whatwg.org/#forgiving-base64-decode).
fn decode_base64(text: &[u8]) -> Option<Vec<u8>> {
  let groups = text.as_chunks::<4>().0;
  let mut out = vec![0; groups.len() * 3];
  let mut read = 0;

  for (group, bytes) in groups.iter().zip(out.as_chunks_mut::<3>().0) {
    let [a, b, c, d] = group.map(|byte| SIX_BITS[usize::from(byte)]);

    if (a | b | c | d) == NONE {
      break;
    }
    *bytes = [a << 2 | b >> 4, b << 4 | c >> 2, c << 6 | d];
    read += 1;
  }
  out.truncate(read * 3);

  let (mut bits, mut count, mut padding) = (0, 0, 0);

  for &byte in &text[read * 4..] {
    match SIX_BITS[usize::from(byte)] {
      NONE if byte.is_ascii_whitespace() => {}
      NONE if byte == b'=' => padding += 1,
      NONE => return None,
      _ if padding > 0 => return None,
      value => {
        bits = bits << 6 | u32::from(value);
        count += 1;
        if count == 4 {
          out.extend_from_slice(&bits.to_be_bytes()[1..]);
          (bits, count) = (0, 0);
        }
      }
    }
  }
  match (count, padding) {
    (0, 0) => {}
    (2, 0 | 2) => out.push((bits >> 4) as u8),
    (3, 0 | 1) => out.extend_from_slice(&[(bits >> 10) as u8, (bits >> 2) as u8]),
    _ => return None,
  }
  Some(out)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn base64_round_trips_with_and_without_padding() {
    for (bytes, text) in [
      ("", ""),
      ("f", "Zg=="),
      ("fo", "Zm8="),
      ("foo", "Zm9v"),
      ("foob", "Zm9vYg=="),
      ("fooba", "Zm9vYmE="),
      ("foobar", "Zm9vYmFy"),
    ] {
      assert_eq!(
        DataUrl::encode("x", bytes.as_bytes()),
        format!("data:x;base64,{text}")
      );
      assert_eq!(decode_base64(text.as_bytes()).unwrap(), bytes.as_bytes());
      assert_eq!(
        decode_base64(text.trim_end_matches('=').as_bytes()).unwrap(),
        bytes.as_bytes()
      );
    }
    assert_eq!(decode_base64(b"Zm9v\n Ym Fy").unwrap(), b"foobar");
    for broken in ["Z", "Zg=", "Zg===", "Zm9v=", "Zg==Zg==", "Zm9*", "Zm9vZ"] {
      assert_eq!(decode_base64(broken.as_bytes()), None, "{broken}");
    }
  }

  #[test]
  fn a_url_decodes_by_its_header() {
    let decode = |url: &str| DataUrl::decode(url).map(|url| (url.mime, url.bytes));
    let plain = |bytes: &[u8]| Ok(("text/plain".to_owned(), bytes.to_vec()));

    assert_eq!(decode("data:,a%20b%2"), plain(b"a b%2"));
    assert_eq!(
      decode(" DATA:;charset=utf-8 ; Base64,Z%67=\n= "),
      plain(b"f")
    );
    assert_eq!(decode("data:base64,Zg=="), plain(b"Zg=="));
    assert_eq!(
      decode("da\nta:image/\tpng;ba\r\nse64,A\tA%\n3\t1A"),
      Ok(("image/png".to_owned(), vec![0, 13, 64])),
      "a tab or newline anywhere"
    );
    assert_eq!(
      decode("data:image/png/x,a"),
      plain(b"a"),
      "a media type that is none"
    );
    assert_eq!(
      decode("data:Image/SVG+xml;utf8,<a href='#b'/>"),
      Ok(("image/svg+xml".to_owned(), b"<a href='#b'/>".to_vec()))
    );
    assert_eq!(
      decode("data:image/png;base64"),
      Err(DataUrlError::Malformed)
    );
    assert_eq!(decode("http://a/,"), Err(DataUrlError::Malformed));
    assert_eq!(decode("data:x;base64,A"), Err(DataUrlError::Undecodable));
  }
}
