//! `cargo xtask oids DIR`: the names of object identifiers `ada-hex` knows beside `dumpasn1.cfg`'s, from the
//! registries' own files in DIR to `ada-hex/assets/` (ACT-009), an identifier and its name a line, by its arcs:
//!
//! - `iana.txt`, from IANA's `ldap-parameters.xml` and `smi-numbers.xml` (public domain, CC0), and
//!   `enterprises.txt`, from its `enterprise-numbers.txt`: line `n` is the organization with number `n`, counted
//!   from 0. Its contacts are left out, and so is an organization that is its own contact: a person.
//! - `openssl.txt`, from OpenSSL's `objects.txt` (Apache 2.0)
//! - `openldap.txt`, from OpenLDAP's `*.schema` (OpenLDAP Public License)
//!
//! The names stay as their sources spell them; `ada-hex/build.rs` merges the lists and gives them US spelling.
//!
//! To refresh them (and the dates in `ada-hex/NOTICE`), in an empty DIR:
//!
//! ```zsh
//! for f in ldap-parameters/ldap-parameters.xml smi-numbers/smi-numbers.xml enterprise-numbers.txt
//!   curl -fsSLO https://www.iana.org/assignments/$f
//! curl -fsSLO https://raw.githubusercontent.com/openssl/openssl/master/crypto/objects/objects.txt
//! for s in collective corba core cosine dsee duaconf dyngroup inetorgperson java misc msuser namedobject \
//!     nis openldap pmi
//!   curl -fsSLO https://raw.githubusercontent.com/openldap/openldap/master/servers/slapd/schema/$s.schema
//! cargo xtask oids DIR
//! ```

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::process::ExitCode;

type Oid = Vec<u128>;
type Names = BTreeMap<Oid, String>;

pub fn run(root: &Path, dir: &Path) -> Result<ExitCode, String> {
    let read = |path: &Path| {
        let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok::<_, String>(String::from_utf8_lossy(&bytes).into_owned())
    };
    let mut iana = Names::new();
    for file in ["ldap-parameters.xml", "smi-numbers.xml"] {
        registry(&read(&dir.join(file))?, &mut iana);
    }
    let mut openssl = Names::new();
    objects(&read(&dir.join("objects.txt"))?, &mut openssl);
    let mut schemas: Vec<_> = (fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?)
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|e| e == "schema"))
        .collect();
    schemas.sort();
    let mut texts = String::new();
    for path in &schemas {
        texts.push_str(&read(path)?);
        texts.push('\n');
    }
    let mut openldap = Names::new();
    schema(&texts, &mut openldap);
    // an organization by its name, not by a schema's (`SunRoot`)
    openldap.retain(|oid, _| !(oid.len() == 7 && oid.starts_with(&[1, 3, 6, 1, 4, 1])));
    let enterprises = enterprises(&read(&dir.join("enterprise-numbers.txt"))?);

    let assets = root.join("ada-hex/assets");
    let lists = [
        ("iana", 1000, iana),
        ("openssl", 1000, openssl),
        ("openldap", 500, openldap),
    ];
    for (name, least, names) in lists {
        // a registry that changed its format gives next to nothing
        if names.len() < least {
            return Err(format!("{name}: only {} names", names.len()));
        }
        let mut out = String::new();
        for (oid, label) in &names {
            let arcs: Vec<String> = oid.iter().map(u128::to_string).collect();
            let _ = writeln!(out, "{} {label}", arcs.join("."));
        }
        write(&assets.join(format!("{name}.txt")), &out)?;
        println!("{name}: {} names", names.len());
    }
    if enterprises.lines().count() < 60_000 {
        return Err("enterprise-numbers.txt: too few".to_owned());
    }
    write(&assets.join("enterprises.txt"), &enterprises)?;
    let named = enterprises.lines().filter(|l| !l.is_empty()).count();
    println!("enterprises: {named} organizations");
    Ok(ExitCode::SUCCESS)
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// `text`'s arcs, when it's an identifier of two or more.
fn arcs(text: &str) -> Option<Oid> {
    let arcs: Option<Oid> = (text.trim().trim_end_matches('.').split('.'))
        .map(|arc| arc.parse().ok())
        .collect();
    arcs.filter(|a| a.len() > 1 && a[0] <= 2 && (a[0] == 2 || a[1] < 40))
}

