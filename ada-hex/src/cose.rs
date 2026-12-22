//! COSE's names (RFC 9052, RFC 9053, RFC 8392; IANA's COSE and CWT registries as of 2026-12-21): what a message's
//! parts are, and what a map's integer labels and some of their values stand for.

/// What an item is a part of, which says what its children are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum In {
    #[default]
    Nothing,
    /// A message of the kind of a tag, an array.
    Message(Kind),
    /// Several of the kind: signatures, recipients.
    Several(Kind),
    /// The byte string of the protected header, or its map, or the unprotected one.
    Headers,
    /// A key of a type.
    Key(u64),
    /// A CWT, in a message or as claims.
    Token,
    Claims,
    /// Not COSE's: the names of a certificate's extension, X.509's `GeneralNames`.
    Names,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Sign,
    Sign1,
    Signature,
    Encrypt,
    Encrypt0,
    Recipient,
    Mac,
    Mac0,
    /// `COSE_Sign1` or `COSE_Mac0`: an array of four without the tag that would tell.
    Untagged,
}

/// The kind of message a tag says.
pub fn message(tag: u64) -> Option<Kind> {
    Some(match tag {
        16 => Kind::Encrypt0,
        17 => Kind::Mac0,
        18 => Kind::Sign1,
        96 => Kind::Encrypt,
        97 => Kind::Mac,
        98 => Kind::Sign,
        _ => return None,
    })
}

/// The name of part `i` of a message, and what the part is.
pub fn part(kind: Kind, i: u32, token: bool) -> Option<(&'static str, In)> {
    let content = if token { In::Claims } else { In::Nothing };
    let last = match kind {
        Kind::Sign => [
            Some(("payload", content)),
            Some(("signatures", In::Several(Kind::Signature))),
        ],
        Kind::Sign1 => [Some(("payload", content)), Some(("signature", In::Nothing))],
        Kind::Signature => [Some(("signature", In::Nothing)), None],
        Kind::Encrypt0 => [Some(("ciphertext", In::Nothing)), None],
        Kind::Encrypt | Kind::Recipient => {
            let recipients = ("recipients", In::Several(Kind::Recipient));
            [Some(("ciphertext", In::Nothing)), Some(recipients)]
        }
        Kind::Mac | Kind::Mac0 => [Some(("payload", content)), Some(("tag", In::Nothing))],
        Kind::Untagged => [
            Some(("payload", content)),
            Some(("signature or tag", In::Nothing)),
        ],
    };
    match i {
        0 => Some(("protected", In::Headers)),
        1 => Some(("unprotected", In::Headers)),
        2 | 3 => last[i as usize - 2],
        4 if kind == Kind::Mac => Some(("recipients", In::Several(Kind::Recipient))),
        _ => None,
    }
}

