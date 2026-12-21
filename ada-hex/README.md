# ada-hex

Shows what a binary file holds: a certificate, a key or a COSE message as a tree of its items, and every
byte as hex under it, colored by what it is. It is the hex view of
[ada](https://github.com/junkdog/ada-md), the terminal viewer, and prints the same view alone.

```zsh
ada cert.der                          # in ada: the tree and the hex linked both ways
ada-hex cert.pem                      # alone, in the terminal's colors
openssl x509 -in cert.pem -outform der | ada-hex
ada-hex -f hex firmware.bin | less -R # hex alone
```

- **ASN.1**, DER and BER: certificates, requests, CRLs, keys, PKCS#7 and PKCS#12, with the names of 2,900
  object identifiers, and what `OCTET STRING`s and `BIT STRING`s hold.
- **CBOR** and **COSE**: header parameters, algorithms, keys and CWT claims by name, and what byte strings hold.
- **PEM**, base64 and hex text of either: decoded first.
- **Anything else** as hex, colored by the kind of byte.

ada finds `ada-hex` beside its own binary, or else on `$PATH`.

The object identifiers' names are Peter Gutmann's, from
[dumpasn1](https://github.com/cryptlib/dumpasn1) (see `NOTICE`).
