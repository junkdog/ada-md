//! What is compressed in the bytes that base64 or hex writes (ACT-034): gzip, as Helm keeps its releases,
//! zlib, or the deflate alone that SAML has in a URL.
//!
//! gzip and zlib each start with a mark of their own and end with a checksum, so what inflates whole is sure to
//! be one, whatever it holds, in base64 twice over too. Deflate alone has neither, and counts only when XML comes
//! out ([`Packed::Deflate`]).
//!
//! A small input may hold a thousand times its size, so what is inflated is counted ([`Room`]).

use std::cell::Cell;
use std::panic::AssertUnwindSafe;

use fdeflate::Decompressor;
use memchr::memchr;

use crate::guard;

/// The most bytes one value may hold.
const MAX_INFLATED: usize = 64 << 20;

/// The fewest bytes of deflate alone that are looked at: a request of SAML's has 150 at least.
const MIN_DEFLATE: usize = 64;

/// How the bytes are compressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Packed {
    Gzip,
    Zlib,
    /// With nothing around it, as SAML's redirects have it: only of XML.
    Deflate,
}

impl Packed {
    pub fn name(self) -> &'static str {
        match self {
            Packed::Gzip => "gzip",
            Packed::Zlib => "zlib",
            Packed::Deflate => "deflate",
        }
    }
}

/// How many bytes may still be inflated. One is for all that a key press looks in, where each value is read a
/// few times over.
#[derive(Debug)]
pub struct Room(Cell<usize>);

impl Default for Room {
    fn default() -> Room {
        Room(Cell::new(4 * MAX_INFLATED))
    }
}

/// What gzip or zlib has in `bytes`, all of them.
pub(super) fn inflate(bytes: &[u8], room: &Room) -> Option<(Packed, Vec<u8>)> {
    let (packed, inflated) = match bytes {
        [0x1f, 0x8b, ..] => (Packed::Gzip, gzip(bytes, room)?),
        // deflate, a window it may have, no dictionary, and the check of both bytes
        [a, b, stream @ ..]
            if a & 0x8f == 8
                && b & 0x20 == 0
                && u16::from_be_bytes([*a, *b]).is_multiple_of(31) =>
        {
            let (deflate, end) = stream.split_last_chunk::<4>()?;
            (Packed::Zlib, stream_of(deflate, Some(*end), None, room)?)
        }
        _ => return None,
    };
    (!inflated.is_empty()).then_some((packed, inflated))
}

/// The XML that `bytes`, deflate alone, has.
pub(super) fn inflate_xml(bytes: &[u8], room: &Room) -> Option<Vec<u8>> {
    // a stored block would show as it is
    let is_compressed = matches!(bytes.first()? >> 1 & 3, 1 | 2);
    if bytes.len() < MIN_DEFLATE || !is_compressed {
        return None;
    }
    let xml = stream_of(bytes, None, Some(b'<'), room)?;
    xml.trim_ascii_end().ends_with(b">").then_some(xml)
}

/// What `bytes`, one member of gzip, has.
fn gzip(bytes: &[u8], room: &Room) -> Option<Vec<u8>> {
    let (&[_, _, 8, flags @ 0..0x20, ..], mut rest) = bytes.split_first_chunk::<10>()? else {
        return None;
    };
    if flags & 4 != 0 {
        let (len, extra) = rest.split_first_chunk::<2>()?;
        rest = extra.get(usize::from(u16::from_le_bytes(*len))..)?;
    }
    // the file's name, and a comment
    for flag in [8, 16] {
        if flags & flag != 0 {
            rest = &rest[memchr(0, rest)? + 1..];
        }
    }
    // the header's own checksum
    if flags & 2 != 0 {
        rest = rest.get(2..)?;
    }
    let (rest, len) = rest.split_last_chunk::<4>()?;
    let (deflate, sum) = rest.split_last_chunk::<4>()?;
    let out = stream_of(deflate, None, None, room)?;
    let whole = out.len() as u32 == u32::from_le_bytes(*len)
        && crc32fast::hash(&out) == u32::from_le_bytes(*sum);
    whole.then_some(out)
}

/// What `deflate`, one stream and nothing after it, has: with zlib's checksum `sum`, or `first` as its first
/// byte, only if it has that.
fn stream_of(
    deflate: &[u8],
    sum: Option<[u8; 4]>,
    first: Option<u8>,
    room: &Room,
) -> Option<Vec<u8>> {
    // F-05: another's code, on bytes nobody vouches for
    guard::catch(AssertUnwindSafe(|| {
        let left = room.0.get();
        let mut len = 0;
        let out = read_stream(deflate, sum, first, left.min(MAX_INFLATED), &mut len);
        // what came out before it broke took as long
        room.0.set(left.saturating_sub(len));
        out
    }))
    .flatten()
}

