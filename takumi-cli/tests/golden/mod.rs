//! What the tests that write a golden PDF share.

/// Writes each digit of the `takumi-pdf` version in the producer, and every character of the
/// document and instance IDs, which can be hashed from it, as `0`, so a release does not change the goldens. The length
/// stays, and with it every byte offset the PDF records.
pub fn zero_producer_version(pdf: &mut [u8]) {
  const PRODUCER: &[u8] = b"takumi-pdf ";
  const IDS: &[u8] = b"/ID[";

  for index in occurrences(pdf, PRODUCER) {
    for byte in pdf[index + PRODUCER.len()..]
      .iter_mut()
      .take_while(|byte| byte.is_ascii_digit() || **byte == b'.')
    {
      if byte.is_ascii_digit() {
        *byte = b'0';
      }
    }
  }

  let Some(start) = occurrences(pdf, IDS).first().map(|index| index + IDS.len()) else {
    return;
  };
  let length = pdf[start..]
    .iter()
    .position(|byte| *byte == b']')
    .expect("closes the IDs");
  let ids: Vec<Vec<u8>> = pdf[start..start + length]
    .split(|byte| matches!(byte, b'(' | b')'))
    .filter(|id| !id.trim_ascii().is_empty())
    .map(<[u8]>::to_vec)
    .collect();

  for id in ids {
    for index in occurrences(pdf, &id) {
      pdf[index..index + id.len()].fill(b'0');
    }
  }
}

fn occurrences(haystack: &[u8], needle: &[u8]) -> Vec<usize> {
  haystack
    .windows(needle.len())
    .enumerate()
    .filter_map(|(index, window)| (window == needle).then_some(index))
    .collect()
}
