//! GraphQL in another language's template (X-209): ``gql`…` ``, ``graphql`…` ``, ``gql(`…`)``,
//! ``graphql(`…`)``, ``/* GraphQL */ `…` `` and a template whose text starts `#graphql`
//! (Shopify's), in JavaScript and TypeScript. As CSS's ([`crate::css::own::hosted`]): the host
//! finds the template's text and its stops (the closing `` ` ``, a `${`, the line's end) and hands
//! each stretch between them to [`hosted()`], which lexes it on the host's sink as a line of
//! GraphQL (a stretch's end a line's end, but that a `"…"` string open at a `${` goes on after
//! it), each kind with [`HOST_KIND`]'s bits set. The template's state rides in the host's as a
//! [`Record`] of [`RECORD`] bytes beside its frame for the template.

use super::*;

/// An embedded GraphQL token's kind in its host: GraphQL's kind with these two bits set, CSS's
/// ([`crate::css::own::hosted::HOST_KIND`]) and one no kind of CSS's has. Under `0x1000`, which is
/// all that the hosts of JavaScript and TypeScript leave them (X-218).
pub(crate) const HOST_KIND: u16 = crate::css::own::hosted::HOST_KIND | 0x0400;
/// The first number past an embedded GraphQL token's kinds.
pub(crate) const KINDS_END: u16 = HOST_KIND + KINDS as u16;
const _: () = assert!(KINDS <= 0x0400 && crate::css::own::KINDS_END <= 0x0400);

/// Whether a kind of a host's is an embedded GraphQL token's.
#[inline(always)]
pub(crate) fn is_hosted(kind: u16) -> bool {
    kind & HOST_KIND == HOST_KIND
}

/// How many bytes a template's GraphQL state takes in its host's state.
pub(crate) const RECORD: usize = 6;
/// A template's GraphQL state ([`START`], [`hosted()`]): the innermost eight frames, then what
/// the next name is, the head and the mode.
pub(crate) type Record = [u8; RECORD];

/// A template's state at its start: a document's.
pub(crate) const START: Record = [0; RECORD];

/// The GraphQL of `b[from..]` (the template's text, `b` cut at its next stop), from `rec` and
/// left in it, on the host's sink `k` (copied in, and back as the result). `cut`: `b` ends at a
/// `${` or the template's end, not the line's, so a string open there goes on after it.
pub(crate) fn hosted<K: Sink>(
    b: &[u8],
    from: usize,
    out: &mut Out,
    k: K,
    rec: &mut Record,
    cut: bool,
) -> K {
    let mut s = Scan::new(b, out, k);
    s.host = HOST_KIND;
    s.frames = u64::from(u32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]));
    let a = u16::from_le_bytes([rec[4], rec[5]]);
    s.want = (a & 0x1f) as u8;
    s.head = (a >> 5 & 0xf) as u8;
    s.mode = (a >> 9 & 3) as u8;
    s.cut = cut;
    s.code_shared(from);
    if !cut && s.mode == M_STR_CUT {
        s.mode = M_CODE;
    }
    let f = (s.frames as u32).to_le_bytes();
    let a = u16::from(s.want) | u16::from(s.head) << 5 | u16::from(s.mode) << 9;
    let [a0, a1] = a.to_le_bytes();
    *rec = [f[0], f[1], f[2], f[3], a0, a1];
    s.k
}

/// Whether the template whose `` ` `` is at `p` is GraphQL: by what stands before it on its line,
/// a `gql` or `graphql` tag or call (not a member's: `x.gql`), or `/* GraphQL */`; or by its text,
/// which starts `#graphql`.
pub(crate) fn starts(b: &[u8], p: usize) -> bool {
    if b.get(p + 1..p + 9) == Some(b"#graphql") {
        return true;
    }
    let back = |mut e: usize| {
        while e > 0 && matches!(b[e - 1], b' ' | b'\t') {
            e -= 1;
        }
        e
    };
    let mut e = back(p);
    if e >= 2 && &b[e - 2..e] == b"*/" {
        let Some(s) = b[..e - 2].windows(2).rposition(|w| w == b"/*") else {
            return false;
        };
        return b[s + 2..e - 2]
            .trim_ascii()
            .eq_ignore_ascii_case(b"graphql");
    }
    if e > 0 && b[e - 1] == b'(' {
        e = back(e - 1);
    }
    let mut s = e;
    while s > 0 && (b[s - 1].is_ascii_alphanumeric() || matches!(b[s - 1], b'_' | b'$')) {
        s -= 1;
    }
    if s > 0 && matches!(b[s - 1], b'.' | b'#') {
        return false;
    }
    matches!(&b[s..e], b"gql" | b"graphql")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_starts_a_template() {
        for (line, yes) in [
            ("const Q = gql`", true),
            ("graphql `", true),
            ("const Q = graphql(`", true),
            ("gql( `", true),
            ("const Q = /* GraphQL */ `", true),
            ("const Q = /*graphql*/`", true),
            ("const Q = `#graphql", true),
            ("x.gql`", false),
            ("mygql`", false),
            ("css`", false),
            ("f(`", false),
            ("/* SQL */ `", false),
            ("`#graph", false),
        ] {
            let p = line.find('`').unwrap();
            assert_eq!(starts(line.as_bytes(), p), yes, "{line:?}");
        }
    }

    /// Stretches cut at a host's stops lex as the template's text would whole, a string open at a
    /// stop going on after it.
    #[test]
    fn stretches() {
        let mut rec = START;
        let mut spans = Vec::new();
        let b = b"query Q($a: String = \"x${y}z\") { f(a: $a) ";
        let stop = b.iter().position(|&c| c == b'$').unwrap();
        let stop = stop + b[stop + 1..].iter().position(|&c| c == b'$').unwrap() + 1;
        let mut out = Out::new(&mut spans);
        let mut k = Spans::new();
        k.open(&mut out, 16);
        k = hosted(&b[..stop], 0, &mut out, k, &mut rec, true);
        assert_eq!(rec[5] >> 1 & 3, M_STR_CUT);
        let after = stop + 4;
        k = hosted(b, after, &mut out, k, &mut rec, false);
        k.close(&mut out);
        let kinds: Vec<_> = spans
            .iter()
            .map(|s| {
                let t = std::str::from_utf8(&b[s.start as usize..s.end as usize]).unwrap();
                (t, scopes(s.kind & !HOST_KIND).join(" "))
            })
            .collect();
        assert!(spans.iter().all(|s| is_hosted(s.kind)), "{kinds:?}");
        assert!(
            kinds.contains(&("z", "string.quoted.double.graphql".into())),
            "{kinds:?}"
        );
        assert!(
            kinds.contains(&("f", "entity.name.field.graphql".into())),
            "{kinds:?}"
        );
        assert!(
            kinds.contains(&("Q", "entity.name.query.graphql".into())),
            "{kinds:?}"
        );
        assert_eq!(rec[0] & 0xf, F_SELECTION);
    }
}