/// The name of the integer label `label` in a map that is `of`.
pub fn label(of: In, label: i64) -> Option<&'static str> {
    Some(match (of, label) {
        (In::Headers, 1) => "alg",
        (In::Headers, 2) => "crit",
        (In::Headers, 3) => "content type",
        (In::Headers, 4) => "kid",
        (In::Headers, 5) => "IV",
        (In::Headers, 6) => "Partial IV",
        (In::Headers, 7) => "counter signature",
        (In::Headers, 9) => "CounterSignature0",
        (In::Headers, 10) => "kid context",
        (In::Headers, 11) => "Countersignature version 2",
        (In::Headers, 12) => "Countersignature0 version 2",
        (In::Headers, 13) => "kcwt",
        (In::Headers, 14) => "kccs",
        (In::Headers, 15) => "CWT Claims",
        (In::Headers, 16) => "typ",
        (In::Headers, 22) => "c5t",
        (In::Headers, 23) => "c5u",
        (In::Headers, 24) => "c5b",
        (In::Headers, 25) => "c5c",
        (In::Headers, 32) => "x5bag",
        (In::Headers, 33) => "x5chain",
        (In::Headers, 34) => "x5t",
        (In::Headers, 35) => "x5u",
        (In::Headers, 258) => "payload-hash-alg",
        (In::Headers, 259) => "preimage-content-type",
        (In::Headers, 260) => "payload-location",
        (In::Headers, 394) => "receipts",
        (In::Headers, 395) => "vds",
        (In::Headers, 396) => "vdp",
        (In::Key(_), 1) => "kty",
        (In::Key(_), 2) => "kid",
        (In::Key(_), 3) => "alg",
        (In::Key(_), 4) => "key_ops",
        (In::Key(_), 5) => "Base IV",
        (In::Key(1 | 2), -1) => "crv",
        (In::Key(1 | 2), -2) => "x",
        (In::Key(2), -3) => "y",
        (In::Key(1 | 2), -4) => "d",
        (In::Key(3), -1) => "n",
        (In::Key(3), -2) => "e",
        (In::Key(3), -3) => "d",
        (In::Key(3), -4) => "p",
        (In::Key(3), -5) => "q",
        (In::Key(3), -6) => "dP",
        (In::Key(3), -7) => "dQ",
        (In::Key(3), -8) => "qInv",
        (In::Key(4), -1) => "k",
        (In::Key(5 | 7), -1) => "pub",
        (In::Key(7), -2) => "priv",
        (In::Claims, 1) => "iss",
        (In::Claims, 2) => "sub",
        (In::Claims, 3) => "aud",
        (In::Claims, 4) => "exp",
        (In::Claims, 5) => "nbf",
        (In::Claims, 6) => "iat",
        (In::Claims, 7) => "cti",
        (In::Claims, 8) => "cnf",
        (In::Claims, 9) => "scope",
        (In::Claims, 10) => "Nonce",
        (In::Claims, 38) => "ace_profile",
        (In::Claims, 39) => "cnonce",
        (In::Claims, 40) => "exi",
        (In::Claims, 256) => "UEID",
        (In::Claims, 257) => "SUEIDs",
        (In::Claims, 258) => "Hardware OEM ID",
        (In::Claims, 259) => "Hardware Model",
        (In::Claims, 260) => "Hardware Version",
        (In::Claims, 261) => "Uptime",
        (In::Claims, 262) => "OEM Authorized Boot",
        (In::Claims, 263) => "Debug Status",
        (In::Claims, 264) => "Location",
        (In::Claims, 265) => "EAT Profile",
        (In::Claims, 266) => "Submodules Section",
        (In::Claims, 267) => "Boot Count",
        (In::Claims, 268) => "Boot Seed",
        (In::Claims, 269) => "DLOAs",
        (In::Claims, 270) => "Software Name",
        (In::Claims, 271) => "Software Version",
        (In::Claims, 272) => "Software Manifests",
        (In::Claims, 273) => "Measurements",
        (In::Claims, 274) => "Software Measurement Results",
        (In::Claims, 275) => "Intended Use",
        (In::Claims, 2394) => "psa-client-id",
        (In::Claims, 2395) => "psa-security-lifecycle",
        (In::Claims, 2396) => "psa-implementation-id",
        (In::Claims, 2398) => "psa-certification-reference",
        (In::Claims, 2399) => "psa-software-components",
        (In::Claims, 2400) => "psa-verification-service-indicator",
        _ => return None,
    })
}

/// What the value of the integer label `label`, in a map that is `of`, is.
pub fn value(of: In, label: i64) -> In {
    match (of, label) {
        (In::Headers, 15) => In::Claims,
        _ => In::Nothing,
    }
}

/// Whether the value of the claim `label` is a date in seconds since 1970.
pub fn is_date(of: In, label: i64) -> bool {
    of == In::Claims && (4..=6).contains(&label)
}

/// The name of the integer `value` under `label` in a map that is `of`.
pub fn value_name(of: In, label: i64, value: i64) -> Option<&'static str> {
    match (of, label) {
        (In::Headers, 1 | 258) | (In::Key(_), 3) => algorithm(value),
        (In::Key(_), 1) => key_type(value),
        (In::Key(1 | 2), -1) => curve(value),
        _ => None,
    }
}

