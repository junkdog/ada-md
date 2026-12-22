//! COSE's names (RFC 9052, RFC 9053, RFC 8392; IANA's COSE and CWT registries as of 2026-12-22, without their
//! temporary entries): what a message's parts are, and what a map's integer labels and some of their values stand
//! for.

use ada_tlv::cbor::Head;

/// What an item is a part of, which says what its children are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum In {
    #[default]
    Nothing,
    /// A message of the kind of a tag, an array.
    Message(Kind),
    /// Several of the kind: signatures, recipients.
    Several(Kind),
    /// One of the kind, or an array of them: a header's countersignatures.
    OneOrMore(Kind),
    /// The byte string of the protected header, or its map, or the unprotected one.
    Headers,
    /// What a message signs or authenticates, claims if it looks like them.
    Payload,
    /// A key of a type, or the array of an RSA key's further primes.
    Key(u64),
    /// A CWT, in a message or as claims.
    Token,
    Claims,
    /// The claim `cnf`: how the token's holder shows that it is theirs.
    Confirmation,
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
    /// `COSE_Sign1` or `COSE_Mac0`: an array of four without the tag or the algorithm that would tell.
    Untagged,
}

/// What an algorithm of a message does with its content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Does {
    Sign,
    Mac,
    Encrypt,
}

/// What the algorithm `value` does; `None` for a recipient's, which are of keys, and for hashes.
pub fn does(value: i64) -> Option<Does> {
    Some(match value {
        -65535 | -268..=-265 | -260..=-257 | -53..=-46 | -39..=-35 | -19 | -9..=-7 => Does::Sign,
        4..=7 | 14 | 15 | 25 | 26 => Does::Mac,
        -65534..=-65529 | 1..=3 | 10..=13 | 24 | 30..=33 => Does::Encrypt,
        _ => return None,
    })
}

/// The kind of message a tag says.
pub fn message(tag: u64) -> Option<Kind> {
    Some(match tag {
        16 => Kind::Encrypt0,
        17 => Kind::Mac0,
        18 => Kind::Sign1,
        // a countersignature is a signature by itself (RFC 9338)
        19 => Kind::Signature,
        96 => Kind::Encrypt,
        97 => Kind::Mac,
        98 => Kind::Sign,
        _ => return None,
    })
}

