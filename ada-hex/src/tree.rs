//! A view of items: the tree of them, a line each, then the bytes, both leading to the other. Its model is Lapo
//! Luchini's ASN.1 JavaScript decoder, the two under each other in place of side by side.

use std::fmt::Write;
use std::io;
use std::net::IpAddr;

use ada_tlv::asn1::{self, Class, Tag, universal};
use ada_tlv::cbor::Head;
use ada_tlv::pem::Broken;
use ada_tlv::{Error, Format, Item, What, Why};

use crate::Part;
use crate::cose::{self, Does, In, Kind};
use crate::view::{self, Bytes, Line, Sink, Style, To};
use crate::{hex, names};

/// How much of a value a line shows: the bytes of one shown as hex, and the characters of a text.
const VALUE_BYTES: usize = 32;
const VALUE_CHARS: usize = 160;

/// `n` of something, by its name in the singular: `1 byte`, `1,234 bytes`.
fn count(n: u64, one: &str) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    let plural = if n == 1 { "" } else { "s" };
    format!("{out} {one}{plural}")
}

pub fn bytes(n: u64) -> String {
    count(n, "byte")
}

/// A line of the tree.
enum Row {
    /// A PEM block's label; its bytes and what they are, when they are no items.
    Label(String, Option<(Bytes, &'static str)>),
    Item(Node),
    Error(Error),
    /// Why a PEM block isn't all there.
    Broken(Broken),
}

/// An item's line.
struct Node {
    item: usize,
    /// A map's key, on the line of its value.
    key: Option<usize>,
    /// Its level on the page.
    level: u16,
    /// What the map or the message it is in is, and its name there.
    of: In,
    name: Option<&'static str>,
}

/// The rows of a tree, and each item's.
#[derive(Default)]
struct Tree<'a> {
    /// What the items are of.
    bytes: &'a [u8],
    items: Vec<Item>,
    rows: Vec<Row>,
    row_of: Vec<u32>,
    /// Where the parts end that an item is cut at.
    cuts: Vec<usize>,
}

/// The lines above the tree: the title, a blank one, and the columns' names.
const ABOVE: u32 = 3;
/// Those between it and the bytes: a blank one and a heading.
const BETWEEN: u32 = 2;

/// Write the view of `bytes`, whose `parts` are items of `format`, under `title`; `of` is what the items are
/// asked for as.
pub fn show(
    title: &Line,
    bytes: &[u8],
    parts: &[Part],
    format: Format,
    of: In,
    out: &mut impl Sink,
) -> io::Result<()> {
    let mut tree = Tree {
        bytes,
        ..Tree::default()
    };
    // the first bytes of items, and of blocks that hold none, each with its line
    let mut starts: Vec<(usize, u32)> = Vec::new();
    for part in parts {
        let level = u16::from(part.block.is_some());
        let broken = part.block.as_ref().and_then(|block| block.broken);
        if let Some(block) = &part.block {
            let opaque = block.opaque.map(|why| {
                starts.push((part.start, ABOVE + tree.rows.len() as u32));
                let all = Bytes {
                    start: part.start as u64,
                    header: 0,
                    content: (part.end - part.start) as u64,
                    trailer: 0,
                };
                (all, why)
            });
            tree.rows.push(Row::Label(view::shown(&block.name), opaque));
        }
        let read = match part.opaque() {
            Some(_) => ada_tlv::Tree::default(),
            None => format.read(&bytes[part.start..part.end]),
        };
        let from = tree.items.len();
        tree.items.extend(read.items.into_iter().map(|mut item| {
            item.start += part.start;
            item
        }));
        tree.row_of.resize(tree.items.len(), 0);
        let mut next = from;
        while next < tree.items.len() {
            next = tree.walk(next, level, of, None, of == In::Token);
        }
        let items = tree.items[from..].iter().zip(&tree.row_of[from..]);
        starts.extend(items.map(|(item, row)| (item.start, ABOVE + row)));
        let is_cut = |e: &Error| matches!(e.why, Why::Cut | Why::Past(_));
        if read.error.as_ref().is_some_and(is_cut) {
            tree.cuts.push(part.end);
        }
        // that the bytes of a broken block end early is said by what broke it
        let said = |e: &Error| broken.is_none() || !is_cut(e);
        if let Some(Error { at, why }) = read.error.filter(said) {
            let at = at + part.start;
            tree.rows.push(Row::Error(Error { at, why }));
        }
        tree.rows.extend(broken.map(Row::Broken));
    }
    let first = ABOVE + tree.rows.len() as u32 + BETWEEN;
    out.begin((!bytes.is_empty()).then(|| hex::geometry(first)))?;
    out.line(title)?;
    let mut line = Line::default();
    out.line(&line)?;
    tree.lines(out)?;
    // blocks alone that nothing could be read of
    if bytes.is_empty() {
        return Ok(());
    }
    line.clear();
    out.line(&line)?;
    line.add(Style::Heading, "Bytes");
    line.level = Some(0);
    out.line(&line)?;
    let mut styles = tree.styles();
    for part in parts.iter().filter(|part| part.opaque().is_some()) {
        let part = part.start..part.end;
        for (style, &byte) in styles[part.clone()].iter_mut().zip(&bytes[part]) {
            *style = hex::class(byte);
        }
    }
    hex::styled(bytes, &styles, &starts, out)
}

/// The value of an integer label or value.
fn integer(item: &Item) -> Option<i64> {
    match item.what {
        What::Cbor(Head::Uint(n)) => i64::try_from(n).ok(),
        What::Cbor(Head::Nint(n)) => i64::try_from(n).ok().map(|n| -1 - n),
        _ => None,
    }
}

/// A number's whole seconds, an integer's or a float's, as dates are written.
fn seconds(item: &Item) -> Option<i64> {
    match item.what {
        What::Cbor(Head::Float(f)) if f.abs() < 1e15 => Some(f.floor() as i64),
        _ => integer(item),
    }
}

impl Tree<'_> {
    /// Whether item `i` is there, one level under `parent`: reading may have stopped before it.
    fn is_child(&self, i: usize, parent: usize) -> bool {
        (self.items.get(i)).is_some_and(|item| item.depth == self.items[parent].depth + 1)
    }

