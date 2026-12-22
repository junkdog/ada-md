//! Bytes written as hex digits.

/// The bytes `text` writes, two digits each, whitespace, `:`, `,` and `0x` between them: `30 82`, `30:82`,
/// `0x30, 0x82`. `None` for anything else.
pub fn decode(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 2);
    let mut at = 0;
    while let Some(&b) = text.get(at) {
        if b.is_ascii_whitespace() || matches!(b, b':' | b',') {
            at += 1;
            continue;
        }
        if b == b'0' && matches!(text.get(at + 1), Some(b'x' | b'X')) {
            at += 2;
        }
        let digit = |i: usize| char::from(*text.get(i)?).to_digit(16);
        out.push((digit(at)? << 4 | digit(at + 1)?) as u8);
        at += 2;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn decodes_the_ways_bytes_are_written() {
        for text in [
            "3082ff",
            "30 82 FF\n",
            "\x0c30 82 ff\x0c\n",
            "30:82:ff",
            "0x30, 0x82, 0xff",
            "0x3082ff",
        ] {
            assert_eq!(
                decode(text.as_bytes()),
                Some(vec![0x30, 0x82, 0xff]),
                "{text:?}"
            );
        }
        for bad in ["3", "30 8", "3g", "0x", "é"] {
            assert_eq!(decode(bad.as_bytes()), None, "{bad:?}");
        }
    }
}
