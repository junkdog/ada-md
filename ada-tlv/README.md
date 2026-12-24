# ada-tlv

Reads ASN.1 (DER and BER) and CBOR for a viewer: every item with its place in the bytes, as far as
the input can be read. The decoders of [ada](https://github.com/junkdog/ada-md)'s hex view, `ada-hex`.
No dependencies, no `unsafe`.

```rust
use ada_tlv::Format;

let der = [0x30, 0x06, 0x02, 0x01, 0x05, 0x04, 0x01, 0xff];
assert_eq!(Format::detect(&der), Some(Format::Asn1));
let tree = Format::Asn1.read(&der);
assert!(tree.error.is_none());
for item in &tree.items {
    let indent = "  ".repeat(item.depth.into());
    println!("{:4} {indent}{:?} {:02x?}", item.start, item.what, &der[item.content()]);
}
```

- **Flat:** the items are in the order they are written, each with its depth, so a tree is shown by
  walking a slice.
- **As far as it goes:** a cut or broken input gives the items before the error, and the error with its
  place.
- **What strings hold:** DER in an `OCTET STRING` or a `BIT STRING`, and CBOR or a certificate in a byte
  string, are read as the string's children, when all of the string is one such item. Bytes that are a value
  aren't tried: a bignum's, a UUID's or an address's, by CBOR's tag, and a part of a CBOR string in parts.
- **Bounded:** 64 levels, time in the input's length, no allocation by a length the input only claims.

**To look at, not to trust:** it reads BER where DER is asked for, checks no signature and knows no
certificate's fields. To verify or parse certificates, use a crate made for that.

## What is in it

- `Format` is the way in: `read` gives a `Tree` of `Item`s, and `detect` and its siblings tell a format by a
  file's bytes and extension.
- `asn1` and `cbor` have what an item's tag or head says; `asn1` reads the values of the universal types too.
- `pem`, `base64` and `hex` read the texts such bytes are kept as, and `utf16` the text of Windows' tools.

## Stability

It is made for ada and `ada-hex`, released with them under one version, and **follows no semver**: its API
may change in any release. Pin an exact version (`ada-tlv = "=X.Y.Z"`) to use it. The library of ada's with a
stable API is [ada-parse](https://crates.io/crates/ada-parse).

MSRV 1.95. MIT licensed.