    /// The item after `i` and all it holds, in as many steps as the number of items has bits.
    fn after(&self, i: usize) -> usize {
        let Some(item) = self.items.get(i) else {
            return i;
        };
        let end = item.end();
        i + 1 + self.items[i + 1..].partition_point(|item| item.start < end)
    }

    /// The keys and values of the map at `map`, the first 32: enough to tell what it is.
    fn entries(&self, map: usize) -> impl Iterator<Item = (&Item, &Item)> {
        let mut key = map + 1;
        let next = move || {
            let value = self.after(key);
            if !self.is_child(key, map) || !self.is_child(value, map) {
                return None;
            }
            let pair = (&self.items[key], &self.items[value]);
            key = self.after(value);
            Some(pair)
        };
        std::iter::from_fn(next).take(32)
    }

    /// The value of the integer label `label` in the map at `map`.
    fn value(&self, map: usize, label: i64) -> Option<&Item> {
        let mut entries = self.entries(map);
        entries.find_map(|(key, value)| (integer(key) == Some(label)).then_some(value))
    }

    /// Whether item `i` is the value of a certificate's `subjectAltName` or `issuerAltName`: a string after the
    /// extension's identifier, and whether it is critical, if that is said.
    fn is_names(&self, i: usize) -> bool {
        const NAMES: [&[u8]; 2] = [&[0x55, 0x1d, 0x11], &[0x55, 0x1d, 0x12]];
        let is =
            |item: &Item, of| matches!(item.what, What::Asn1(tag) if tag.universal() == Some(of));
        let string = &self.items[i];
        let mut before = self.items[..i].iter().rev().take(2);
        is(string, universal::OCTET_STRING)
            && before.any(|item| {
                item.depth == string.depth
                    && is(item, universal::OBJECT_IDENTIFIER)
                    && NAMES.contains(&&self.bytes[item.content()])
            })
    }

    /// Add the rows of item `i` and what it holds, on level `level`: the item after them. `token` says
    /// that a message's payload is claims.
    fn walk(
        &mut self,
        i: usize,
        level: u16,
        of: In,
        name: Option<&'static str>,
        token: bool,
    ) -> usize {
        self.row(i, None, level, of, name);
        self.inside(i, level, of, token)
    }

    fn row(
        &mut self,
        item: usize,
        key: Option<usize>,
        level: u16,
        of: In,
        name: Option<&'static str>,
    ) {
        for i in [Some(item), key].into_iter().flatten() {
            self.row_of[i] = self.rows.len() as u32;
        }
        self.rows.push(Row::Item(Node {
            item,
            key,
            level,
            of,
            name,
        }));
    }

