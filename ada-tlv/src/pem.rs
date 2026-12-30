//! PEM (RFC 7468): blocks of base64 between a line that begins one and a line that ends it.
//!
//! What is wrong with a block is said of it, as a bundle is often opened for the one that is broken.

use std::fmt;

use crate::{asn1, base64, without_bom};

/// What a line that ends a block starts with.
const END: &[u8] = b"-----END ";

/// One block, decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// What it says it is: `CERTIFICATE`.
    pub label: String,
    /// Those before what is wrong with it, when something is.
    pub bytes: Vec<u8>,
    /// Encrypted as OpenSSL once did, which its headers say (RFC 1421): the bytes are no DER.
    pub encrypted: bool,
    pub broken: Option<Broken>,
}

impl Block {
    /// Whether it holds DER, or the start of some: not an OpenSSH key, an SSH signature or a PGP message.
    pub fn is_der(&self) -> bool {
        !self.encrypted && starts_item(&self.bytes)
    }
}

/// Why a block can't be read to its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Broken {
    /// This line of the text, from 1, isn't base64.
    Line(usize),
    /// Letters are missing, or the padding is wrong.
    Short,
    /// This line of the text, from 1, ends the block, but isn't the `END` line of its label.
    End(usize),
    /// Another begins, or the text ends, before a line that ends it.
    NoEnd,
}

impl fmt::Display for Broken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Broken::Line(n) => write!(f, "line {n} isn't base64"),
            Broken::Short => write!(f, "letters of its base64 are missing"),
            Broken::End(n) => write!(f, "line {n} isn't the block's END line"),
            Broken::NoEnd => write!(f, "no line ends the block"),
        }
    }
}

/// Whether `bytes` start as the DER that PEM holds does: a `SEQUENCE`, or the identifier that `EC PARAMETERS`
/// is, which `openssl ecparam -genkey` writes before the key.
fn starts_item(bytes: &[u8]) -> bool {
    matches!(bytes, [0x30, 0..=0x84, ..] | [0x06, 1..=0x20, ..])
}

/// The lines of `text`, each ended by `\n`, `\r\n` or `\r`.
fn lines(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    text.split(|&b| b == b'\n').flat_map(|line| {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        line.split(|&b| b == b'\r')
    })
}

/// The label a line gives a block it begins.
fn begins(line: &[u8]) -> Option<&str> {
    // files put together have a mark each
    let label = without_bom(line.trim_ascii())
        .trim_ascii_start()
        .strip_prefix(b"-----BEGIN ")?
        .strip_suffix(b"-----")?;
    let label = std::str::from_utf8(label).ok()?;
    let plain = label.bytes().all(|b| matches!(b, b' '..=b'~'));
    // text as it is, up to the signature's block
    let signed = label == "PGP SIGNED MESSAGE";
    (plain && !signed && !label.is_empty()).then_some(label)
}

/// Whether a line that ends a block, one that starts with `END`, is the one of a block of `label`: of another's,
/// or with more on it, no other reader takes it.
fn ends(line: &[u8], label: &str) -> bool {
    let line = line.trim_ascii().strip_prefix(END);
    line.and_then(|line| line.strip_prefix(label.as_bytes())) == Some(b"-----")
}

/// Whether `text` starts with a block of DER, told by the first letters of its base64: a certificate, a key, a
/// request, not an OpenSSH key or a PGP message, and not one with headers, which say that it is encrypted.
pub fn starts_der(text: &[u8]) -> bool {
    let text = without_bom(text.trim_ascii_start()).trim_ascii_start();
    // most text, whose first line may be long, is none
    if !text.starts_with(b"-----BEGIN ") {
        return false;
    }
    // told as `blocks` reads it: what starts as DER is shown as a block of it
    let mut lines = lines(text).map(<[u8]>::trim_ascii);
    if lines.next().and_then(begins).is_none() {
        return false;
    }
    let body = lines.find(|line| !line.is_empty()).unwrap_or_default();
    let first = base64::decode(&body[..body.len().min(4)]);
    !body.contains(&b':') && first.is_some_and(|bytes| starts_item(&bytes))
}

