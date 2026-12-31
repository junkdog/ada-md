# What `a` unpacks

One sample of each kind of data `a` finds in a text, so you can try them all in one place (`ada examples/unpack.md`). Press `a`: each value on screen gets a label. Type a label's letter for its menu, and `Enter` for the first action, most often a view of what the value holds. `Backspace` comes back here. A click on a value opens the same menu.

The line over each sample is the title its menu has. ASN.1, CBOR and plain bytes are shown by `ada-hex` (`cargo install --locked ada-hex`); everything else needs only ada.

## JSON

In a log's line, shown pretty-printed.

**Menu:** `JSON · 91 B`

```log
2026-12-30T07:00:01Z INFO  feeder: config {"bowl":"steel","portions":[40,40,25],"owner":{"name":"Adrian","away":false},"refill":true}
```

Escaped inside a string, as logs often hold it.

**Menu:** `JSON in a string · 61 B`

```log
2026-12-30T07:00:02Z DEBUG http: status=200 body="{\"cat\":\"Ada\",\"treats\":3,\"at\":[\"sofa\",\"garden\"]}"
```

In a paragraph, as here:

**Menu:** `JSON · 31 B`

The feeder answered {"portion": 25, "left": "none"} and went back to sleep.

## Almost JSON

What programs print of their own values, and object literals: shown a key a line, everything in them as it was written. From 40 bytes and two keys on.

As Rust's `{:?}` prints a struct.

**Menu:** `object · 113 B`

```log
2026-12-30T07:00:07Z DEBUG feeder: state=Feeder { bowl: "steel", portions: [40, 40, 25], owner: Some(Owner { name: "Adrian", away: false }), next: 5400s }
```

As Python prints a dict.

**Menu:** `object · 85 B`

```log
2026-12-30 07:00:08 INFO feeder: got {'bowl': 'steel', 'portions': [40, 40, 25], 'at': datetime.time(7, 0), 'owner': None}
```

As Java prints an object, its strings without quotes.

**Menu:** `object · 87 B`

```log
07:00:09.120 INFO  [main] Feeder - fed Feeding{bowl=steel, portion=40, on=Wed, 30 Dec 2026, by=Owner[name=Adrian, away=false]}
```

As Kotlin prints a data class, and Lombok a class of Java's.

**Menu:** `object · 87 B`

```log
07:00:09.121 INFO  [main] Feeder - fed Feeding(bowl=steel, portion=40, on=Wed, 30 Dec 2026, by=Owner(name=Adrian, away=false))
```

As Commons Lang's `ToStringBuilder` prints an object, its hash after its type.

**Menu:** `object · 92 B`

```log
07:00:09.122 INFO  [main] Feeder - fed com.ada.Feeding@1b6d3586[bowl=steel,portion=40,owner=Owner@5e91993f[name=Adrian,away=false]]
```

An object of JavaScript's, minified.

**Menu:** `object · 84 B`

```js
const feeder = {bowl:"steel",portions:[40,40,25],owner:{name:"Adrian",away:!1},onEmpty:()=>meow(3)};
```

## Minified JavaScript and CSS

Shown with a statement a line, in a file or a fence that says which of the two it is. Only line breaks and indents are added. All of it is one value: what is inside has labels in the view.

**Menu:** `JavaScript · 245 B`

```js
function feed(t,e){for(var n=0;n<t.length;n++){if(t[n].full)continue;t[n].fill(e);log(`fed ${t[n].name}; ${e} g`)}return t}var bowls=[{name:"Ada",full:!1},{name:"Neko",full:!0}],portion=40;feed(bowls,portion);setTimeout(()=>feed(bowls,25),36e5);
```

**Menu:** `CSS · 216 B`

```css
.bowl,.dish{color:#3c3836;background:url(steel.png);border-radius:50%}.bowl:hover{transform:rotate(3deg);transition:transform .2s,color .1s}@media (max-width:600px){.bowl{width:100%;margin:0 auto}.dish{display:none}}
```

## XML

Shown an element a line, from 80 bytes and three elements on; one with text in it stays as it is. A long tag has an attribute a line, as the envelope's here.

**Menu:** `XML · 281 B`

```log
2026-12-31T07:00:10Z DEBUG soap: sent <soap:Envelope xmlns:soap="http://schemas.xmlsoap.org/soap/envelope/" xmlns:f="https://ada.example/feeder"><soap:Header/><soap:Body><f:Feed bowl="steel"><f:Cat>Ada</f:Cat><f:Portion unit="g">40</f:Portion><f:Note>not <b>before</b> 7:00</f:Note></f:Feed></soap:Body></soap:Envelope> in 12 ms
```

A file or a fence of XML on a few long lines is one value, as minified code is: what is inside has labels in the view.

