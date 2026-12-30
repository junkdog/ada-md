# Encoded data

One certificate in the forms it comes in, CBOR, and text with encoded data in it, to try ada's views of them on.
With `ada-hex` installed (`cargo install --locked ada-hex`), the files of the first table open as a tree of what
they hold, with their bytes as hex under it, from their names or on stdin: `ada cert.b64`, `ada < cert.b64`.
`ada -l txt cert.b64` shows the text.

| File | What it is | Told by |
|---|---|---|
| `cert.der` | a certificate, as bytes | its first bytes |
| `cert.pem` | the same, as PEM | its first line |
| `cert.b64` | the same, as base64 | all of it |
| `cert.hex` | the same, as hex | all of it |
| `cert.pem.b64` | the PEM as base64, as a Kubernetes secret has it | all of it |
| `cert-text` | what `openssl x509 -text` writes: the certificate as text, then as PEM | a block of PEM, in text of no other type |
| `bundle.pem` | two certificates with a comment over each | its name, and a block of PEM |
| `request.pem` | the request the certificate was made for | its first line |
| `public-key.pem` | the certificate's key | its first line |
| `sign1.cose` | a signed COSE message (RFC 9052, appendix C.2.1) | its first bytes |
| `sign1.hex` | the same, as hex | all of it |
| `claims.cbor` | a CWT's claims, a CBOR map (RFC 8392, appendix A.1) | its first bytes |

These three open as the text they are. `a` labels the encoded data in them; a label's letter, then `Enter`, shows it
decoded. [`unpack.md`](../unpack.md) has a sample of every kind of value `a` finds.

| File | What is in it |
|---|---|
| `token.jwt` | a JSON web token: its header and payload show as JSON |
| `feeder.log` | JSON, a JWT, and base64 and hex of text, JSON, CBOR, a key and a digest |
| `secret.yaml` | a Kubernetes secret: its certificate is base64 of PEM |

## How they were made

The keys were thrown away, and nothing trusts the certificates, which are valid until 2126. With a new key for each of the
two, `ca.key` and `site.key` (`openssl ecparam -name prime256v1 -genkey -noout`):

```zsh
dates=(-not_before 20260101000000Z -not_after 21260101000000Z)
openssl req -x509 -key ca.key -subj "/O=Ada's kennel/CN=Kennel root" $dates -out ca.pem
openssl req -new -key site.key -subj "/O=Ada's kennel/CN=ada.example" \
  -addext "subjectAltName=DNS:ada.example,DNS:*.ada.example,IP:192.0.2.1" \
  -addext "extendedKeyUsage=serverAuth,clientAuth" -addext "keyUsage=critical,digitalSignature" -out request.pem
openssl x509 -req -in request.pem -CA ca.pem -CAkey ca.key -set_serial 0x0ada00000000000000000001 \
  $dates -copy_extensions copy -out cert.pem
openssl x509 -in cert.pem -outform der -out cert.der
base64 -w 64 cert.der > cert.b64
xxd -p -c 32 cert.der > cert.hex
base64 -w 64 cert.pem > cert.pem.b64
openssl x509 -in cert.pem -text > cert-text
openssl pkey -in site.key -pubout -out public-key.pem
```

`bundle.pem` is `ca.pem` and `cert.pem`, and the token is the one jwt.io shows.