/// A block being read.
struct Open<'a> {
    label: &'a str,
    /// Its base64, without blanks.
    body: Vec<u8>,
    /// The padding was read, which ends the base64.
    padded: bool,
    encrypted: bool,
    /// The indent of the last header, up to the blank line after them: a line indented more goes on with it.
    header: Option<usize>,
    /// The first line that isn't base64: those after it aren't read.
    bad: Option<usize>,
}

impl<'a> Open<'a> {
    fn new(label: &'a str) -> Self {
        Open {
            label,
            body: Vec::new(),
            padded: false,
            encrypted: false,
            header: None,
            bad: None,
        }
    }

    /// Read `line`, the `n`th of the text.
    fn line(&mut self, n: usize, line: &[u8]) {
        let indent = line.len() - line.trim_ascii_start().len();
        let line = line.trim_ascii();
        if self.bad.is_some() {
            return;
        }
        if line.is_empty() {
            self.header = None;
            return;
        }
        if self.body.is_empty() {
            let goes_on = self.header.is_some_and(|header| indent > header);
            if goes_on || line.contains(&b':') {
                self.encrypted |= line.ends_with(b"ENCRYPTED");
                self.header = self.header.filter(|_| goes_on).or(Some(indent));
                return;
            }
        }
        // PGP's checksum, after the base64: three bytes
        if self.label.starts_with("PGP ")
            && let [b'=', sum @ ..] = line
            && base64::decode(sum).is_some_and(|sum| sum.len() == 3)
        {
            return;
        }
        let end = line.iter().rposition(|&b| b != b'=').map_or(0, |i| i + 1);
        let letter =
            |b: &u8| b.is_ascii_alphanumeric() || b.is_ascii_whitespace() || b"+/-_".contains(b);
        // up to what breaks it, as all of a block may be one line
        let good = match self.padded {
            true => 0,
            false => line[..end].iter().take_while(|b| letter(b)).count(),
        };
        let read = if good < end {
            self.bad = Some(n);
            &line[..good]
        } else {
            self.padded = end < line.len();
            line
        };
        let letters = read.iter().filter(|b| !b.is_ascii_whitespace());
        self.body.extend(letters);
    }

    /// The block, which `end` ends, a line and its number, or none does.
    fn block(mut self, end: Option<(usize, &[u8])>) -> Block {
        let wrong = end.filter(|(_, line)| !ends(line, self.label));
        // the first of them; letters are missing where the block was cut before another's end
        let bad = self.bad.map(Broken::Line);
        let mut broken = bad.or(wrong.map(|(n, _)| Broken::End(n)));
        let mut bytes = base64::decode(&self.body).unwrap_or_else(|| {
            broken = broken.or(Some(Broken::Short));
            let letters = self.body.iter().take_while(|&&b| b != b'=').count();
            // two or three of the last four write a byte or two, one alone none
            self.body.truncate(letters - usize::from(letters % 4 == 1));
            base64::decode(&self.body).unwrap_or_default()
        });
        if end.is_none() {
            broken = Some(Broken::NoEnd);
            // words after it are base64's letters too
            let item = asn1::header(&bytes, 0).ok().and_then(|item| item.end());
            if let Some(end) = item.filter(|_| starts_item(&bytes)) {
                bytes.truncate(end);
            }
        }
        Block {
            label: self.label.to_owned(),
            bytes,
            encrypted: self.encrypted,
            broken,
        }
    }
}

/// The blocks of `text`, whatever is between them passed over, the broken ones among them.
pub fn blocks(text: &[u8]) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut open: Option<Open> = None;
    for (i, line) in lines(text).enumerate() {
        if let Some(label) = begins(line) {
            blocks.extend(open.replace(Open::new(label)).map(|b| b.block(None)));
        } else if line.trim_ascii().starts_with(END) {
            blocks.extend(open.take().map(|b| b.block(Some((i + 1, line)))));
        } else if let Some(open) = &mut open {
            open.line(i + 1, line);
        }
    }
    blocks.extend(open.map(|b| b.block(None)));
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO: &str = "\
before
-----BEGIN CERTIFICATE-----\r
MAMC\r
AQU=\r
-----END CERTIFICATE-----\r
between
-----BEGIN RSA PRIVATE KEY-----
Proc-Type: 4,ENCRYPTED

