//! Parsing of the `YYYY-MM-DD[THH:MM:SS[.sss][Z|±HH:MM]]` dates callers write.

use std::str::FromStr;

use crate::options::PdfDate;

fn parse_field<T: FromStr>(part: Option<&str>, width: usize) -> Option<T> {
  let part = part?;

  if part.len() != width || !part.bytes().all(|byte| byte.is_ascii_digit()) {
    return None;
  }
  part.parse().ok()
}

/// The time of day before its zone, and that zone's offset from UTC in minutes.
fn split_offset(time: &str) -> Option<(&str, i16)> {
  if let Some(time) = time.strip_suffix('Z') {
    return Some((time, 0));
  }
  let Some(at) = time.find(['+', '-']) else {
    return Some((time, 0));
  };
  let (time, offset) = time.split_at(at);
  let (hour, minute) = offset[1..].split_once(':')?;
  let hour: i16 = parse_field(Some(hour), 2)?;
  let minute: i16 = parse_field(Some(minute), 2)?;

  if hour > 23 || minute > 59 {
    return None;
  }
  if offset.starts_with('+') {
    return Some((time, hour * 60 + minute));
  }
  // A PDF date signs the offset on its hour, so `-00:30` has no spelling.
  if hour == 0 && minute != 0 {
    return None;
  }
  Some((time, -(hour * 60 + minute)))
}

/// The seconds, dropping a decimal fraction, which a PDF date cannot hold.
fn parse_seconds(part: Option<&str>) -> Option<u8> {
  let part = part?;
  let whole = match part.split_once('.') {
    Some((whole, fraction))
      if !fraction.is_empty() && fraction.bytes().all(|byte| byte.is_ascii_digit()) =>
    {
      whole
    }
    Some(_) => return None,
    None => part,
  };

  parse_field(Some(whole), 2)
}

impl PdfDate {
  /// Reads `YYYY-MM-DD[THH:MM:SS[.sss][Z|±HH:MM]]`, or `None` for another form or a date
  /// that does not exist. A time without a zone is UTC.
  pub fn parse(value: &str) -> Option<Self> {
    let (date, time) = match value.split_once('T') {
      Some((date, time)) => (date, Some(split_offset(time)?)),
      None => (value, None),
    };
    let mut parts = date.splitn(3, '-');
    let year: u16 = parse_field(parts.next(), 4)?;
    let month: u8 = parse_field(parts.next(), 2)?;
    let day: u8 = parse_field(parts.next(), 2)?;
    let (hour, minute, second, utc_offset_minutes) = match time {
      Some((time, offset)) => {
        let mut parts = time.splitn(3, ':');
        (
          parse_field(parts.next(), 2)?,
          parse_field(parts.next(), 2)?,
          parse_seconds(parts.next())?,
          offset,
        )
      }
      None => (0u8, 0u8, 0u8, 0),
    };
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days_in_month = match month {
      1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
      4 | 6 | 9 | 11 => 30,
      2 if leap => 29,
      2 => 28,
      _ => return None,
    };

    if day < 1 || day > days_in_month || hour > 23 || minute > 59 || second > 59 {
      return None;
    }
    Some(Self {
      year,
      month,
      day,
      hour,
      minute,
      second,
      utc_offset_minutes,
    })
  }
}

#[cfg(test)]
mod tests {
  use crate::options::PdfDate;

  #[test]
  fn parse_date_accepts_documented_formats() {
    assert!(PdfDate::parse("2026-08-06").is_some());
    assert!(PdfDate::parse("2026-08-06T01:02:03").is_some());
    assert!(PdfDate::parse("2026-08-06T01:02:03Z").is_some());
    assert!(PdfDate::parse("2028-02-29").is_some());
  }

  #[test]
  fn parse_date_rejects_invalid_input() {
    assert!(PdfDate::parse("2026-08-06T01:02:03ZZ").is_none());
    assert!(PdfDate::parse("2026-02-30").is_none());
    assert!(PdfDate::parse("2026-13-01").is_none());
    assert!(PdfDate::parse("26-08-06").is_none());
  }

  #[test]
  fn parse_date_accepts_to_iso_string_and_utc_offsets() {
    for value in [
      "2026-12-26T10:00:00.000Z",
      "2026-12-26T10:00:00+08:00",
      "2026-12-26T10:00:00.5-03:30",
    ] {
      assert!(PdfDate::parse(value).is_some(), "{value}");
    }

    let offset = |value| PdfDate::parse(value).map(|date| date.utc_offset_minutes);

    assert_eq!(offset("2026-12-26T10:00:00+05:45"), Some(345));
    assert_eq!(offset("2026-12-26T10:00:00-03:30"), Some(-210));
    assert_eq!(offset("2026-12-26T10:00:00+00:30"), Some(30));

    for value in [
      "2026-12-26T10:00:00.Z",
      "2026-12-26T10:00:00+24:00",
      "2026-12-26T10:00:00+0800",
      "2026-12-26T10:00:00+08:00Z",
      "2026-12-26T10:00:00-00:30",
      "2026-12-26+08:00",
    ] {
      assert!(PdfDate::parse(value).is_none(), "{value}");
    }
  }
}
