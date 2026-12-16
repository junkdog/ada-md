//! HTML's character references: `&amp;`, `&#8212;`, `&#x2014;`.

/// HTML5's 2,125 names and the code points each stands for, in hex (two joined by a `+`), a name a
/// line in their bytes' order: one text to search, with no pointers for the loader to relocate.
static NAMES: &str = include_str!("entities.txt");

/// The longest name is `CounterClockwiseContourIntegral`.
const LONGEST: usize = 31;

/// The character reference at the start of `s`, an `&`: its length, and what it stands for put at the
/// end of `out`.
pub fn read(s: &[u8], out: &mut String) -> Option<usize> {
    let end = s.iter().take(LONGEST + 2).position(|&c| c == b';')?;
    let name = &s[1..end];
    match name.strip_prefix(b"#") {
        Some(number) => out.push(numbered(number)?),
        None => out.extend(named(name)?),
    }
    Some(end + 1)
}

/// The character of `&#…;`: one to seven digits, or an `x` and one to six hex ones.
fn numbered(number: &[u8]) -> Option<char> {
    let (digits, radix, most) = match number {
        [b'x' | b'X', hex @ ..] => (hex, 16, 6),
        _ => (number, 10, 7),
    };
    let fits = (1..=most).contains(&digits.len());
    let mut n = 0;
    for &d in digits.iter().filter(|_| fits) {
        n = n * radix + char::from(d).to_digit(radix)?;
    }
    fits.then(|| {
        char::from_u32(n)
            .filter(|&c| c != '\0')
            .unwrap_or(char::REPLACEMENT_CHARACTER)
    })
}

fn named(name: &[u8]) -> Option<impl Iterator<Item = char> + use<>> {
    let b = NAMES.as_bytes();
    let (mut from, mut to) = (0, b.len());
    while from < to {
        let mid = (from + to) / 2;
        let start = memchr::memrchr(b'\n', &b[from..mid]).map_or(from, |i| from + i + 1);
        let end = memchr::memchr(b'\n', &b[start..to]).map_or(to, |i| start + i);
        let line = &NAMES[start..end];
        let (known, codes) = line.split_once(' ')?;
        match known.as_bytes().cmp(name) {
            std::cmp::Ordering::Less => from = end + 1,
            std::cmp::Ordering::Greater => to = start,
            std::cmp::Ordering::Equal => {
                let code = |hex| u32::from_str_radix(hex, 16).ok().and_then(char::from_u32);
                return Some(codes.split('+').filter_map(code));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use pulldown_cmark::{Event, Parser};

    fn of(s: &str) -> Option<String> {
        let mut out = String::new();
        read(s.as_bytes(), &mut out).map(|n| out + &s[n..])
    }

    #[test]
    fn every_name_is_pulldown_cmarks() {
        assert_eq!(NAMES.lines().count(), 2125);
        for line in NAMES.lines() {
            let (name, _) = line.split_once(' ').unwrap();
            assert!(name.len() <= LONGEST);
            // between letters, as a blank would go at a paragraph's end
            let text = format!("a&{name};z");
            let theirs: String = Parser::new(&text)
                .filter_map(|e| match e {
                    Event::Text(t) => Some(t.to_string()),
                    _ => None,
                })
                .collect();
            let ours = of(&text[1..]).unwrap_or_else(|| panic!("{name} isn't known"));
            assert_eq!(format!("a{ours}"), theirs, "{name}");
        }
    }

    #[test]
    fn numbers_and_what_is_no_reference() {
        assert_eq!(of("&#8212;-").as_deref(), Some("—-"));
        assert_eq!(of("&#x2014;").as_deref(), Some("—"));
        assert_eq!(of("&#X41;").as_deref(), Some("A"));
        // what isn't a character
        assert_eq!(of("&#0;").as_deref(), Some("\u{FFFD}"));
        assert_eq!(of("&#xD800;").as_deref(), Some("\u{FFFD}"));
        for not in [
            "&",
            "&;",
            "&#;",
            "&#x;",
            "&#12345678;",
            "&#x1234567;",
            "&nope;",
            "&amp",
            "&#1a;",
            "& amp;",
        ] {
            assert_eq!(of(not), None, "{not}");
        }
    }
}