/// A name on one line, without control characters, those that don't show and IANA's note of its status
/// (`id-ct-CDR (TEMPORARY - registered …)`); none for a number no one has.
fn label(text: &str) -> Option<String> {
    let notes = [" (TEMPORARY", " (DEPRECATED", " (OBSOLETE"];
    let end = notes.iter().filter_map(|note| text.find(note)).min();
    let text: String = text[..end.unwrap_or(text.len())]
        .chars()
        .filter(|c| !matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = text.to_lowercase();
    let none = [
        "reserved",
        "unassigned",
        "unallocated",
        "deprecated",
        "obsolete",
        "---none---",
    ];
    (!text.is_empty() && !none.iter().any(|n| lower.starts_with(n))).then_some(text)
}

/// An XML element's text, its inner tags dropped and the entities IANA's files use read.
fn unescaped(text: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in text.chars() {
        match c {
            '<' => inside = true,
            '>' => inside = false,
            c if !inside => out.push(c),
            _ => {}
        }
    }
    let entities = [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&apos;", "'"),
        ("&amp;", "&"),
    ];
    entities
        .iter()
        .fold(out, |s, (from, to)| s.replace(from, to))
}

/// The text of the first element `name` in `xml`.
fn element<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = xml.split_once(&format!("<{name}>"))?;
    Some(rest.split_once(&format!("</{name}>"))?.0)
}

/// The identifier in brackets in `text`, which a registry's title or description says its numbers are under.
fn bracketed(text: &str) -> Option<Oid> {
    let parts = text.split(['(', '[', ')', ']']);
    parts.filter_map(arcs).rfind(|oid| oid.len() > 3)
}

/// The records of IANA's registries in `xml`: identifiers written whole, or their last arc in a registry that
/// says what it is under.
fn registry(xml: &str, names: &mut Names) {
    // the registries open, each with what its numbers are under
    let mut open: Vec<Option<Oid>> = Vec::new();
    let mut above = Names::new();
    let mut rest = xml;
    while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        if rest.starts_with("<registry ") {
            // its own title and description, before its records and the registries in it
            let head = &rest[1..];
            let end = ["<record", "<registry ", "</registry>"]
                .iter()
                .filter_map(|t| head.find(t));
            let head = &head[..end.min().unwrap_or(head.len())];
            let says = |name| {
                let text = unescaped(element(head, name)?);
                bracketed(&text).map(|oid| (text, oid))
            };
            open.push(
                says("description")
                    .or_else(|| says("title"))
                    .and_then(|(text, oid)| {
                        path(&text, &oid, &mut above);
                        // a table's column (`ifEntry.ifType`): its numbers are values, not arcs
                        (!text.contains("Entry.")).then_some(oid)
                    }),
            );
            rest = &rest[1..];
        } else if rest.starts_with("</registry>") {
            open.pop();
            rest = &rest[1..];
        } else if rest.starts_with("<record") && !rest.starts_with("<records") {
            let end = rest.find("</record>").unwrap_or(rest.len());
            let record = &rest[..end];
            let field = |name| element(record, name).map(unescaped);
            record_name(
                (field("value"), field("name"), field("description")),
                open.last().cloned().flatten(),
                names,
            );
            rest = &rest[end.max(1)..];
        } else {
            rest = &rest[1..];
        }
    }
    for (oid, name) in above {
        names.entry(oid).or_insert(name);
    }
}

