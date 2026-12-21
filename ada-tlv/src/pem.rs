//! PEM (RFC 7468): blocks of base64 between a line that begins one and a line that ends it.

use crate::base64;

/// One block, decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// What it says it is: `CERTIFICATE`.
    pub label: String,
    pub bytes: Vec<u8>,
}

/// The label a line gives a block it begins.
fn begins(line: &[u8]) -> Option<&str> {
    let label = line
        .trim_ascii()
        .strip_prefix(b"-----BEGIN ")?
        .strip_suffix(b"-----")?;
    let label = std::str::from_utf8(label).ok()?;
    let plain = label.bytes().all(|b| matches!(b, b' '..=b'~'));
    (plain && !label.is_empty()).then_some(label)
}

/// Whether `text` starts with a block of DER: a certificate, a key, a request, not an OpenSSH key or a PGP
/// message, and not one encrypted as OpenSSL once did, whose headers say how.
pub fn starts_der(text: &[u8]) -> bool {
    let text = text.trim_ascii_start();
    // no longer than a line is
    let text = &text[..text.len().min(1024)];
    let mut lines = text.split(|&b| b == b'\n');
    let label = lines.next().and_then(begins);
    let other = |label: &str| {
        ["OPENSSH ", "SSH2 ", "PGP "]
            .iter()
            .any(|o| label.starts_with(o))
    };
    label.is_some_and(|l| !other(l)) && lines.next().is_some_and(|line| !line.contains(&b':'))
}

/// The blocks of `text`, whatever is between them passed over, and one that doesn't end or isn't base64.
pub fn blocks(text: &[u8]) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut open: Option<(&str, Vec<u8>)> = None;
    for line in text.split(|&b| b == b'\n') {
        if let Some(label) = begins(line) {
            open = Some((label, Vec::new()));
            continue;
        }
        let Some((label, body)) = &mut open else {
            continue;
        };
        let line = line.trim_ascii();
        if line.starts_with(b"-----END ") {
            if let Some(bytes) = base64::decode(body) {
                blocks.push(Block {
                    label: (*label).to_owned(),
                    bytes,
                });
            }
            open = None;
        // a header's (RFC 1421), no base64
        } else if !line.contains(&b':') {
            body.extend_from_slice(line);
        }
    }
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
-----BEGIN X-----
no end
";

    #[test]
    fn reads_every_whole_block() {
        let blocks = blocks(TWO.as_bytes());
        let labels: Vec<&str> = blocks.iter().map(|b| &*b.label).collect();
        assert_eq!(labels, ["CERTIFICATE", "RSA PRIVATE KEY"]);
        assert!(blocks.iter().all(|b| b.bytes == [0x30, 3, 2, 1, 5]));
    }

    #[test]
    fn a_file_of_der_starts_with_its_block() {
        assert!(!starts_der(TWO.as_bytes()));
        assert!(starts_der(b"\n-----BEGIN CERTIFICATE-----\r\nMAMC\n"));
        for other in [
            "-----BEGIN OPENSSH PRIVATE KEY-----\nb3Bl\n",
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