/// The name of part `i` of a message, and what the part is.
pub fn part(kind: Kind, i: u32, token: bool) -> Option<(&'static str, In)> {
    let content = if token { In::Claims } else { In::Payload };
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
        (In::Headers, 256) => "CUPHNonce",
        (In::Headers, 257) => "CUPHOwnerPubKey",
        (In::Headers, 258) => "payload-hash-alg",
        (In::Headers, 259) => "preimage-content-type",
        (In::Headers, 260) => "payload-location",
        (In::Headers, 261) => "x5ts",
        (In::Headers, 262) => "srCms",
        (In::Headers, 263) => "sigPl",
        (In::Headers, 264) => "srAts",
        (In::Headers, 265) => "adoTst",
        (In::Headers, 266) => "sigPId",
        (In::Headers, 267) => "sigD",
        (In::Headers, 268) => "uHeaders",
        (In::Headers, 269) => "3161-ttc",
        (In::Headers, 270) => "3161-ctt",
        (In::Headers, 394) => "receipts",
        (In::Headers, 395) => "vds",
        (In::Headers, 396) => "vdp",
        // the header algorithm parameters: each label is of one parameter, whatever the algorithm
        (In::Headers, -1) => "ephemeral key",
        (In::Headers, -2) => "static key",
        (In::Headers, -3) => "static key id",
        (In::Headers, -20) => "salt",
        (In::Headers, -21) => "PartyU identity",
        (In::Headers, -22) => "PartyU nonce",
        (In::Headers, -23) => "PartyU other",
        (In::Headers, -24) => "PartyV identity",
        (In::Headers, -25) => "PartyV nonce",
        (In::Headers, -26) => "PartyV other",
        (In::Headers, -27) => "x5t-sender",
        (In::Headers, -28) => "x5u-sender",
        (In::Headers, -29) => "x5chain-sender",
        (In::Headers, -30) => "c5c-sender",
        (In::Headers, -31) => "c5t-sender",
        (In::Headers, -32) => "c5u-sender",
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
        (In::Key(3), -9) => "other",
        (In::Key(3), -10) => "r_i",
        (In::Key(3), -11) => "d_i",
        (In::Key(3), -12) => "t_i",
        (In::Key(4), -1) => "k",
        (In::Key(5 | 7), -1) => "pub",
        (In::Key(6), -1) => "N",
        (In::Key(6), -2) => "q",
        (In::Key(6), -3) => "t-values",
        (In::Key(6), -4) => "matrix 1",
        (In::Key(6), -5) => "permutation 1",
        (In::Key(6), -6) => "matrix 2",
        (In::Key(7), -2) => "priv",
        (In::Confirmation, 1) => "COSE_Key",
        (In::Confirmation, 2) => "Encrypted_COSE_Key",
        (In::Confirmation, 3) => "kid",
        (In::Confirmation, 4) => "osc",
        (In::Confirmation, 5) => "ckt",
        (In::Confirmation, 323) => "jkt",
        (In::Claims, -261) => "globalplatform_component",
        (In::Claims, -260) => "hcert",
        (In::Claims, -259) => "EUPHNonce",
        (In::Claims, -258) => "EATMAROEPrefix",
        (In::Claims, -257) => "EAT-FDO",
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
        (In::Claims, 169) => "identity-data",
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
        (In::Claims, 282) => "geohash",
        (In::Claims, 299) => "cmw",
        (In::Claims, 300) => "wmver",
        (In::Claims, 301) => "wmvnd",
        (In::Claims, 302) => "wmpatlen",
        (In::Claims, 303) => "wmsegduration",
        (In::Claims, 304) => "wmpattern",
        (In::Claims, 305) => "wmid",
        (In::Claims, 306) => "wmopid",
        (In::Claims, 307) => "wmkeyver",
        (In::Claims, 308) => "catreplay",
        (In::Claims, 309) => "catpor",
        (In::Claims, 310) => "catv",
        (In::Claims, 311) => "catnip",
        (In::Claims, 312) => "catu",
        (In::Claims, 313) => "catm",
        (In::Claims, 314) => "catalpn",
        (In::Claims, 315) => "cath",
        (In::Claims, 316) => "catgeoiso3166",
        (In::Claims, 317) => "catgeocoord",
        (In::Claims, 318) => "catgeoalt",
        (In::Claims, 319) => "cattpk",
        (In::Claims, 320) => "catifdata",
        (In::Claims, 321) => "catdpop",
        (In::Claims, 322) => "catif",
        (In::Claims, 323) => "catr",
        (In::Claims, 2394) => "psa-client-id",
        (In::Claims, 2395) => "psa-security-lifecycle",
        (In::Claims, 2396) => "psa-implementation-id",
        (In::Claims, 2398) => "psa-certification-reference",
        (In::Claims, 2399) => "psa-software-components",
        (In::Claims, 2400) => "psa-verification-service-indicator",
        (In::Claims, 65533) => "status_list",
        (In::Claims, 65534) => "ttl",
        (In::Claims, 65535) => "status",
        _ => return None,
    })
}

/// What the value of the integer label `label`, in a map that is `of`, is.
pub fn value(of: In, label: i64) -> In {
    match (of, label) {
        (In::Headers, 7 | 11) => In::OneOrMore(Kind::Signature),
        (In::Headers, 13) => In::Token,
        (In::Headers, 14 | 15) => In::Claims,
        (In::Claims, 8) => In::Confirmation,
        (In::Key(3), -9) => In::Key(3),
        _ => In::Nothing,
    }
}

/// Whether `value` under the integer label `label` may be the claim with that label, by its type; `None` for a
/// label that no claim is known by.
pub fn is_claim(label: i64, value: Head) -> Option<bool> {
    use Head::{Array, Bytes, Float, Map, Text, Uint};
    match (label, value) {
        (1 | 2, Text(_))
        | (3, Text(_) | Array(_))
        | (4..=6, Uint(_) | Float(_))
        | (7, Bytes(_))
        | (8, Map(_))
        | (9, Bytes(_) | Text(_))
        | (10, Bytes(_) | Array(_)) => Some(true),
        // no claim has a label from -256 to 0, which other maps do (SenML's)
        (-256..=10, _) => Some(false),
        _ => self::label(In::Claims, label).map(|_| true),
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
        -264 => "KT256",
        -263 => "KT128",
        -262 => "TurboSHAKE256",
        -261 => "TurboSHAKE128",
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