/// The types of keys.
fn key_type(value: i64) -> Option<&'static str> {
    let names = [
        "OKP",
        "EC2",
        "RSA",
        "Symmetric",
        "HSS-LMS",
        "WalnutDSA",
        "AKP",
    ];
    names
        .get(usize::try_from(value).ok()?.checked_sub(1)?)
        .copied()
}

fn curve(value: i64) -> Option<&'static str> {
    Some(match value {
        1 => "P-256",
        2 => "P-384",
        3 => "P-521",
        4 => "X25519",
        5 => "X448",
        6 => "Ed25519",
        7 => "Ed448",
        8 => "secp256k1",
        256 => "brainpoolP256r1",
        257 => "brainpoolP320r1",
        258 => "brainpoolP384r1",
        259 => "brainpoolP512r1",
        _ => return None,
    })
}

fn algorithm(value: i64) -> Option<&'static str> {
    Some(match value {
        -65535 => "RS1",
        -65534 => "A128CTR",
        -65533 => "A192CTR",
        -65532 => "A256CTR",
        -65531 => "A128CBC",
        -65530 => "A192CBC",
        -65529 => "A256CBC",
        -268 => "ESB512",
        -267 => "ESB384",
        -266 => "ESB320",
        -265 => "ESB256",
        -260 => "WalnutDSA",
        -259 => "RS512",
        -258 => "RS384",
        -257 => "RS256",
        -53 => "Ed448",
        -52 => "ESP512",
        -51 => "ESP384",
        -50 => "ML-DSA-87",
        -49 => "ML-DSA-65",
        -48 => "ML-DSA-44",
        -47 => "ES256K",
        -46 => "HSS-LMS",
        -45 => "SHAKE256",
        -44 => "SHA-512",
        -43 => "SHA-384",
        -42 => "RSAES-OAEP w/ SHA-512",
        -41 => "RSAES-OAEP w/ SHA-256",
        -40 => "RSAES-OAEP w/ RFC 8017 default parameters",
        -39 => "PS512",
        -38 => "PS384",
        -37 => "PS256",
        -36 => "ES512",
        -35 => "ES384",
        -34 => "ECDH-SS + A256KW",
        -33 => "ECDH-SS + A192KW",
        -32 => "ECDH-SS + A128KW",
        -31 => "ECDH-ES + A256KW",
        -30 => "ECDH-ES + A192KW",
        -29 => "ECDH-ES + A128KW",
        -28 => "ECDH-SS + HKDF-512",
        -27 => "ECDH-SS + HKDF-256",
        -26 => "ECDH-ES + HKDF-512",
        -25 => "ECDH-ES + HKDF-256",
        -19 => "Ed25519",
        -18 => "SHAKE128",
        -17 => "SHA-512/256",
        -16 => "SHA-256",
        -15 => "SHA-256/64",
        -14 => "SHA-1",
        -13 => "direct+HKDF-AES-256",
        -12 => "direct+HKDF-AES-128",
        -11 => "direct+HKDF-SHA-512",
        -10 => "direct+HKDF-SHA-256",
        -9 => "ESP256",
        -8 => "EdDSA",
        -7 => "ES256",
        -6 => "direct",
        -5 => "A256KW",
        -4 => "A192KW",
        -3 => "A128KW",
        1 => "A128GCM",
        2 => "A192GCM",
        3 => "A256GCM",
        4 => "HMAC 256/64",
        5 => "HMAC 256/256",
        6 => "HMAC 384/384",
        7 => "HMAC 512/512",
        10 => "AES-CCM-16-64-128",
        11 => "AES-CCM-16-64-256",
        12 => "AES-CCM-64-64-128",
        13 => "AES-CCM-64-64-256",
        14 => "AES-MAC 128/64",
        15 => "AES-MAC 256/64",
        24 => "ChaCha20/Poly1305",
        25 => "AES-MAC 128/128",
        26 => "AES-MAC 256/128",
        30 => "AES-CCM-16-128-128",
        31 => "AES-CCM-16-128-256",
        32 => "AES-CCM-64-128-128",
        33 => "AES-CCM-64-128-256",
        34 => "IV-GENERATION",
        _ => return None,
    })
}
