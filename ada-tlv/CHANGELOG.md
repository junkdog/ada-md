# Changelog

The important changes in each release of ada-tlv, newest first. ada-tlv is versioned with
[ada](https://github.com/junkdog/ada-md) and released with it; ada's own changes are in its
[changelog](https://github.com/junkdog/ada-md/blob/main/CHANGELOG.md). It follows no semver: the API may change in any
release.

## [1.6.0](https://github.com/junkdog/ada-md/compare/v1.5.0..v1.6.0) (unreleased)

Broken PEM, times and decimal numbers are no longer taken for whole. The API is unchanged.

### Fixes

- `pem`: a line such as `=njUN` is a checksum only in `PGP` blocks; in others the block is broken there.
- `pem::blocks` reads a block with blanks after its byte order mark, as `pem::starts_der` already said it would.
- `asn1::time` returns `None` for a time zone past 23 hours or 59 minutes.
- `asn1::broken` reports a `GeneralizedTime` over 40 bytes that isn't a time.
- `asn1::broken` reports a decimal `REAL` that isn't a number.
- `Format::of_start`, given all of a file, answers as `Format::of_file` does.

## [1.5.0](https://github.com/junkdog/ada-md/compare/v1.4.0..v1.5.0) (2026-12-25)

The first release: the decoders of ada's hex view as a library of their own, with no dependencies.

- `Format::read` gives ASN.1 (DER, BER) or CBOR as a flat list of items, each with its depth and place in the bytes.
- Cut or broken input gives the items before the error, and the error with its place.
- `Format::detect` and its siblings tell a format by a file's bytes and extension.
- `asn1` and `cbor` read tags, heads and values; `pem`, `base64`, `hex` and `utf16` read the texts they are kept in.
