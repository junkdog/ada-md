# Changelog

The important changes in each release of ada-hex, newest first. ada-hex is versioned with
[ada](https://github.com/junkdog/ada-md) and released with it; ada's own changes are in its
[changelog](https://github.com/junkdog/ada-md/blob/main/CHANGELOG.md). This one is about the command line: the library
is ada's and may change in any release.

## [1.6.0](https://github.com/junkdog/ada-md/compare/v1.5.0..v1.6.0) (unreleased)

Broken input that showed as whole is now marked where it breaks.

### Fixes

- A PEM block with a stray line such as `=njUN` before its end is marked as broken.
- PEM with blanks after its byte order mark opens as a tree, not as hex.
- Times with an impossible time zone (`+0160`), and long ones that aren't times, are marked `✗ no valid value`.
- So are decimal `REAL`s that aren't numbers (`+-1`).
- With `-f`, hex cut inside a `\x` or `0x` shows the bytes before the cut.
- `--help` says where offsets count from after `--skip`.

## [1.5.0](https://github.com/junkdog/ada-md/compare/v1.4.0..v1.5.0) (2026-12-25)

The first release: ada's view of binary files, and a hex dumper alone.

- ASN.1 (certificates, keys, PKCS#7, PKCS#12) as a tree, with the names of 6,200 object identifiers.
- CBOR and COSE as a tree, with header parameters, algorithms, keys and CWT claims by name.
- PEM, base64 and hex of these are decoded first.
- Anything else as hex, colored by the kind of byte.
- `-f` names the format; `-s` and `-n` read a part of a file.