/// [`stream_of`], of `most` bytes at most, with how many came out in `len`.
fn read_stream(
    deflate: &[u8],
    sum: Option<[u8; 4]>,
    first: Option<u8>,
    most: usize,
    len: &mut usize,
) -> Option<Vec<u8>> {
    // the decoder in the tree for PNGs, which reads zlib's streams alone: given a header, any is one
    let mut decoder = Decompressor::new();
    if sum.is_none() {
        decoder.ignore_adler32();
    }
    // a byte more than fits says that it's too long
    let mut out = vec![0; (4 * deflate.len()).max(1 << 10).min(most + 1)];
    decoder.read(&[0x78, 0x01], &mut out, 0, false).ok()?;
    let mut read = 0;
    loop {
        let (taken, made) = decoder.read(&deflate[read..], &mut out, *len, false).ok()?;
        read += taken;
        *len += made;
        // it ended before the last bytes
        if decoder.is_done() || first.is_some_and(|c| *len > 0 && out[0] != c) {
            return None;
        }
        if *len < out.len() {
            break;
        }
        if out.len() > most {
            return None;
        }
        let more = (2 * out.len()).min(most + 1);
        out.resize(more, 0);
    }
    // the checksum ends it, and its last byte does: with one before, some of `deflate` was read as the sum
    let [start @ .., end] = sum.unwrap_or_default();
    for (bytes, ends) in [(&start[..], false), (&[end], true)] {
        let (_, made) = decoder.read(bytes, &mut out, *len, false).ok()?;
        *len += made;
        if decoder.is_done() != ends {
            return None;
        }
    }
    out.truncate(*len);
    (out.len() <= most).then_some(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::encoded::tests::DER;
    use crate::encoded::{Form, Found, Holds, decode, find, texts};
    use crate::kitty;

    pub(crate) fn to_base64(bytes: &[u8]) -> String {
        let mut out = Vec::new();
        kitty::base64(bytes, &mut out);
        String::from_utf8(out).unwrap()
    }

    /// `text` in base64 of gzip.
    pub(crate) fn gzipped(text: &str) -> String {
        to_base64(&gzip_of(text.as_bytes()))
    }

    /// `bytes` in a stored block, the last.
    fn stored(bytes: &[u8]) -> Vec<u8> {
        let len = u16::try_from(bytes.len()).unwrap();
        [&[1][..], &len.to_le_bytes(), &(!len).to_le_bytes(), bytes].concat()
    }

    /// `bytes` as `gzip -n` writes them, but not any smaller.
    pub(crate) fn gzip_of(bytes: &[u8]) -> Vec<u8> {
        let sum = crc32fast::hash(bytes).to_le_bytes();
        let len = (bytes.len() as u32).to_le_bytes();
        let head = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3];
        [&head[..], &stored(bytes), &sum, &len].concat()
    }

    fn zlib_of(bytes: &[u8]) -> Vec<u8> {
        fdeflate::compress_to_vec(bytes)
    }

    fn inflated(bytes: &[u8]) -> Option<(Packed, Vec<u8>)> {
        inflate(bytes, &Room::default())
    }

    #[test]
    fn gzip_and_zlib_are_read_whole_or_not_at_all() {
        let text = b"some words, some words, some words";
        for (packed, bytes) in [(Packed::Gzip, gzip_of(text)), (Packed::Zlib, zlib_of(text))] {
            assert_eq!(inflated(&bytes), Some((packed, text.to_vec())));
            for cut in 0..bytes.len() {
                assert_eq!(inflated(&bytes[..cut]), None, "{packed:?} cut at {cut}");
            }
            // up to more than the decoder reads at once
            for more in 1..20 {
                let longer = [&bytes[..], &vec![0; more]].concat();
                assert_eq!(inflated(&longer), None, "{packed:?} and {more}");
            }
            let mut wrong = bytes;
            let last = wrong.len() - 1;
            wrong[last] ^= 1;
            assert_eq!(inflated(&wrong), None, "{packed:?}");
        }
        // nothing to show
        assert_eq!(inflated(&gzip_of(b"")), None);
        assert_eq!(inflated(&zlib_of(b"")), None);
    }

    /// The parts a header may have: a field of its own, the file's name, a comment and a checksum.
    #[test]
    fn a_gzip_header_has_parts() {
        let plain = gzip_of(b"some words");
        for (flags, parts) in [
            (4, &b"\x03\x00abc"[..]),
            (8, b"a.json\0"),
            (16, b"a note\0"),
            (2, b"\x12\x34"),
            (30, b"\x01\x00aa.json\0a note\0\x12\x34"),
        ] {
            let mut bytes = [&plain[..10], parts, &plain[10..]].concat();
            bytes[3] = flags;
            let read = inflated(&bytes).map(|(_, out)| out);
            assert_eq!(read.as_deref(), Some(&b"some words"[..]), "{flags}");
        }
        for (at, byte) in [(2, 7), (3, 0x20), (3, 8)] {
            let mut bytes = plain.clone();
            bytes[at] = byte;
            assert_eq!(inflated(&bytes), None, "{byte} at {at}");
        }
    }

    /// What a key press inflates is bounded, however many values hold a thousand times their size.
    #[test]
    fn what_is_inflated_is_counted() {
        let zeros = zlib_of(&vec![0; 1 << 20]);
        assert!(zeros.len() < 8 << 10);
        let room = Room(Cell::new(5 << 19));
        let reads: Vec<bool> = (0..4).map(|_| inflate(&zeros, &room).is_some()).collect();
        assert_eq!(reads, [true, true, false, false]);
        // exactly as much as there is
        let room = Room(Cell::new(1 << 20));
        assert!(inflate(&zeros, &room).is_some() && room.0.get() == 0);
        assert!(inflate(&zlib_of(b"a"), &room).is_none());
        let over = zlib_of(&vec![0; MAX_INFLATED + 1]);
        assert_eq!(inflated(&over), None);
    }

    /// `{"name":"feeder","version":3,…}`, by `gzip -n -9`: codes of its own, not a stored block.
    const RELEASE: &str = "H4sIAAAAAAACA12OzQoCMQyEX6XkXET8ufQBfAnxUO0UCzVZ2qzLsuy7m9WbkEtmJvNlIY4vUKAMJDTy9EbrRZjC0VPhLBQW\
        6hp17JZKGKrMSJZjUWzSpdTq9AnXFajuLpOtU3nARZfi7F3k9O8L/xTJ0TGMuKPVyLGOW+VCW8iqvxeGGqSpvWTW9bT3NofzzVNDNjQFbSPW9QON9bylyQAAAA==";

    /// A SAML redirect's request, `<samlp:AuthnRequest …>`, deflate alone.
    const SAML: &str = "fZDNCsJADIRfpey9dq2oENqC4EXQi4oHLxLaQAvdHzcp+PiuFaVePGbmm2RIwWh6D5tBWnuk+0AsycP0lmE0SjUECw65Y7BoiEFq\
        OG0Oe8hnGnxw4mrXq0nkfwKZKUjnrEp221LdsMG1Si4UOGqlikg0mAfaWRa0EiWdr9J5ni70Wa9Ba9DLq0q2sWdnUcZUK+IZsqxr/IweaHxPGbNTVfEqBOO+\
        UH2oePJLGRIssin1nn4fUj0B";

    /// What is found in `text`: each how it is written and compressed, what it holds and its text.
    fn found(text: &str) -> Vec<(Form, Option<Packed>, Holds, &str)> {
        let of = |f: Found| (f.form, f.packed, f.holds, &text[f.range]);
        let found = find(text, &Room::default()).into_iter();
        found.map(of).collect()
    }

    #[test]
    fn compressed_bytes_hold_what_comes_out() {
        use Form::{Base64, Hex};
        let gzip = Some(Packed::Gzip);
        let der = decode(DER).unwrap().bytes;
        let words = b"some words, some words, some words";
        for (text, packed, holds) in [
            (RELEASE.to_owned(), gzip, Holds::Json),
            (to_base64(&gzip_of(&der)), gzip, Holds::Asn1),
            (gzipped("some words"), gzip, Holds::Text),
            // whatever it is
            (to_base64(&gzip_of(&[0xff; 9])), gzip, Holds::Bytes),
            (to_base64(&zlib_of(words)), Some(Packed::Zlib), Holds::Text),
        ] {
            for line in [format!("release={text}, done"), format!("key_{text}")] {
                assert_eq!(found(&line), [(Base64, packed, holds, &*text)], "{line}");
            }
            // a URL has its own alphabet
            let text = text.replace('+', "-").replace('/', "_");
            let line = format!("GET /v1/{text}");
            assert_eq!(found(&line), [(Base64, packed, holds, &*text)], "{line}");
        }
        let release = decode(RELEASE).unwrap();
        assert!(release.text().unwrap().starts_with("{\"name\":\"feeder\","));
        assert!(
            release
                .pretty()
                .unwrap()
                .ends_with("\"refill\": true\n  }\n}\n")
        );

        // in hex, a digest's or a program's
        let bytes = zlib_of(words);
        let digits: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let one = (Hex, Some(Packed::Zlib), Holds::Text, &*digits);
        assert_eq!(found(&format!("x {digits}")), [one]);
        let literal: String = bytes.iter().map(|b| format!("\\x{b:02x}")).collect();
        let literal = format!("b'{literal}'");
        let one = (Hex, Some(Packed::Zlib), Holds::Text, &*literal);
        assert_eq!(found(&format!("x = {literal}")), [one]);
        // cut, it is the bytes it was
        let cut = &digits[..digits.len() - 2];
        assert_eq!(found(cut), [(Hex, None, Holds::Bytes, cut)]);
        assert_eq!(found(&RELEASE[..RELEASE.len() - 8]), []);
    }

    /// As a Kubernetes secret has Helm's release.
    #[test]
    fn base64_twice_over() {
        let gzip = Some(Packed::Gzip);
        let der = decode(DER).unwrap().bytes;
        let wrapped = RELEASE.as_bytes().chunks(76).collect::<Vec<_>>();
        let wide: Vec<u8> = RELEASE.encode_utf16().flat_map(u16::to_le_bytes).collect();
        for (once, packed, holds) in [
            (RELEASE.as_bytes().to_vec(), gzip, Holds::Json),
            // as `base64` writes it, and `echo` before it
            (wrapped.join(&b'\n'), gzip, Holds::Json),
            (format!("{RELEASE}\n").into_bytes(), gzip, Holds::Json),
            (wide, gzip, Holds::Json),
            (to_base64(&gzip_of(&der)).into(), gzip, Holds::Asn1),
            // whatever it is
            (to_base64(&gzip_of(&[0xff; 9])).into(), gzip, Holds::Bytes),
            (
                to_base64(&zlib_of(b"some words")).into(),
                Some(Packed::Zlib),
                Holds::Text,
            ),
        ] {
            let text = to_base64(&once);
            let decoded = decode(&text).unwrap();
            assert!(decoded.twice, "{text}");
            let line = format!("release: {text}");
            assert_eq!(found(&line), [(Form::Base64, packed, holds, &*text)]);
            let [one] = &find(&line, &Room::default())[..] else {
                panic!("one in {line}");
            };
            assert_eq!((one.twice, one.len), (true, decoded.bytes.len()));
        }
        let twice = decode(&to_base64(RELEASE.as_bytes())).unwrap();
        assert_eq!(twice.bytes, decode(RELEASE).unwrap().bytes);

        // once, it isn't
        assert!(!decode(RELEASE).unwrap().twice);
        // what no checksum proves is the text it was: JSON, a cut release, and SAML's deflate; so is a third base64
        let third = to_base64(RELEASE.as_bytes());
        for once in [
            &to_base64(b"{\"bowl\":\"steel\"}"),
            &RELEASE[..RELEASE.len() - 8],
            SAML,
            &third,
        ] {
            let decoded = decode(&to_base64(once.as_bytes())).unwrap();
            let is = (decoded.twice, decoded.packed, decoded.holds);
            assert_eq!(is, (false, None, Holds::Text), "{once}");
            assert_eq!(decoded.bytes, once.as_bytes());
        }
    }

    #[test]
    fn saml_in_a_url() {
        let xml = decode(SAML).unwrap();
        assert_eq!(
            (xml.form, xml.packed, xml.holds, xml.bytes.len()),
            (Form::Base64, Some(Packed::Deflate), Holds::Xml, 293)
        );
        assert!(xml.pretty().unwrap().contains("\n  <saml"));
        assert!(xml.bytes.starts_with(b"<samlp:AuthnRequest "));
        let escaped = SAML.replace('+', "%2B").replace('/', "%2F");
        let one = |text| (Form::Base64, Some(Packed::Deflate), Holds::Xml, text);
        let line = format!("GET /sso?SAMLRequest={escaped}&RelayState=7 HTTP/1.1");
        assert_eq!(found(&line), [one(&*escaped)]);
        // no percent-encoded text, unless another parameter is
        assert_eq!(texts(&line, &Room::default()), []);
        let line = line.replace("=7", "=%2Fa%2Fb");
        assert_eq!(texts(&line, &Room::default()).len(), 1);

        // nothing but XML, and all of it
        let bytes = crate::encoded::base64::decode(SAML.as_bytes()).unwrap();
        let read = |bytes: &[u8]| inflate_xml(bytes, &Room::default());
        assert_eq!(read(&bytes), Some(xml.bytes));
        for cut in 0..bytes.len() {
            assert_eq!(read(&bytes[..cut]), None, "cut at {cut}");
        }
        for more in 1..20 {
            let longer = [&bytes[..], &vec![0; more]].concat();
            assert_eq!(read(&longer), None, "and {more}");
        }
        let gzip = crate::encoded::base64::decode(RELEASE.as_bytes()).unwrap();
        assert_eq!(read(&gzip[10..gzip.len() - 8]), None);
    }
}