**Menu:** `XML · 517 B`

```svg
<?xml version="1.0"?>
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 52 24"><title>Bowls</title><g fill="#b57614"><circle cx="6" cy="6" r="2"/><circle cx="14" cy="6" r="2"/><circle cx="22" cy="6" r="2"/><circle cx="30" cy="6" r="2"/><circle cx="38" cy="6" r="2"/><circle cx="46" cy="6" r="2"/></g>
<g fill="#3c3836"><circle cx="6" cy="16" r="2"/><circle cx="14" cy="16" r="2"/><circle cx="22" cy="16" r="2"/><circle cx="30" cy="16" r="2"/><circle cx="38" cy="16" r="2"/><circle cx="46" cy="16" r="2"/></g></svg>
```

Escaped inside a string, `<` as `\u003c` too, as Go writes it.

**Menu:** `XML in a string · 124 B`

```log
2026-12-31T07:00:11Z DEBUG http: status=200 body="<?xml version=\"1.0\"?>\n<fed at=\"07:00\">\n<cat>Ada</cat>\n<portion unit=\"g\">40</portion>\n<left>none</left>\n</fed>\n"
```

## Strings of several lines

A stack trace, SQL or a script in a log, its line ends escaped: shown as the lines it holds. Two lines or fewer are left as they are.

**Menu:** `text in a string · 75 B`

```log
2026-12-30T07:00:06Z ERROR feeder: trace="BowlError: empty\n\tat Bowl.fill(Bowl.java:7)\n\tat Feeder.run(Feeder.java:31)\n"
```

## Percent-encoded

A query or a form's fields, shown a parameter a line, JSON in one pretty-printed.

**Menu:** `percent-encoded · query, 49 B`

```http
GET /search?q=caf%C3%A9%20for%20cats&near=%7B%22port%22%3Atrue%2C%22km%22%3A2%7D&page=2 HTTP/1.1
```

A path, or a value alone.

**Menu:** `percent-encoded · text, 36 B`

```text
https://ada.example/men%C3%BC/t%C3%A5rta.pdf
```

**Menu:** `percent-encoded · JSON, 29 B`

```text
ctx=%7B%22bowl%22%3A%22steel%22%2C%22portion%22%3A40%7D
```

## Base64

Of JSON, as a Kubernetes secret has it.

**Menu:** `base64 · JSON, 47 B`

```yaml
settings.json: eyJjYXQiOiJBZGEiLCJ0cmVhdHMiOjMsImF0IjpbInNvZmEiLCJnYXJkZW4iXX0=
```

Of text.

**Menu:** `base64 · text, 24 B`

```yaml
note: RmV0Y2hlZCB0aGUgYmFsbCwgdHdpY2Uu
```

In the alphabet for URLs, `-` and `_` in place of `+` and `/`, without its padding.

**Menu:** `base64 · text, 46 B`

```http
GET /go/aHR0cHM6Ly9hZGEuZXhhbXBsZS9rZW5uZWw_Ym93bD1zdGVlbCZ4PX5-fj8_Pw HTTP/1.1
```

In a query, its padding percent-encoded.

**Menu:** `base64 · JSON, 29 B`

```http
GET /callback?state=eyJib3dsIjoic3RlZWwiLCJwb3J0aW9uIjo0MH0%3D&code=7 HTTP/1.1
```

Of UTF-16, as PowerShell takes its commands.

**Menu:** `base64 · text, 46 B`

```batch
powershell -enc RwBlAHQALQBDAGgAaQBsAGQASQB0AGUAbQAgAEMAOgBcAEsAZQBuAG4AZQBsAA==
```

In a `data:` URL, here an SVG image, shown as the XML it is.

**Menu:** `base64 · XML, 96 B`

```css
background: url(data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSI4IiBoZWlnaHQ9IjgiPjxjaXJjbGUgY3g9IjQiIGN5PSI0IiByPSIzIi8+PC9zdmc+);
```

Of a PNG, a JPEG or a GIF, shown as the image it is; `Enter` there opens it in the system's viewer. This one is Ada, 128 pixels square, mid-yawn. Where the terminal shows no images, or with `--no-images`, `ada-hex` shows its bytes.

**Menu:** `base64 · JPEG, 3 KB`

```yaml
name: Ada
photo: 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
```

Of ASN.1, a public key: a tree of its items, with their bytes under it.

**Menu:** `base64 · ASN.1, 91 B`

```log
2026-12-30T07:00:03Z DEBUG tls: key=MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEHOYpSN5xulMYtSEUw/7jgJcHU2Sj7CBtkIdmr9CD5xjW7Xi2ER9/+ETB5wXtY8pGlmuVvyGSdedfvZNTIJKEFA==
```