/// The names of `oid` and of what it is under, when `text` spells all of them out before it:
/// `iso.org.dod.internet.mgmt (1.3.6.1.2.)`.
fn path(text: &str, oid: &Oid, names: &mut Names) {
    let words = text.split(['(', '[']).next().unwrap_or_default().trim();
    let words: Vec<&str> = words.split('.').collect();
    if words.len() != oid.len() {
        return;
    }
    for (i, name) in words.iter().enumerate().skip(1) {
        if let Some(name) = label(name) {
            names.entry(oid[..=i].to_vec()).or_insert(name);
        }
    }
}

fn record_name(
    (value, name, description): (Option<String>, Option<String>, Option<String>),
    under: Option<Oid>,
    names: &mut Names,
) {
    // LDAP's syntaxes have the identifier as their name
    let whole = |text: &Option<String>| text.as_deref().and_then(arcs).filter(|oid| oid.len() > 3);
    let (oid, name) = match (whole(&value), whole(&name)) {
        (Some(oid), _) => (Some(oid), name.or(description)),
        (None, Some(oid)) => (Some(oid), description),
        (None, None) => {
            let arc = value.as_deref().and_then(|v| v.trim().parse().ok());
            let oid = under.zip(arc).map(|(mut oid, arc)| {
                oid.push(arc);
                oid
            });
            (oid, name.or(description))
        }
    };
    let Some((oid, name)) = oid.zip(name.as_deref().and_then(label)) else {
        return;
    };
    // of two names, the one that says more: `favouriteDrink`, not `drink`
    let known = names.entry(oid).or_default();
    if name.len() > known.len() {
        *known = name;
    }
}

/// OpenSSL's `objects.txt`: `pilotAttributeType 5 : : favouriteDrink`, its arcs numbers or names given before.
fn objects(text: &str, names: &mut Names) {
    let mut known: HashMap<String, Oid> = HashMap::new();
    let (mut module, mut called) = (String::new(), None);
    for line in text.lines().map(str::trim) {
        if let Some(command) = line.strip_prefix('!') {
            let mut words = command.split_whitespace();
            match (words.next(), words.next()) {
                (Some("module"), Some(name)) => module = format!("{name}-"),
                (Some("global"), _) => module.clear(),
                (Some("Cname"), Some(name)) => called = Some(name.to_owned()),
                (Some("Alias"), Some(name)) => {
                    let oid = resolved(words, &known);
                    known.extend(oid.map(|oid| (format!("{module}{name}"), oid)));
                }
                _ => {}
            }
            continue;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.splitn(3, ':').map(str::trim);
        let oid = resolved(fields.next().unwrap_or_default().split_whitespace(), &known);
        let (short, long) = (
            fields.next().unwrap_or_default(),
            fields.next().unwrap_or_default(),
        );
        let called = called.take();
        let Some(oid) = oid else {
            continue;
        };
        for name in [Some(short), Some(long), called.as_deref()]
            .into_iter()
            .flatten()
        {
            if !name.is_empty() {
                let name = name.replace([' ', '.'], "-");
                known.insert(format!("{module}{name}"), oid.clone());
                known.entry(name).or_insert_with(|| oid.clone());
            }
        }
        // an identifier, before a phrase
        let name = match (short, long) {
            (_, long) if !long.is_empty() && !long.contains(' ') => long,
            ("", long) => long,
            (short, _) => short,
        };
        if oid.len() > 1
            && let Some(name) = label(name)
        {
            names.entry(oid).or_insert(name);
        }
    }
}

/// The identifier `words` write: numbers, after a name of one `known` at the start.
fn resolved<'a>(words: impl Iterator<Item = &'a str>, known: &HashMap<String, Oid>) -> Option<Oid> {
    let mut oid = Oid::new();
    for (i, word) in words.enumerate() {
        match word.parse() {
            Ok(arc) => oid.push(arc),
            Err(_) if i == 0 => {
                oid = known
                    .get(&word.replace('_', "-"))
                    .or(known.get(word))?
                    .clone()
            }
            Err(_) => return None,
        }
    }
    (!oid.is_empty()).then_some(oid)
}