MAMCAQU=
-----END RSA PRIVATE KEY-----
";

    /// A block of `body`.
    fn pem(body: &str) -> String {
        format!("-----BEGIN X-----\n{body}\n-----END X-----\n")
    }

    /// The bytes of each block of `text`, and what is wrong with it.
    fn read(text: &str) -> Vec<(Vec<u8>, Option<Broken>)> {
        let blocks = blocks(text.as_bytes()).into_iter();
        blocks.map(|b| (b.bytes, b.broken)).collect()
    }

    const DER: [u8; 5] = [0x30, 3, 2, 1, 5];

    #[test]
    fn reads_every_whole_block() {
        for text in [
            TWO.to_owned(),
            TWO.replace("\r\n", "\n").replace('\n', "\r"),
        ] {
            let blocks = blocks(text.as_bytes());
            let labels: Vec<&str> = blocks.iter().map(|b| &*b.label).collect();
            assert_eq!(labels, ["CERTIFICATE", "RSA PRIVATE KEY"]);
            assert!(blocks.iter().all(|b| b.bytes == DER && b.broken.is_none()));
            assert_eq!([false, true], [blocks[0].encrypted, blocks[1].encrypted]);
            assert_eq!([true, false], [blocks[0].is_der(), blocks[1].is_der()]);
        }
    }

    #[test]
    fn a_broken_block_says_why() {
        let whole = (DER.to_vec(), None);
        let good = pem("MAMCAQU=");
        let bad = |body: &str| read(&format!("{good}{}{good}", pem(body)));
        // the good ones around it, and what of it comes before the break
        let start = DER[..3].to_vec();
        for (body, bytes, why) in [
            ("MAMC\nAQ*=", DER[..4].to_vec(), Broken::Line(6)),
            ("MAMCAQU=\nMAMC", DER.to_vec(), Broken::Line(6)),
            ("MAMC\nA: x", start.clone(), Broken::Line(6)),
            // on one line
            ("MAMC*QU=", start.clone(), Broken::Line(5)),
            ("MAMCAQU=MAMC", DER.to_vec(), Broken::Line(5)),
            ("MAMCAQU", DER.to_vec(), Broken::Short),
            ("MAMCA", start.clone(), Broken::Short),
            ("MAMCAQ=", DER[..4].to_vec(), Broken::Short),
            ("MAM=====", DER[..2].to_vec(), Broken::Short),
        ] {
            // the padding may be left out
            let why = (body != "MAMCAQU").then_some(why);
            assert_eq!(bad(body), [whole.clone(), (bytes, why), whole.clone()]);
        }
        // without its end: at the text's, at the next one's, and with words after it
        for after in ["", "Site root\n", "# Site\n"] {
            let cut = format!("-----BEGIN X-----\nMAMCAQU=\n{after}");
            let no_end = (DER.to_vec(), Some(Broken::NoEnd));
            assert_eq!(
                read(&format!("{cut}{good}")),
                [no_end.clone(), whole.clone()]
            );
            assert_eq!(read(&cut), [no_end]);
        }
        assert_eq!(
            read("-----BEGIN X-----"),
            [(Vec::new(), Some(Broken::NoEnd))]
        );
    }

    /// ACT-030: a block ends at another's line, or at its own with more on it, and says so.
    #[test]
    fn a_block_that_the_wrong_line_ends_says_so() {
        let whole = (DER.to_vec(), None);
        let good = pem("MAMCAQU=");
        for end in [
            "-----END Y-----",
            "-----END X Y-----",
            "-----END -----",
            "-----END X-----junk",
            "-----END X----",
            "-----END X----------BEGIN X-----",
        ] {
            let ended = |body: &str| read(&format!("-----BEGIN X-----\n{body}\n{end}\n{good}"));
            let wrong = |bytes: &[u8]| (bytes.to_vec(), Some(Broken::End(3)));
            assert_eq!(ended("MAMCAQU="), [wrong(&DER), whole.clone()], "{end}");
            // cut before it, which is why letters are missing
            assert_eq!(ended("MAMCA"), [wrong(&DER[..3]), whole.clone()], "{end}");
            // what is wrong before it is said first
            let line = (DER[..3].to_vec(), Some(Broken::Line(2)));
            assert_eq!(ended("MAMC*"), [line, whole.clone()], "{end}");
        }
        // blanks around it are none of its text
        let blanks = good.replace("-----END X-----", " \t-----END X----- \r");
        assert_eq!(read(&blanks), [whole]);
    }

    /// What the first letters say, all of the block does, whatever breaks it.
    #[test]
    fn a_block_that_starts_as_der_is_read_as_der() {
        let cr = pem("MAMC\nAQU=").replace('\n', "\r");
        for text in [
            // other line ends further on
            format!("{cr}{}", "words\r\n\n".repeat(400)),
            format!("-----BEGIN X-----\n{}MAMCAQU=\n", " \n".repeat(1000)),
            pem("MAMC*"),
            // too much padding
            pem("MII====="),
            pem(&format!("MAMC{}*", "A".repeat(2000))),
        ] {
            assert!(starts_der(text.as_bytes()), "{text:?}");
            assert!(blocks(text.as_bytes())[0].is_der(), "{text:?}");
        }
        // a header, however long
        let header = pem(&format!("MAMC{}: x", "A".repeat(2000)));
        assert!(!starts_der(header.as_bytes()));
    }

    #[test]
    fn headers_marks_and_checksums_are_passed_over() {
        let folded = "Proc-Type: 4,\n  ENCRYPTED\nDEK-Info: DES-CBC,\n 00\n\nMAMCAQU=";
        let indented = " Proc-Type: 4,ENCRYPTED\n DEK-Info: DES-CBC,00\n MAMCAQU=";
        for body in [folded, indented] {
            let blocks = blocks(pem(body).as_bytes());
            assert_eq!((&blocks[0].bytes[..], blocks.len()), (&DER[..], 1));
            assert!(blocks[0].encrypted && blocks[0].broken.is_none(), "{body}");
        }
        let marked = format!("\u{feff}{}", pem("MAMCAQU="));
        assert!(starts_der(marked.as_bytes()));
        assert_eq!(read(&marked.repeat(2)), vec![(DER.to_vec(), None); 2]);
        // blanks after the mark
        let blank = marked.replace('\u{feff}', " \u{feff}  ");
        assert!(starts_der(blank.as_bytes()));
        assert_eq!(read(&blank), [(DER.to_vec(), None)]);
        let pgp = pem("Version: 1\n\nhQEM\n=njUN").replace(" X-", " PGP MESSAGE-");
        assert_eq!(read(&pgp), [(vec![0x85, 1, 12], None)]);
        // no checksum: of four other characters, or in a block of another kind
        let line = |n| [(DER.to_vec(), Some(Broken::Line(n)))];
        assert_eq!(read(&pem("MAMCAQU=\n=njUN")), line(3));
        assert_eq!(
            read(&pgp.replace("=njUN", "=*!!!"))[0].1,
            Some(Broken::Line(5))
        );
        let signed = "-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA256\n\nsome words\n";
        assert_eq!(read(&format!("{signed}{pgp}")).len(), 1);
    }

    #[test]
    fn a_file_of_der_starts_with_its_block() {
        assert!(!starts_der(TWO.as_bytes()));
        for der in [
            "\n-----BEGIN CERTIFICATE-----\r\nMAMC\n",
            "-----BEGIN CERTIFICATE-----\n\nMAMC\n",
            "-----BEGIN CERTIFICATE-----\rMAMC\r",
            // of a length its end tells
            "-----BEGIN PKCS7-----\nMIAG\n",
            "-----BEGIN EC PARAMETERS-----\nBggqhkjOPQMBBw==\n",
        ] {
            assert!(starts_der(der.as_bytes()), "{der:?}");
        }
        for other in [
            "-----BEGIN OPENSSH PRIVATE KEY-----\nb3Bl\n",
            "-----BEGIN SSH SIGNATURE-----\nU1NIU0lH\n",
            "-----BEGIN AGE ENCRYPTED FILE-----\nYWdl\n",
            "-----BEGIN ENCRYPTED COSIGN PRIVATE KEY-----\neyJr\n",
            "-----BEGIN PGP MESSAGE-----\n\nhQ\n",
            "-----BEGIN RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\n",
            "-----BEGIN CERTIFICATE-----",
            "# a note\n",
            "",
        ] {
            assert!(!starts_der(other.as_bytes()), "{other:?}");
        }
    }
}
