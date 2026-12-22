//! Bytes written as hex digits.

/// The most backslashes before an `x`: `\x30` in a JSON string is `\\x30`, in JSON in one `\\\\x30`.
const MAX_BACKSLASHES: usize = 4;

/// The bytes `text` writes, two digits each, whitespace, `:`, `,`, `0x` and `\x` between them: `30 82`,
/// `3082 01`, `30:82`, `0x30, 0x82`, `\x30\x82`. A `-` too, between bytes alone (`30-82`), as a date and a
/// UUID have it between more. `None` for anything else.
pub fn decode(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 2);
    let is_digit = |i: usize| text.get(i).is_some_and(u8::is_ascii_hexdigit);
    let mut at = 0;
    while let Some(&b) = text.get(at) {
        if b.is_ascii_whitespace() || matches!(b, b':' | b',') {
            at += 1;
            continue;
        }
        match b {
            b'0' if matches!(text.get(at + 1), Some(b'x' | b'X')) => at += 2,
            b'\\' => {
                let rest = text[at..].iter().take(MAX_BACKSLASHES);
                at += rest.take_while(|&&c| c == b'\\').count();
                if text.get(at) != Some(&b'x') {
                    return None;
                }
                at += 1;
            }
            b'-' => {
                let before = at >= 2 && is_digit(at - 1) && is_digit(at - 2);
                let alone = !(at >= 3 && is_digit(at - 3)) && !is_digit(at + 3);
                if !before || !alone {
                    return None;
                }
                at += 1;
            }
            _ => {}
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
            "3082 ff",
            "30:82:ff",
            "30-82-FF",
            "30 82-ff",
            "0x30, 0x82, 0xff",
            "0x3082ff",
            r"\x30\x82\xff",
            r"\\x30\\x82\\xff",
            r"\x3082ff",
            r"\\\\x3082ff",
        ] {
            assert_eq!(
                decode(text.as_bytes()),
                Some(vec![0x30, 0x82, 0xff]),
                "{text:?}"
            );
        }
        for bad in [
            "3",
            "30 8",
            "3g",
            "0x",
            "é",
            // a date, a UUID's parts, and dashes that are between no bytes
            "2026-12-22",
            "30-1122",
            "-30",
            "30-",
            "30--82",
            "30 -82",
            "30- 82",
            // no backslash, no `x`, and one too many
            "x30",
            r"\30",
            r"\",
            r"\x",
            r"\\\\\x30",
        ] {
            assert_eq!(decode(bad.as_bytes()), None, "{bad:?}");
        }
    }
}