Of CBOR, a web token's claims (RFC 8392, appendix A.1).

**Menu:** `base64 · CBOR, 80 B`

```log
2026-12-30T07:00:04Z DEBUG auth: claims=pwF1Y29hcDovL2FzLmV4YW1wbGUuY29tAmVlcmlrdwN4GGNvYXA6Ly9saWdodC5leGFtcGxlLmNvbQQaVhKusAUaVhDZ8AYaVhDZ8AdCC3E=
```

Of PEM, which is base64 twice over: view the key, or the PEM as text.

**Menu:** `base64 · PEM, 178 B`

```yaml
tls.pub: LS0tLS1CRUdJTiBQVUJMSUMgS0VZLS0tLS0KTUZrd0V3WUhLb1pJemowQ0FRWUlLb1pJemowREFRY0RRZ0FFSE9ZcFNONXh1bE1ZdFNFVXcvN2pnSmNIVTJTago3Q0J0a0lkbXI5Q0Q1eGpXN1hpMkVSOS8rRVRCNXdYdFk4cEdsbXVWdnlHU2RlZGZ2Wk5USUpLRUZBPT0KLS0tLS1FTkQgUFVCTElDIEtFWS0tLS0tCg==
```

## Hex

From 8 bytes on, whatever it holds. Here a digest.

**Menu:** `hex · 32 B`

```text
sha256:99a563ab2f6e21e96998f9fddd2a2bab82b70ac019579502b8d7fc0032ff62bb
```

Of text.

**Menu:** `hex · text, 22 B`

```text
payload=7472656174733a20332c20626f776c3a20737465656c
```

Of CBOR, a signed COSE message (RFC 9052, appendix C.2.1).

**Menu:** `hex · CBOR, 98 B`

```text
cose d28443a10126a10442313154546869732069732074686520636f6e74656e742e58408eb33e4ca31d1c465ab05aac34cc6b23d58fef5c083106c4d25a91aef0b0117e2af9a291aa32e14ab834dc56ed2a223444547e01f11d3b0916e5a4c345cacb36
```

A byte at a time, as a fingerprint is written.

**Menu:** `hex · 32 B`

```text
sha256 Fingerprint=1D:5A:F6:BC:24:FC:C7:5F:28:B7:51:29:2A:33:26:3D:BB:13:3A:F1:4C:F3:BA:E5:F9:60:7C:7D:05:9E:72:B4
```

The same 21 bytes of ASN.1 in five forms: apart, as `xxd` prints them, in C, in a string of escapes, and as Python prints bytes.

**Menu:** `hex · ASN.1, 21 B`

```text
rx 30 13 02 01 07 0c 03 41 64 61 06 09 60 86 48 01 65 03 04 02 01
```

**Menu:** `hex · ASN.1, 21 B`