/// OpenLDAP's schemas: `attributetype ( 1.3.6.1.1.1.1.0 NAME 'uidNumber' …`, those commented out as defined
/// elsewhere too, and `objectidentifier NAME OID`, which later ones start with.
fn schema(text: &str, names: &mut Names) {
    let mut macros: HashMap<String, Oid> = HashMap::new();
    let text: String = (text.lines())
        .map(|line| line.trim_start_matches('#').replace(['(', ')'], " ") + "\n")
        .collect();
    let mut words = text.split_whitespace().peekable();
    while let Some(word) = words.next() {
        let kind = word.to_lowercase();
        let oid = |word: &str, macros: &HashMap<String, Oid>| {
            let (base, more) = word.split_once(':').unwrap_or((word, ""));
            let mut oid = arcs(base).or_else(|| macros.get(&base.to_lowercase()).cloned())?;
            for arc in more.split('.').filter(|a| !a.is_empty()) {
                oid.push(arc.parse().ok()?);
            }
            Some(oid)
        };
        match &*kind {
            "objectidentifier" => {
                let (Some(name), Some(value)) = (words.next(), words.peek()) else {
                    return;
                };
                if let Some(oid) = oid(value, &macros) {
                    // one defined again stands in for another's: Active Directory's syntaxes, commented out,
                    // then as the standard ones closest to them
                    if macros.insert(name.to_lowercase(), oid.clone()).is_none() {
                        names.entry(oid).or_insert_with(|| name.to_owned());
                    }
                }
            }
            "attributetype" | "objectclass" | "ldapsyntax" => {
                let Some(oid) = words.next().and_then(|value| oid(value, &macros)) else {
                    continue;
                };
                if words.next_if(|w| *w == "NAME").is_some()
                    && let Some(name) = words.next().and_then(|n| n.strip_prefix('\''))
                    && let Some(name) = label(name.trim_end_matches('\''))
                {
                    names.entry(oid).or_insert(name);
                }
            }
            _ => {}
        }
    }
}

/// The organizations of IANA's private enterprise numbers, the one numbered `n` on line `n`: a number at the
/// margin, then the organization, its contact and an address, each indented further. No name for one that is a
/// person's, the same as the contact's, or that has an address run into it.
fn enterprises(text: &str) -> String {
    let mut names: Vec<String> = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let Ok(n) = line.trim_end().parse::<usize>() else {
            continue;
        };
        // dense today; a number out of line would make the list as long
        if n > 1_000_000 {
            continue;
        }
        let name = lines.next_if(|l| l.starts_with("  ") && !l.starts_with("   "));
        if names.len() <= n {
            names.resize(n + 1, String::new());
        }
        let contact = lines.next_if(|l| l.starts_with("    ") && !l.starts_with("     "));
        let name = name.filter(|name| contact.is_none_or(|c| words(c) != words(name)));
        let name = name.filter(|name| !name.split_whitespace().any(is_address));
        names[n] = name.and_then(label).unwrap_or_default();
    }
    names.join("\n") + "\n"
}