    /// Add the rows of what item `i` holds: the item after them.
    fn inside(&mut self, i: usize, level: u16, of: In, token: bool) -> usize {
        let (item, next, level) = (&self.items[i], i + 1, level + 1);
        let of = match (item.what, of) {
            // the names themselves, not what one of them holds
            (What::Asn1(tag), In::Names) if tag.universal() == Some(universal::SEQUENCE) => of,
            (What::Asn1(_), _) if self.is_names(i) => In::Names,
            (What::Asn1(_), _) => In::Nothing,
            (What::Cbor(Head::Array(_)), In::Nothing | In::Payload | In::Token | In::Claims) => {
                self.untagged(i).map_or(In::Nothing, In::Message)
            }
            (What::Cbor(Head::Array(_)), In::OneOrMore(kind)) => {
                let first = self.items.get(i + 1).map(|item| item.what);
                match first {
                    Some(What::Cbor(Head::Array(_))) => In::Several(kind),
                    _ => In::Message(kind),
                }
            }
            (What::Cbor(Head::Map(_)), In::Nothing | In::Payload) => self.map(i, of),
            (What::Cbor(Head::Map(_)), In::Token) => In::Claims,
            (What::Cbor(Head::Tag(61)), _) => {
                return self.children(i, next, level, |_| (None, In::Token), true);
            }
            (What::Cbor(Head::Tag(tag)), _) if cose::message(tag).is_some() => {
                let kind = cose::message(tag).map_or(In::Nothing, In::Message);
                return self.children(i, next, level, |_| (None, kind), token);
            }
            (_, of) => of,
        };
        match (item.what, of) {
            (What::Cbor(Head::Map(_)), _) => self.pairs(i, next, level, of, token),
            (What::Cbor(Head::Array(_)), In::Message(kind)) => {
                let part = |n| match cose::part(kind, n, token) {
                    Some((name, of)) => (Some(name), of),
                    None => (None, In::Nothing),
                };
                self.children(i, next, level, part, token)
            }
            (What::Cbor(Head::Array(_)), In::Several(kind)) => {
                self.children(i, next, level, |_| (None, In::Message(kind)), token)
            }
            // the further primes of an RSA key, a map each
            (What::Cbor(Head::Array(_)), In::Key(_)) => {
                self.children(i, next, level, |_| (None, of), token)
            }
            (What::Cbor(Head::Array(_)), _) => {
                self.children(i, next, level, |_| (None, In::Nothing), token)
            }
            // a tag's, and what a string holds
            _ => self.children(i, next, level, |_| (None, of), token),
        }
    }

