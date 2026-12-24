# ada-hex

Shows what a binary file holds: a certificate, a key or a COSE message as a tree of its items, and every
byte as hex under it, colored by what it is. It is the hex view of
[ada](https://github.com/junkdog/ada-md), the terminal viewer, and prints the same view alone.

```zsh
cargo install ada-hex                 # ada's release archives have it too, beside ada
```

```zsh
ada cert.der                          # in ada: the tree and the hex linked both ways
ada-hex cert.pem                      # alone, in the terminal's colors
openssl x509 -in cert.pem -outform der | ada-hex
ada-hex -f hex --color always firmware.bin | less -R      # hex alone, its colors kept in a pipe
ada-hex -s 0x800000 -n 4096 firmware.bin                  # 4 KB from an offset on
ada-hex --view -s 0x800000 firmware.bin | ada             # past the first 8 MB or so that ada shows
```

- **ASN.1**, DER and BER: certificates, requests, CRLs, keys, PKCS#7 and PKCS#12, with the names of 6,200
  object identifiers, and what `OCTET STRING`s and `BIT STRING`s hold. An identifier without a name shows the
  nearest one above it that has one, such as which of 66,000 organizations owns its enterprise number:
  `1.3.6.1.4.1.311.99999  under Microsoft`. What breaks the rules is marked: `✗ no valid value` on a February 31.
- **CBOR** and **COSE**: header parameters, algorithms, keys and CWT claims by name, and what byte strings hold.
  Messages and claims are told by their shape where no tag says what they are; `-f cwt` reads any CBOR as a CWT.
- **PEM**, whatever text is around it, and base64 and hex of any of these, in UTF-16 too: decoded first, and the
  title says from what (`CBOR in hex`). A broken block shows as
  far as it can be read, with the line it breaks at; one that isn't ASN.1 (an OpenSSH key, an SSH signature) or
  is encrypted, as hex under its label. With the format named (`-f asn1`, `-f cbor`, `-f cwt`), base64 and hex
  that are cut or broken show as far as they go too.
- **Anything else** as hex, colored by the kind of byte.

Up to 1 MB of input shows as a tree; more is hex alone. It shows what is there and verifies none of it: no
signature, no chain, no expiry. ada finds `ada-hex` beside its own binary, or else on `$PATH`.

## The library

The crate's library is ada's: the format of a view, which `ada-hex --view` writes and ada reads (`view`), and
what writes one (`show`). It **follows no semver** and may change in any release, so a crate that uses it pins an
exact version (`ada-hex = "=X.Y.Z"`). The command line is what is meant to be used.

## Licenses

MIT. The object identifiers' names are Peter Gutmann's, from
[dumpasn1](https://github.com/cryptlib/dumpasn1), then those of [IANA](https://www.iana.org/protocols)'s
registries, [OpenSSL](https://github.com/openssl/openssl) and [OpenLDAP](https://www.openldap.org). `NOTICE` has
their licenses. MSRV 1.95.