/// The words of a name in any order: `Doe, Jane` is `Jane Doe`.
fn words(name: &str) -> Vec<String> {
    let mut words: Vec<String> = (name.split(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    words.sort();
    words
}

/// Whether `word` holds an email address, as the registry writes one: `someone&example.com`.
fn is_address(word: &str) -> bool {
    word.split_once(['&', '@']).is_some_and(|(user, host)| {
        let end = host.rsplit_once('.').map_or("", |(_, end)| end);
        !user.is_empty() && end.len() > 1 && end.chars().all(|c| c.is_ascii_lowercase())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(names: &Names) -> Vec<String> {
        let dotted = |oid: &Oid| {
            oid.iter()
                .map(u128::to_string)
                .collect::<Vec<_>>()
                .join(".")
        };
        names
            .iter()
            .map(|(oid, name)| format!("{} {name}", dotted(oid)))
            .collect()
    }

    #[test]
    fn iana_registries() {
        let xml = "<registry id=\"t\"><description>iso.org.dod.internet.mgmt.fEntry.type (1.3.6.1.2.7.1)</description>
              <record><value>6</value><name>a value</name></record></registry>
            <registry id=\"a\"><title>Codes</title><description>x.y (1.3.6.1.2.)</description>
            <record date=\"1\"><value>1</value><name>mib-2</name></record>
            <record><value>2-9</value><name>range</name></record>
            <record><value>3</value><name>Unassigned</name></record>
            <registry id=\"b\"><title>In it (1.3.6.1.2.1)</title>
              <record><value>4</value><description>R&amp;D <xref/>\nMI\u{200b}B (TEMPORARY - expires)</description></record></registry>
            <record><value>5</value><name>after</name></record></registry>
            <registry id=\"c\"><title>LDAP</title>
              <record><name>drink</name><value>0.9.2342.19200300.100.1.5</value></record>
              <record><name>favouriteDrink</name><value>0.9.2342.19200300.100.1.5</value></record>
              <record><name>1.3.6.1.1.16.1</name><description>UUID</description></record>
              <record><value>7</value><name>no identifier</name></record></registry>";
        let mut names = Names::new();
        registry(xml, &mut names);
        assert_eq!(
            shown(&names),
            [
                "0.9.2342.19200300.100.1.5 favouriteDrink",
                "1.3 org",
                "1.3.6 dod",
                "1.3.6.1 internet",
                "1.3.6.1.1.16.1 UUID",
                "1.3.6.1.2 mgmt",
                "1.3.6.1.2.1 mib-2",
                "1.3.6.1.2.1.4 R&D MIB",
                "1.3.6.1.2.5 after",
                "1.3.6.1.2.7 fEntry",
                "1.3.6.1.2.7.1 type"
            ]
        );
    }

    #[test]
    fn openssl_objects() {
        let text = "1 : ISO : iso\niso 2 : member-body : ISO Member Body\n!Alias mb iso 2\n!module x\n\
            !Cname arc\nmb 840 : : US\nx-arc 1 : short : long name\n!global\nx-arc 2 : : longName\n";
        let mut names = Names::new();
        objects(text, &mut names);
        let expected = [
            "1.2 member-body",
            "1.2.840 US",
            "1.2.840.1 short",
            "1.2.840.2 longName",
        ];
        assert_eq!(shown(&names), expected);
    }

    #[test]
    fn openldap_schemas() {
        let text = "objectidentifier Root 1.3.6.1.4.1.4203\nobjectIdentifier Attr Root:1\nobjectidentifier Attr 1.2.3\n\
            objectidentifier Attr Root:1\n\
            #attributetype ( 1.3.6.1.1.1.1.0 NAME 'uidNumber'\n#\tDESC 'x' )\n\
            objectclass (Attr:3.1 NAME ( 'one' 'two' ) SUP top)\nattributetype ( 2.5.4.0\n\tNAME 'objectClass' )";
        let mut names = Names::new();
        schema(text, &mut names);
        assert_eq!(
            shown(&names),
            [
                "1.3.6.1.1.1.1.0 uidNumber",
                "1.3.6.1.4.1.4203 Root",
                "1.3.6.1.4.1.4203.1 Attr",
                "1.3.6.1.4.1.4203.1.3.1 one",
                "2.5.4.0 objectClass"
            ]
        );
    }

    #[test]
    fn enterprise_numbers() {
        let text = "Prefix: x\n\nDecimal\n| Organization\n0\n  Reserved\n    IANA\n      a&b\n2\n  IBM\n    G\n      g&i\n\
            3\n  Jane Doe\n    Doe, Jane\n      j&d\n4\n  X CorpJ Doej.doe&x.com\n    J Doe\n5\n  AT&T Inc.\n    J\n6\n\nEnd\n";
        assert_eq!(enterprises(text), "\n\nIBM\n\n\nAT&T Inc.\n\n");
    }
}