```text
00000000: 3013 0201 070c 0341 6461 0609 6086 4801 6503 0402 01  0......Ada..`.H.e....
```

**Menu:** `hex · ASN.1, 21 B`

```c
uint8_t der[] = {0x30, 0x13, 0x02, 0x01, 0x07, 0x0c, 0x03, 0x41, 0x64, 0x61, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01};
```

**Menu:** `hex · ASN.1, 21 B`

```bash
printf '\x30\x13\x02\x01\x07\x0c\x03\x41\x64\x61\x06\x09\x60\x86\x48\x01\x65\x03\x04\x02\x01' > ada.der
```

**Menu:** `hex · ASN.1, 21 B`

```python
der = b'0\x13\x02\x01\x07\x0c\x03Ada\x06\t`\x86H\x01e\x03\x04\x02\x01'
```

## Compressed

Base64 or hex of gzip or zlib is shown as what comes out of it, here JSON.

**Menu:** `base64 of gzip · JSON, 201 B`

```yaml
release: H4sIAAAAAAACA12OzQoCMQyEX6XkXET8ufQBfAnxUO0UCzVZ2qzLsuy7m9WbkEtmJvNlIY4vUKAMJDTy9EbrRZjC0VPhLBQW6hp17JZKGKrMSJZjUWzSpdTq9AnXFajuLpOtU3nARZfi7F3k9O8L/xTJ0TGMuKPVyLGOW+VCW8iqvxeGGqSpvWTW9bT3NofzzVNDNjQFbSPW9QON9bylyQAAAA==
```

The same as a Kubernetes secret has a release of Helm's, in base64 once more.

**Menu:** `base64 of base64 of gzip · JSON, 201 B`

```yaml
release: SDRzSUFBQUFBQUFDQTEyT3pRb0NNUXlFWDZYa1hFVDh1ZlFCZkFueFVPMFVDelZaMnF6THN1eTdtOVdia0V0bUp2TmxJWTR2VUtBTUpEVHk5RWJyUlpqQzBWUGhMQlFXNmhwMTdKWktHS3JNU0paalVXelNwZFRxOUFuWEZhanVMcE90VTNuQVJaZmk3RjNrOU84TC94VEowVEdNdUtQVnlMR09XK1ZDVzhpcXZ4ZUdHcVNwdldUVzliVDNOb2Z6elZORE5qUUZiU1BXOVFPTjlieWx5UUFBQUE9PQ==
```

A SAML request in a URL, which is compressed with no header to tell it by: found when it holds XML.

**Menu:** `base64 of deflate · XML, 293 B`

```http
GET /sso?SAMLRequest=fZDNCsJADIRfpey9dq2oENqC4EXQi4oHLxLaQAvdHzcp%2BPiuFaVePGbmm2RIwWh6D5tBWnuk%2B0AsycP0lmE0SjUECw65Y7BoiEFqOG0Oe8hnGnxw4mrXq0nkfwKZKUjnrEp221LdsMG1Si4UOGqlikg0mAfaWRa0EiWdr9J5ni70Wa9Ba9DLq0q2sWdnUcZUK%2BIZsqxr%2FIweaHxPGbNTVfEqBOO%2BUH2oePJLGRIssin1nn4fUj0B&RelayState=7 HTTP/1.1
```

## PEM

A block is one value over all its lines.

**Menu:** `PEM · ASN.1, 91 B`

```pem
-----BEGIN PUBLIC KEY-----
MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEHOYpSN5xulMYtSEUw/7jgJcHU2Sj
7CBtkIdmr9CD5xjW7Xi2ER9/+ETB5wXtY8pGlmuVvyGSdedfvZNTIJKEFA==
-----END PUBLIC KEY-----
```

On one line, its line ends escaped.

**Menu:** `PEM · ASN.1, 91 B`

```dotenv
PUBLIC_KEY="-----BEGIN PUBLIC KEY-----\nMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEHOYpSN5xulMYtSEUw/7jgJcHU2Sj\n7CBtkIdmr9CD5xjW7Xi2ER9/+ETB5wXtY8pGlmuVvyGSdedfvZNTIJKEFA==\n-----END PUBLIC KEY-----\n"
```

In a program's strings, one a line.

**Menu:** `PEM · ASN.1, 91 B`

```c
static const char *key =
    "-----BEGIN PUBLIC KEY-----\n"
    "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEHOYpSN5xulMYtSEUw/7jgJcHU2Sj\n"
    "7CBtkIdmr9CD5xjW7Xi2ER9/+ETB5wXtY8pGlmuVvyGSdedfvZNTIJKEFA==\n"
    "-----END PUBLIC KEY-----\n";
```

## JSON web tokens

The header and the payload, as JSON. The signature isn't checked.

**Menu:** `JWT · 83 B`

```http
Authorization: Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c
```

## Commits

In a git repository, a commit's hash shows the commit, its files as links. These are from ada's own, so they open in a clone of it.

**Menu:** `commit e37…`

```text
e373047 feat: pick base64, hex, PEM and JWTs on screen
```

**Menu:** `commit e37…`

```text
built from v1.4.0-33-ge373047
```

A hash in full is hex too, so its menu has both.

**Menu:** `commit e37… · hex · 20 B`

```text
commit e373047cdc6d81c47dbc600b3df11bdc02576b64
```

## One inside another

A value inside JSON has no label of its own. View the JSON, and press `a` again there: the settings and the key are each on a line of their own. Or click one of them here.

**Menu:** `JSON · 196 B`

```json
{"id":12,"settings":"eyJib3dsIjoic3RlZWwiLCJwb3J0aW9uIjo0MH0=","key":"MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEHOYpSN5xulMYtSEUw/7jgJcHU2Sj7CBtkIdmr9CD5xjW7Xi2ER9/+ETB5wXtY8pGlmuVvyGSdedfvZNTIJKEFA=="}
```

## Over several lines

JSON, base64 and hex written over several lines have no label. Select all the lines of one with the mouse, then press `a`.

```json
{
  "cat": "Ada",
  "treats": 3
}
```

```text
MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEHOYpSN5xulMYtSEUw/7jgJcHU2Sj
7CBtkIdmr9CD5xjW7Xi2ER9/+ETB5wXtY8pGlmuVvyGSdedfvZNTIJKEFA==
```

## Left alone

What only looks like data gets no label: a UUID, a color, a number, an address, a long name, and brackets that hold next to nothing.

```text
id 7f3c1b52-9a4e-4d0b-8c55-0e6f2a9d1b34, color #9d552f, 20261230070001 at 0x00007ffd5e8a1c40
wlan_notification_msm_associated {} [1]
```