    fn children(
        &mut self,
        i: usize,
        mut next: usize,
        level: u16,
        part: impl Fn(u32) -> (Option<&'static str>, In),
        token: bool,
    ) -> usize {
        for n in 0..self.items[i].children {
            if !self.is_child(next, i) {
                break;
            }
            let (name, of) = part(n);
            next = self.walk(next, level, of, name, token);
        }
        next
    }

    /// A map's keys and values: a value on its key's line, unless the key holds items of its own.
    fn pairs(&mut self, i: usize, mut next: usize, level: u16, of: In, token: bool) -> usize {
        while self.is_child(next, i) {
            let (key, value) = (next, next + 1);
            if self.items[key].children > 0 || !self.is_child(value, i) {
                next = self.walk(key, level, In::Nothing, None, token);
                if self.is_child(next, i) {
                    next = self.walk(next, level, In::Nothing, None, token);
                }
                continue;
            }
            let label = integer(&self.items[key]);
            let name = label.and_then(|l| cose::label(of, l));
            self.row(value, Some(key), level, of, name);
            let inside = label.map_or(In::Nothing, |l| cose::value(of, l));
            next = self.inside(value, level, inside, token || inside == In::Token);
        }
        next
    }

    /// The kind of COSE message an array without a tag is: one whose first items are a protected header and an
    /// unprotected one, and the others of the types that one kind has there. Where two have the same, the
    /// algorithm tells; where it doesn't, three items are `COSE_Encrypt0`, which shares them with a signature.
    fn untagged(&self, i: usize) -> Option<Kind> {
        let What::Cbor(Head::Array(n)) = self.items[i].what else {
            return None;
        };
        // as many as it says, that a cut one isn't taken for a shorter kind
        let n = n.unwrap_or(self.items[i].children.into());
        if !(3..=5).contains(&n) {
            return None;
        }
        let (does, content) = self.headers(i)?;
        // `None` past the end of a cut one, which any type fits
        let head = |at: usize| match self.items.get(at)?.what {
            What::Cbor(head) if self.is_child(at, i) => Some(head),
            _ => None,
        };
        // null when it is elsewhere
        const NULL: Head = Head::Simple(22);
        if !matches!(head(content), None | Some(Head::Bytes(_) | NULL)) {
            return None;
        }
        let last = self.after(content);
        match (n, head(last), does) {
            (3, _, Some(Does::Sign)) => Some(Kind::Signature),
            (3, _, None | Some(Does::Encrypt)) => Some(Kind::Encrypt0),
            (4, Some(Head::Array(_)), _) => {
                // a signer's algorithm signs, a recipient's is of a key
                let first = last + 1;
                let (of_first, _) = (self.is_child(first, last)).then(|| self.headers(first))??;
                match (of_first, does) {
                    (Some(Does::Sign), _) => Some(Kind::Sign),
                    (_, Some(Does::Encrypt)) => Some(Kind::Encrypt),
                    _ => None,
                }
            }
            (4, None, Some(Does::Encrypt)) => Some(Kind::Encrypt),
            (4, None | Some(Head::Bytes(_)), does) => match does {
                Some(Does::Sign) => Some(Kind::Sign1),
                Some(Does::Mac) => Some(Kind::Mac0),
                Some(Does::Encrypt) => None,
                None => Some(Kind::Untagged),
            },
            (5, None | Some(Head::Bytes(_)), None | Some(Does::Mac)) => {
                let recipients = head(self.after(last));
                matches!(recipients, None | Some(Head::Array(_))).then_some(Kind::Mac)
            }
            _ => None,
        }
    }

    /// What the algorithm in the headers of a COSE message does, if they say one that is known, and the item
    /// after them; `None` when the array at `i` doesn't start with a protected header and an unprotected one.
    fn headers(&self, i: usize) -> Option<(Option<Does>, usize)> {
        let is_map = |i: usize| {
            let item = self.items.get(i);
            item.is_some_and(|item| matches!(item.what, What::Cbor(Head::Map(_))))
        };
        let protected = i + 1;
        let is_array = matches!(self.items[i].what, What::Cbor(Head::Array(_)));
        if !is_array || !self.is_child(protected, i) {
            return None;
        }
        let item = &self.items[protected];
        let What::Cbor(Head::Bytes(Some(_))) = item.what else {
            return None;
        };
        let map = match &self.bytes[item.content()] {
            // no parameters, or a map of none
            [] | [0xa0] => None,
            _ if item.children == 1 && is_map(protected + 1) => Some(protected + 1),
            _ => return None,
        };
        let unprotected = self.after(protected);
        if !self.is_child(unprotected, i) || !is_map(unprotected) {
            return None;
        }
        let mut maps = map.into_iter().chain([unprotected]);
        let algorithm = maps.find_map(|map| self.value(map, 1));
        let does = algorithm.and_then(integer).and_then(cose::does);
        Some((does, self.after(unprotected)))
    }

    /// What a map is that nothing says it of, or that a message has as its payload: a COSE key has a type, and a
    /// parameter of that type; a CWT's claims have the types of those with their labels, and a date.
    fn map(&self, i: usize, of: In) -> In {
        if let Some(kty @ 1..=7) = self.value(i, 1).and_then(integer)
            && self.value(i, -1).is_some()
        {
            return In::Key(kty as u64);
        }
        let (mut claims, mut is_dated) = (0, false);
        for (key, value) in self.entries(i) {
            let (Some(label), What::Cbor(head)) = (integer(key), value.what) else {
                continue;
            };
            match cose::is_claim(label, head) {
                Some(true) => claims += 1,
                Some(false) => return In::Nothing,
                None => {}
            }
            // a number that is a time of the years 2001 to 2286, as few others are
            is_dated |= cose::is_date(In::Claims, label)
                && seconds(value).is_some_and(|s| (1_000_000_000..10_000_000_000).contains(&s));
        }
        // a message's payload is claims more often than not; elsewhere, a name and a time are any record's
        match of {
            In::Payload if is_dated || claims >= 2 => In::Claims,
            _ if is_dated && claims >= 3 => In::Claims,
            _ => In::Nothing,
        }
    }

    /// Write the tree's lines, under the names of their columns.
    fn lines(&self, out: &mut impl Sink) -> io::Result<()> {
        let length = |item: &Item| match item.trailer {
            0 => format!("{}+{}", item.header, item.len),
            n => format!("{}+{}+{n}", item.header, item.len),
        };
        let wide = |s: &str, most: usize| s.len().max(most);
        let mut widths = (wide("offset", 0), wide("length", 0));
        for item in &self.items {
            widths.0 = wide(&item.start.to_string(), widths.0);
            widths.1 = wide(&length(item), widths.1);
        }
        let mut line = Line::default();
        let start = |line: &mut Line, at: &str, len: &str| {
            line.clear();
            let _ = write!(line.text, "{at:>0$}  {len:<1$}  ", widths.0, widths.1);
            line.styled(Style::Dim);
        };
        start(&mut line, "offset", "length");
        line.add(Style::Dim, "item");
        out.line(&line)?;
        for row in &self.rows {
            match row {
                Row::Label(label, opaque) => {
                    start(&mut line, "", "");
                    let from = line.len();
                    line.add(Style::Heading, label);
                    if let Some((all, why)) = opaque {
                        let size = self::bytes(all.content);
                        line.add(Style::Dim, &format!("  {why}, {size}"));
                        line.link(from, To::Bytes(*all));
                    }
                    line.level = Some(0);
                }
                Row::Broken(why) => {
                    start(&mut line, "", "");
                    line.add(Style::Error, &format!("✗ {why}"));
                }
                Row::Error(error) => {
                    start(&mut line, "", "");
                    let from = line.len();
                    line.add(Style::Error, &format!("✗ {error}"));
                    if error.at < self.bytes.len() {
                        let at = Bytes {
                            start: error.at as u64,
                            header: 0,
                            content: 1,
                            trailer: 0,
                        };
                        line.link(from, To::Bytes(at));
                    }
                }
                Row::Item(node) => {
                    let item = &self.items[node.item];
                    start(&mut line, &item.start.to_string(), &length(item));
                    for _ in 0..node.level {
                        line.text.push_str("  ");
                    }
                    line.styled(Style::Dim);
                    self.item(&mut line, node);
                    line.level = Some(node.level);
                }
            }
            out.line(&line)?;
        }
        Ok(())
    }

    /// Add an item to its line: its name or key, its type and its value.
    fn item(&self, line: &mut Line, node: &Node) {
        let (item, bytes) = (&self.items[node.item], self.bytes);
        let mut from = line.len();
        let mut label = None;
        if let Some(key) = node.key {
            let key = &self.items[key];
            label = integer(key);
            match node.name {
                Some(name) => {
                    line.add(Style::Name, name);
                    line.add(Style::Dim, &format!(" ({})", label.unwrap_or_default()));
                }
                None => cbor(line, key, bytes),
            }
            line.link(from, to(key));
            line.add(Style::Plain, ": ");
            from = line.len();
        } else if let Some(name) = node.name {
            line.add(Style::Name, name);
            line.add(Style::Plain, ": ");
        }
        match item.what {
            What::Asn1(tag) => {
                let (value, is_name) = (&bytes[item.content()], node.of == In::Names);
                asn1(line, tag, item, value, is_name);
                // of a value that is cut there is no telling
                let whole = tag.constructed || !self.cuts.contains(&item.end());
                if let Some(why) = asn1::broken(tag, value).filter(|_| whole) {
                    let apart = if line.text.ends_with(' ') { "" } else { "  " };
                    line.add(Style::Error, &format!("{apart}✗ {why}"));
                }
            }
            What::Cbor(_) => cbor(line, item, bytes),
        }
        let said = label.and_then(|label| match cose::is_date(node.of, label) {
            true => date(seconds(item)?),
            false => cose::value_name(node.of, label, integer(item)?).map(str::to_owned),
        });
        let before = node.item.checked_sub(1).map(|i| &self.items[i]);
        let tag = match before.filter(|b| b.depth < item.depth).map(|b| b.what) {
            Some(What::Cbor(Head::Tag(tag))) => Some(tag),
            _ => None,
        };
        let said = said.or_else(|| match (tag?, item.what) {
            (1, _) => date(seconds(item)?),
            (100, _) => {
                let mut day = date(integer(item)?.checked_mul(86_400)?)?;
                day.truncate("1970-01-01".len());
                Some(day)
            }
            (111, What::Cbor(Head::Bytes(Some(_)))) => {
                let value = &bytes[item.content()];
                let oid = asn1::oid(value)?;
                let name = names::oid(value).map(|name| format!("  {name}"));
                Some(oid + &name.unwrap_or_default())
            }
            _ => None,
        });
        if let Some(said) = said {
            line.add(Style::Name, &format!("  {said}"));
        }
        line.link(from, to(item));
    }

    /// Each byte's style: what it is of its item.
    fn styles(&self) -> Vec<Style> {
        let mut styles = vec![Style::Plain; self.bytes.len()];
        for item in &self.items {
            let content = item.content();
            let tag = item.start + usize::from(item.tag);
            styles[item.start..tag].fill(Style::Tag);
            // a CBOR number's bytes after its first are its value
            let more = match item.what {
                What::Cbor(Head::Uint(_) | Head::Nint(_) | Head::Float(_) | Head::Tag(_)) => {
                    Style::Number
                }
                _ => Style::Length,
            };
            styles[tag..content.start].fill(more);
            if item.children == 0 {
                styles[content.clone()].fill(value_style(item.what));
            }
            styles[content.end..item.end()].fill(Style::Length);
        }
        styles
    }
}

/// An item's bytes, for a link.
fn to(item: &Item) -> To {
    To::Bytes(Bytes {
        start: item.start as u64,
        header: item.header.into(),
        content: item.len as u64,
        trailer: item.trailer.into(),
    })
}

/// How the bytes of an item's value are styled.
fn value_style(what: What) -> Style {
    use universal::*;
    match what {
        What::Asn1(tag) => match tag.universal() {
            Some(INTEGER | ENUMERATED) => Style::Number,
            Some(BOOLEAN) => Style::Constant,
            Some(OBJECT_IDENTIFIER | RELATIVE_OID) => Style::Name,
            Some(OBJECT_DESCRIPTOR | UTF8_STRING | TIME | NUMERIC_STRING..=RELATIVE_OID_IRI) => {
                Style::Text
            }
            _ => Style::Plain,
        },
        What::Cbor(Head::Text(_)) => Style::Text,
        What::Cbor(_) => Style::Plain,
    }
}

/// Add the first of `bytes` as hex.
fn add_bytes(line: &mut Line, bytes: &[u8]) {
    for b in bytes.iter().take(VALUE_BYTES) {
        let _ = write!(line.text, "{b:02x}");
    }
    line.styled(Style::Plain);
    if bytes.len() > VALUE_BYTES {
        line.add(Style::Dim, "…");
    }
}

/// Add `text` in quotes, cut when it's long; a quote or a backslash of its own has one before it, so that
/// nothing in it reads as the view's.
fn add_text(line: &mut Line, text: &str) {
    let end = text.char_indices().nth(VALUE_CHARS).map(|(i, _)| i);
    let text = &text[..end.unwrap_or(text.len())];
    let shown = view::shown(&text.replace('\\', "\\\\").replace('"', "\\\""));
    line.add(Style::Text, &format!("\"{shown}"));
    match end {
        Some(_) => line.add(Style::Dim, "…"),
        None => line.add(Style::Text, "\""),
    }
}

/// The IP address `value` is, as a certificate's name has one: IPv4's 4 bytes or IPv6's 16.
fn address(value: &[u8]) -> Option<IpAddr> {
    let v4 = <[u8; 4]>::try_from(value).map(IpAddr::from);
    v4.or_else(|_| <[u8; 16]>::try_from(value).map(IpAddr::from))
        .ok()
}

/// Add an ASN.1 item's type and its value; `is_name` when it is one of a certificate's names ([`In::Names`]).
fn asn1(line: &mut Line, tag: Tag, item: &Item, value: &[u8], is_name: bool) {
    use universal::*;
    let name = match (tag.name(), tag.class) {
        (Some(name), _) => name.to_owned(),
        (None, Class::Universal) => format!("[UNIVERSAL {}]", tag.number),
        (None, Class::Application) => format!("[APPLICATION {}]", tag.number),
        (None, Class::Context) => format!("[{}]", tag.number),
        (None, Class::Private) => format!("[PRIVATE {}]", tag.number),
    };
    line.add(Style::Tag, &name);
    if tag.constructed {
        line.add(
            Style::Dim,
            &format!("  {}", count(item.children.into(), "item")),
        );
        return;
    }
    line.add(Style::Plain, "  ");
    let text = |line: &mut Line, text: Option<String>| match text {
        Some(text) => add_text(line, &text),
        None => add_bytes(line, value),
    };
    let utf8 = || std::str::from_utf8(value).ok().map(str::to_owned);
    match tag.universal() {
        Some(BOOLEAN) if value.len() == 1 => {
            let value = if value[0] == 0 { "false" } else { "true" };
            line.add(Style::Constant, value);
        }
        Some(INTEGER | ENUMERATED) => match asn1::integer(value) {
            Some(n) => line.add(Style::Number, &n.to_string()),
            None if value.is_empty() => {}
            None => {
                // a positive number's leading zero isn't of its size
                let size = value.strip_prefix(&[0]).unwrap_or(value);
                let unused = match value[0] & 0x80 {
                    0 => size[0].leading_zeros(),
                    _ => 0,
                };
                let bits = 8 * size.len() as u64 - u64::from(unused);
                // in two's complement, as the bytes are: a serial number without its leading zero reads so
                let sign = if value[0] & 0x80 != 0 {
                    "negative, "
                } else {
                    ""
                };
                line.add(Style::Dim, &format!("{sign}{}  ", count(bits, "bit")));
                add_bytes(line, size);
            }
        },
        Some(BIT_STRING) if !value.is_empty() => {
            let (unused, bits) = (value[0], &value[1..]);
            let n = (8 * bits.len() as u64).saturating_sub(unused.into());
            line.add(Style::Dim, &format!("{}  ", count(n, "bit")));
            if item.children == 0 {
                add_bytes(line, bits);
            }
        }
        Some(OBJECT_IDENTIFIER) => match asn1::oid(value) {
            Some(oid) => {
                line.add(Style::Number, &oid);
                if let Some(name) = names::oid(value) {
                    line.add(Style::Name, &format!("  {name}"));
                } else if let Some(name) = names::above(value) {
                    line.add(Style::Dim, &format!("  under {name}"));
                }
            }
            None => add_bytes(line, value),
        },
        Some(RELATIVE_OID) => match asn1::relative_oid(value) {
            Some(oid) => line.add(Style::Number, &oid),
            None => add_bytes(line, value),
        },
        // the last four may change their alphabet by escapes, which hardly any does (Kerberos' names are ASCII)
        Some(
            UTF8_STRING
            | NUMERIC_STRING
            | PRINTABLE_STRING
            | IA5_STRING
            | VISIBLE_STRING
            | TIME
            | DATE..=RELATIVE_OID_IRI
            | OBJECT_DESCRIPTOR
            | GRAPHIC_STRING
            | VIDEOTEX_STRING
            | GENERAL_STRING,
        ) => text(line, utf8()),
        // read as Latin-1, as most that is written in it is
        Some(T61_STRING) => text(line, Some(value.iter().copied().map(char::from).collect())),
        Some(BMP_STRING) if value.len().is_multiple_of(2) => {
            let units = value.chunks(2).map(|b| u16::from_be_bytes([b[0], b[1]]));
            text(
                line,
                char::decode_utf16(units).collect::<Result<_, _>>().ok(),
            );
        }
        Some(UNIVERSAL_STRING) if value.len().is_multiple_of(4) => {
            let chars = value
                .chunks(4)
                .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
            text(line, chars.map(char::from_u32).collect());
        }
        Some(kind @ (UTC_TIME | GENERALIZED_TIME)) => {
            match asn1::time(value, kind == GENERALIZED_TIME) {
                Some(time) => line.add(Style::Text, &time),
                None => text(line, utf8()),
            }
        }
        Some(NULL) if value.is_empty() => {}
        _ => {
            line.add(Style::Dim, &format!("{}  ", bytes(value.len() as u64)));
            // a name or an address (a certificate's subjectAltName) has only its tag
            let words = value.len() > 1 && value.iter().all(|b| matches!(b, b' '..=b'~'));
            let context = tag.class == Class::Context;
            // `[7]` is a name's IP address, whose bytes may all be letters: never text, and an address where
            // it surely is one
            let address = address(value).filter(|_| context && tag.number == 7);
            match address {
                _ if item.children > 0 => {}
                Some(address) if is_name => line.add(Style::Text, &address.to_string()),
                None if words && context => text(line, utf8()),
                _ => add_bytes(line, value),
            }
        }
    }
}

/// Add a CBOR item in diagnostic notation (RFC 8949 §8), or a container's type and how much it holds.
fn cbor(line: &mut Line, item: &Item, bytes: &[u8]) {
    let What::Cbor(head) = item.what else {
        return;
    };
    let value = &bytes[item.content()];
    let holds = |line: &mut Line, name: &str, known: Option<u64>, n: u64, one: &str| {
        line.add(Style::Tag, name);
        line.add(Style::Dim, &format!("  {}", count(known.unwrap_or(n), one)));
        if known.is_none() {
            line.add(Style::Dim, ", indefinite length");
        }
    };
    let children = u64::from(item.children);
    match head {
        Head::Uint(n) => line.add(Style::Number, &n.to_string()),
        Head::Nint(n) => line.add(Style::Number, &(-1 - i128::from(n)).to_string()),
        Head::Float(f) => line.add(Style::Number, &float(f)),
        Head::Simple(n) => match n {
            20 => line.add(Style::Constant, "false"),
            21 => line.add(Style::Constant, "true"),
            22 => line.add(Style::Constant, "null"),
            23 => line.add(Style::Constant, "undefined"),
            n => line.add(Style::Constant, &format!("simple({n})")),
        },
        Head::Text(Some(_)) => match std::str::from_utf8(value) {
            Ok(text) => add_text(line, text),
            Err(_) => {
                line.add(Style::Error, "text, not UTF-8  ");
                add_bytes(line, value);
            }
        },
        Head::Bytes(Some(n)) if item.children > 0 => {
            line.add(Style::Tag, "bytes");
            line.add(Style::Dim, &format!("  {}", self::bytes(n)));
        }
        Head::Bytes(Some(n)) => {
            line.add(Style::Dim, "h'");
            add_bytes(line, value);
            line.add(Style::Dim, "'");
            if n > VALUE_BYTES as u64 {
                line.add(Style::Dim, &format!("  {}", self::bytes(n)));
            }
        }
        Head::Text(None) => holds(line, "text", None, children, "part"),
        Head::Bytes(None) => holds(line, "bytes", None, children, "part"),
        Head::Array(n) => holds(line, "array", n, children, "item"),
        Head::Map(n) => holds(line, "map", n, children / 2, "pair"),
        Head::Tag(n) => {
            line.add(Style::Tag, &format!("tag {n}"));
            if let Some(name) = names::tag(n) {
                line.add(Style::Name, &format!("  {name}"));
            }
        }
    }
}

/// A float as diagnostic notation writes it.
fn float(f: f64) -> String {
    match f {
        f if f.is_nan() => "NaN".to_owned(),
        f64::INFINITY => "Infinity".to_owned(),
        f64::NEG_INFINITY => "-Infinity".to_owned(),
        // with a point or an exponent, so that it's told from an integer
        f => format!("{f:?}"),
    }
}

/// The date and time `seconds` after 1970, in the years 0 to 9999.
fn date(seconds: i64) -> Option<String> {
    if !(-62_167_219_200..=253_402_300_799).contains(&seconds) {
        return None;
    }
    let (days, second) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days: years from March, in eras of 400
    let days = days + 719_468;
    let (era, day) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    let year = year + era * 400 + next;
    let (hour, minute, second) = (second / 3600, second / 60 % 60, second % 60);
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_floats() {
        assert_eq!(date(0).unwrap(), "1970-01-01T00:00:00Z");
        assert_eq!(date(1_363_896_240).unwrap(), "2013-03-21T20:04:00Z");
        assert_eq!(date(951_782_400).unwrap(), "2000-02-29T00:00:00Z");
        assert_eq!(date(-1).unwrap(), "1969-12-31T23:59:59Z");
        assert_eq!(date(253_402_300_799).unwrap(), "9999-12-31T23:59:59Z");
        assert_eq!((date(253_402_300_800), date(i64::MIN)), (None, None));
        let floats = [
            (1.0, "1.0"),
            (1.1, "1.1"),
            (1e300, "1e300"),
            (f64::NAN, "NaN"),
        ];
        for (f, text) in floats {
            assert_eq!(float(f), text);
        }
        assert_eq!(
            (bytes(1), bytes(1_234_567)),
            ("1 byte".into(), "1,234,567 bytes".into())
        );
    }
}
