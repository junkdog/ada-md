//! Text in UTF-16, as Windows' tools write it: Notepad's "Unicode", and what PowerShell 5 redirects to a file.

/// How much of a text [`Decoder::of`] looks at. As much as tells a binary file, so that a start tells what
/// all of a file does.
pub const SAMPLE: usize = 8 << 10;

/// Reads UTF-16 a piece at a time, wherever the pieces are cut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoder {
    /// The higher byte of each unit comes first.
    big: bool,
    /// The byte order mark is still to come.
    marked: bool,
    /// A unit's first byte, its second in the next piece.
    byte: Option<u8>,
    /// A character's first unit, its second to come.
    high: Option<u16>,
}

impl Decoder {
    /// The decoder of an input that starts with `start`, mark and all, when that is text in UTF-16: it has a byte
    /// order mark, and after it no NUL, no half of a character and nothing that is no character. `None` for
    /// anything else, UTF-16 without a mark too, which is only guessed.
    pub fn of(start: &[u8]) -> Option<Decoder> {
        let big = match start {
            [0xff, 0xfe, ..] => false,
            [0xfe, 0xff, ..] => true,
            _ => return None,
        };
        let decoder = Decoder {
            big,
            marked: true,
            byte: None,
            high: None,
        };
        let mut text = String::new();
        let mut sample = decoder.clone();
        let is_clean = sample.read(&start[..start.len().min(SAMPLE)], &mut text);
        // UTF-32's mark starts as UTF-16's does, and its characters have NULs
        let is_none = |c| matches!(c, '\0' | '\u{fffe}' | '\u{ffff}');
        (is_clean && !text.contains(is_none)).then_some(decoder)
    }

    /// Add the text of `bytes`, the next ones, to `out`; half a character is replaced (U+FFFD).
    pub fn decode(&mut self, bytes: &[u8], out: &mut String) {
        self.read(bytes, out);
    }

    /// Add what the input ends inside of to `out`, replaced.
    pub fn end(&mut self, out: &mut String) {
        if self.byte.take().is_some() | self.high.take().is_some() {
            out.push(char::REPLACEMENT_CHARACTER);
        }
    }

    /// [`Decoder::decode`], and whether nothing was replaced.
    fn read(&mut self, bytes: &[u8], out: &mut String) -> bool {
        out.reserve(bytes.len() / 2);
        let mut is_clean = true;
        for &b in bytes {
            let Some(first) = self.byte.take() else {
                self.byte = Some(b);
                continue;
            };
            let unit = match self.big {
                true => u16::from_be_bytes([first, b]),
                false => u16::from_le_bytes([first, b]),
            };
            if std::mem::take(&mut self.marked) {
                continue;
            }
            let high = self.high.take();
            match (high, unit) {
                (Some(high), 0xdc00..=0xdfff) => {
                    let c = 0x1_0000 + (u32::from(high - 0xd800) << 10) + u32::from(unit - 0xdc00);
                    out.extend(char::from_u32(c));
                    continue;
                }
                (Some(_), _) => {
                    out.push(char::REPLACEMENT_CHARACTER);
                    is_clean = false;
                }
                (None, _) => {}
            }
            match unit {
                0xd800..=0xdbff => self.high = Some(unit),
                _ => {
                    let c = char::from_u32(unit.into());
                    is_clean &= c.is_some();
                    out.push(c.unwrap_or(char::REPLACEMENT_CHARACTER));
                }
            }
        }
        is_clean
    }
}

/// All of `input` in UTF-8, without its mark, when it is text in UTF-16 ([`Decoder::of`]).
pub fn decode(input: &[u8]) -> Option<String> {
    let mut decoder = Decoder::of(input)?;
    let mut out = String::new();
    decoder.decode(input, &mut out);
    decoder.end(&mut out);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(text: &str, unit: fn(u16) -> [u8; 2]) -> Vec<u8> {
        format!("\u{feff}{text}")
            .encode_utf16()
            .flat_map(unit)
            .collect()
    }

    #[test]
    fn either_order_wherever_it_is_cut() {
        let text = "a note, é 令牌 🦀\r\n\u{feff}\x1b[31mred\x1b[m";
        for unit in [u16::to_le_bytes, u16::to_be_bytes] {
            let bytes = written(text, unit);
            assert_eq!(decode(&bytes).as_deref(), Some(text));
            for cut in 2..bytes.len() {
                let mut decoder = Decoder::of(&bytes[..cut]).unwrap();
                let mut out = String::new();
                for part in [&bytes[..cut], &bytes[cut..]] {
                    decoder.decode(part, &mut out);
                }
                decoder.end(&mut out);
                assert_eq!(out, text, "{cut}");
            }
        }
        assert_eq!(decode(&[0xff, 0xfe]).as_deref(), Some(""));
    }

    #[test]
    fn what_is_no_text() {
        for bytes in [
            // no mark, UTF-8's, a NUL, UTF-32's mark, and what is no character
            &b"a\0b\0"[..],
            b"\xef\xbb\xbfab",
            b"\xff\xfea\0\0\0",
            b"\xff\xfe\0\0a\0\0\0",
            b"\xff\xfe\xff\xff",
            // halves of a character
            b"\xff\xfe\x00\xdca\0",
            b"\xff\xfe\x00\xd8a\0",
            b"\xff",
            b"",
        ] {
            assert_eq!(decode(bytes), None, "{bytes:02x?}");
        }
        // cut inside a character, which is replaced once
        assert_eq!(
            decode(b"\xff\xfea\0\x00\xd8\x01").as_deref(),
            Some("a\u{fffd}")
        );
        assert_eq!(decode(b"\xff\xfea\0b").as_deref(), Some("a\u{fffd}"));
        // past the sample, what is broken is replaced
        let mut long = written(&"a".repeat(SAMPLE), u16::to_le_bytes);
        long.extend([0x00, 0xdc, b'b', 0]);
        assert!(decode(&long).unwrap().ends_with("a\u{fffd}b"));
    }
}
