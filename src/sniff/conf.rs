//! Configuration files by their lines' shape (FEAT-020): known_hosts, pkg-config, fstab, a
//! crontab, `.gitattributes`, `.mailmap`, ssh's and sshd's configs, `.env`, and the key-value
//! family (Git Config by its headers; TOML, INI, Java properties told apart by their values).
//! Each wants most of its lines in its shape, comments and blank lines aside; `.gitignore`'s
//! globs, the loosest, are tried last of all, by the caller.

use std::sync::LazyLock;

use ada_parse::{Lang, strs};
use regex::Regex;

use super::Shape;

fn re(s: &str) -> Shape {
    Shape::new(s)
}

/// A regex whose groups are read.
fn groups(s: &str) -> Regex {
    Regex::new(s).unwrap()
}

/// Lines with content that aren't `#` comments.
fn content<'a>(lines: &'a [&'a str]) -> impl Iterator<Item = &'a str> + Clone {
    lines
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
}

/// At least one content line, and nine in ten in the shape.
fn most(lines: &[&str], shaped: impl Fn(&str) -> bool) -> bool {
    let (yes, total) = content(lines).fold((0, 0), |(y, t), l| (y + usize::from(shaped(l)), t + 1));
    yes > 0 && yes * 10 >= total * 9
}

/// A configuration format whose lines show it surely.
pub(super) fn sure(lines: &[&str]) -> Option<Lang> {
    static KNOWN_HOST: LazyLock<Shape> = LazyLock::new(|| {
        re(
            r"^(@(cert-authority|revoked) )?\S+\s+(ssh-(rsa|ed25519|dss)|ecdsa-sha2-nistp\d+|sk-\S+@openssh\.com|ssh-\S+-cert-v01@openssh\.com)\s+AAAA",
        )
    });
    static PKG_FIELD: LazyLock<Shape> = LazyLock::new(|| {
        re(
            r"^(Name|Description|Version|URL|Requires|Requires\.private|Conflicts|Libs|Libs\.private|Cflags):",
        )
    });
    static PKG_VAR: LazyLock<Shape> = LazyLock::new(|| re(r"^[\w.]+\s*=.*$"));
    static FSTAB: LazyLock<Shape> = LazyLock::new(|| {
        re(
            r"^(UUID=|LABEL=|PARTUUID=|PARTLABEL=|/dev/|tmpfs|proc|sysfs|none|devpts|efivarfs|\S+:/|//)\S*\s+(/\S*|none|swap)\s+[\w.,]+\s+\S+(\s+\d+(\s+\d+)?)?$",
        )
    });
    static ATTRS: LazyLock<Shape> = LazyLock::new(|| {
        re(
            r"^(\S+|\[attr\]\S+)(\s+[-!]?(text|binary|eol|diff|merge|filter|crlf|whitespace|working-tree-encoding|linguist-[\w-]+|export-ignore|export-subst|lockable|ident|delta|encoding)(=\S+)?)+$",
        )
    });
    static MAILMAP: LazyLock<Shape> =
        LazyLock::new(|| re(r"^([^<#]*\S\s+)?<[^<>\s]*>(\s+[^<#]*\S)?(\s+<[^<>\s]*>)?\s*(#.*)?$"));
    let content_count = content(lines).count();
    if content_count == 0 {
        return crontab_template(lines).then_some(Lang::Crontab);
    }
    if most(lines, |l| KNOWN_HOST.is_match(l)) {
        return Some(Lang::KnownHosts);
    }
    // a field's line, not a struct literal's (`Name: "x",`); and a `Libs:` or `Cflags:` among them
    let field = |l: &str| PKG_FIELD.is_match(l) && !l.ends_with([',', '{', '(']);
    let fields = content(lines).filter(|l| field(l)).count();
    let flags = content(lines).any(|l| l.starts_with("Libs:") || l.starts_with("Cflags:"));
    let shaped = most(lines, |l| field(l) || PKG_VAR.is_match(l));
    if flags && fields >= 2 || fields >= 3 && shaped {
        return Some(Lang::PkgConfig);
    }
    if most(lines, |l| FSTAB.is_match(l)) {
        return Some(Lang::Fstab);
    }
    if is_crontab(lines) {
        return Some(Lang::Crontab);
    }
    if most(lines, |l| ATTRS.is_match(l)) {
        return Some(Lang::GitAttributes);
    }
    if content(lines).any(|l| l.contains('@')) && most(lines, |l| MAILMAP.is_match(l)) {
        return Some(Lang::GitMailmap);
    }
    ssh(lines)
}

/// A crontab: schedules and variables, or only the commented header `crontab -e` writes.
fn is_crontab(lines: &[&str]) -> bool {
    static SCHEDULE: LazyLock<Shape> = LazyLock::new(|| {
        let field = r"([\d*/,-]+|[A-Za-z]{3}([,-][A-Za-z]{3})*)";
        re(&format!(
            r"^(@(reboot|yearly|annually|monthly|weekly|daily|midnight|hourly)|{field}(\s+{field}){{4}})\s+\S"
        ))
    });
    static VAR: LazyLock<Shape> = LazyLock::new(|| re(r"^[A-Za-z_]\w*\s*=\s*\S"));
    content(lines).any(|l| SCHEDULE.is_match(l))
        && most(lines, |l| SCHEDULE.is_match(l) || VAR.is_match(l))
        || crontab_template(lines)
}

/// The header of a crontab's comments: `# m h  dom mon dow   command`.
fn crontab_template(lines: &[&str]) -> bool {
    static HEADER: LazyLock<Shape> = LazyLock::new(|| {
        re(r"^#\s*(m|min(ute)?)\s+(h|hour)\s+(dom|day)\s+(mon|month)\s+(dow|weekday)")
    });
    lines.iter().any(|l| HEADER.is_match(l))
}

/// ssh's client config or sshd's: lines of a keyword and its value, commented ones counted too
/// (a stock config is mostly those), the keywords only one of them takes deciding.
fn ssh(lines: &[&str]) -> Option<Lang> {
    strs!(static CLIENT = CLIENT_LIST);
    strs!(static SERVER = SERVER_LIST);
    strs!(static BOTH = BOTH_LIST);
    const CLIENT_LIST: &[&str] = &[
        "host",
        "hostname",
        "user",
        "identityfile",
        "identitiesonly",
        "proxyjump",
        "proxycommand",
        "forwardagent",
        "forwardx11",
        "forwardx11trusted",
        "stricthostkeychecking",
        "userknownhostsfile",
        "globalknownhostsfile",
        "serveraliveinterval",
        "serveralivecountmax",
        "sendenv",
        "hashknownhosts",
        "addkeystoagent",
        "controlmaster",
        "controlpath",
        "controlpersist",
        "localforward",
        "remoteforward",
        "dynamicforward",
        "batchmode",
        "checkhostip",
        "connecttimeout",
        "preferredauthentications",
        "usekeychain",
        "requesttty",
        "verifyhostkeydns",
        "canonicalizehostname",
        "identityagent",
        "hostkeyalias",
        "escapechar",
        "tunnel",
        "hostkeyalgorithms",
        "visualhostkey",
        "connectionattempts",
        "updatehostkeys",
        "gssapidelegatecredentials",
    ];
    const SERVER_LIST: &[&str] = &[
        "permitrootlogin",
        "challengeresponseauthentication",
        "kbdinteractiveauthentication",
        "usepam",
        "subsystem",
        "authorizedkeysfile",
        "acceptenv",
        "x11forwarding",
        "printmotd",
        "printlastlog",
        "hostkey",
        "listenaddress",
        "permitemptypasswords",
        "maxauthtries",
        "maxsessions",
        "maxstartups",
        "clientaliveinterval",
        "clientalivecountmax",
        "allowusers",
        "allowgroups",
        "denyusers",
        "denygroups",
        "logingracetime",
        "strictmodes",
        "syslogfacility",
        "usedns",
        "permittunnel",
        "permituserenvironment",
        "allowtcpforwarding",
        "allowagentforwarding",
        "gatewayports",
        "banner",
        "chrootdirectory",
        "forcecommand",
        "authorizedkeyscommand",
        "authorizedkeyscommanduser",
        "trustedusercakeys",
        "pidfile",
        "x11displayoffset",
        "x11uselocalhost",
        "authorizedprincipalsfile",
        "permitopen",
        "permitlisten",
        "hostbasedusesnamefrompacketonly",
    ];
    const BOTH_LIST: &[&str] = &[
        "port",
        "ciphers",
        "macs",
        "kexalgorithms",
        "match",
        "include",
        "loglevel",
        "gssapiauthentication",
        "gssapicleanupcredentials",
        "pubkeyauthentication",
        "passwordauthentication",
        "hostbasedauthentication",
        "compression",
        "tcpkeepalive",
        "addressfamily",
        "pubkeyacceptedkeytypes",
        "pubkeyacceptedalgorithms",
        "rekeylimit",
        "securitykeyprovider",
        "casignaturealgorithms",
        "fingerprinthash",
        "ipqos",
        "streamlocalbindunlink",
        "setenv",
    ];
    let keyword = |l: &str| {
        let l = l.trim_start_matches('#').trim_start();
        let word = l.split([' ', '\t', '=']).next().unwrap_or_default();
        let rest = l[word.len()..].trim_start_matches([' ', '\t', '=']);
        if word.is_empty() || rest.is_empty() || !word.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        let w = word.as_bytes();
        if CLIENT.has_ci(w) {
            Some(Some(Lang::SshConfig))
        } else if SERVER.has_ci(w) {
            Some(Some(Lang::SshdConfig))
        } else if BOTH.has_ci(w) {
            Some(None)
        } else {
            None
        }
    };
    // every content line a keyword's, and at least two keyword lines with commented ones
    if !most(lines, |l| keyword(l).is_some()) {
        let commented = lines
            .iter()
            .filter(|l| l.trim_start().starts_with('#') && keyword(l).is_some())
            .count();
        if content(lines).next().is_some() || commented < 3 {
            return None;
        }
    }
    let (mut client, mut server) = (0, 0);
    for l in lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()) {
        match keyword(l) {
            Some(Some(Lang::SshConfig)) => client += 1,
            Some(Some(Lang::SshdConfig)) => server += 1,
            _ => {}
        }
    }
    if client + server < 2 {
        return None;
    }
    Some(if server > client {
        Lang::SshdConfig
    } else {
        Lang::SshConfig
    })
}

/// `.env`: `NAME=value` lines, no spaces around `=`, names in upper case.
pub(super) fn is_dotenv(lines: &[&str]) -> bool {
    static ASSIGN: LazyLock<Shape> =
        LazyLock::new(|| re(r"^(export\s+)?[A-Za-z_][A-Za-z0-9_]*=(\S|$)"));
    let upper = |l: &str| {
        let name = l.trim_start_matches("export").trim_start();
        let name = name.split('=').next().unwrap_or_default();
        !name.bytes().any(|b| b.is_ascii_lowercase())
    };
    most(lines, |l| ASSIGN.is_match(l))
        && content(lines).filter(|l| upper(l)).count() * 2 >= content(lines).count()
}

/// The key-value family, once [`super`]'s TOML shape holds: Git Config where its headers are
/// git's ([`is_git_config`]), TOML where the values are TOML's, INI where a `[section]` holds bare
/// values, Java properties where none does.
pub(super) fn key_values(lines: &[&str]) -> Lang {
    if is_git_config(lines) {
        return Lang::GitConfig;
    }
    static SECTION: LazyLock<Shape> = LazyLock::new(|| re(r"^\[[^\]]+\]\s*([#;].*)?$"));
    static PAIR: LazyLock<Regex> =
        LazyLock::new(|| groups(r"^([^=:\s]+(\s*\.\s*[^=:\s]+)*)\s*[=:]\s*(.*)$"));
    static TOML_VALUE: LazyLock<Shape> = LazyLock::new(|| {
        re(r#"^("|'|\[|\{|[+-]?(\d|inf\b|nan\b)|true\b|false\b|\d{4}-\d{2}-\d{2})"#)
    });
    let semicolon = lines.iter().any(|l| l.trim_start().starts_with(';'));
    let sections = content(lines).filter(|l| SECTION.is_match(l)).count();
    let (mut toml, mut bare) = (0, 0);
    for l in content(lines) {
        if let Some(c) = PAIR.captures(l) {
            let value = c.get(3).map_or("", |m| m.as_str());
            if TOML_VALUE.is_match(value) {
                toml += 1;
            } else {
                bare += 1;
            }
        }
    }
    if !semicolon && toml >= bare * 3 {
        Lang::Toml
    } else if sections > 0 || semicolon {
        Lang::Ini
    } else {
        Lang::Properties
    }
}

/// A Git config section's header: `[name]`, `[name "sub"]` or `[name.sub]`.
static GIT_HEADER: LazyLock<Regex> =
    LazyLock::new(|| groups(r#"^\[([A-Za-z0-9-]+)(\.[A-Za-z0-9.-]+|\s+"([^"\\]|\\.)*")?\]"#));

/// A Git config file whose lines TOML's shape refuses, so that [`key_values`] never sees it:
/// headers with `:`, `/`, `@` or `~` in their subsections (`[includeIf "gitdir:~/work/"]`,
/// `[url "git@github.com:"]`, as `~/.config/git/config` has them), a key alone (`quotepath`, a
/// boolean) or with nothing after its `=` (`helper =`), a value continued at the margin. Git's
/// headers ([`is_git_config`]), and nine in ten lines git's: a header, a key, a `;` comment, or
/// a line a `\` continues.
pub(super) fn is_git_config_shaped(lines: &[&str]) -> bool {
    static KEY: LazyLock<Shape> = LazyLock::new(|| re(r"^[A-Za-z][A-Za-z0-9-]*\s*(=.*)?$"));
    let (mut yes, mut total, mut continued) = (0, 0, false);
    for l in content(lines) {
        let shaped = continued || l.starts_with(';') || GIT_HEADER.is_match(l) || KEY.is_match(l);
        continued = l.ends_with('\\');
        yes += usize::from(shaped);
        total += 1;
    }
    yes > 0 && yes * 10 >= total * 9 && is_git_config(lines)
}

/// A Git config file named nothing ada knows (`~/.config/git/config`, an included
/// `~/.gitconfig-work`): every header git's (`[name]`, `[name "sub"]`, `[name.sub]`), and one of
/// them a section git reads with a quoted subsection, or two of them sections git reads (X-177).
/// Each line git's too (X-179): a key as git reads one (no `_`, `.` or quotes, which TOML's and
/// INI's have), its value no TOML array, inline table or long string. Taken by INI's and TOML's
/// headers once (`[log]` with `[log.console]`, `[database "main"]`), by none of them since.
fn is_git_config(lines: &[&str]) -> bool {
    strs!(static GIT = GIT_LIST);
    const GIT_LIST: &[&str] = &[
        "core",
        "user",
        "alias",
        "remote",
        "branch",
        "color",
        "diff",
        "merge",
        "push",
        "pull",
        "fetch",
        "init",
        "credential",
        "include",
        "includeif",
        "url",
        "filter",
        "commit",
        "gpg",
        "rebase",
        "submodule",
        "http",
        "status",
        "log",
        "pager",
        "difftool",
        "mergetool",
    ];
    static KEY: LazyLock<Regex> =
        LazyLock::new(|| groups(r"^[A-Za-z][A-Za-z0-9-]*\s*(=\s*(.*))?$"));
    // git's sections the headers name, each once, and whether one has a quoted subsection
    let (mut names, mut quoted) = (Vec::new(), false);
    let mut continued = false;
    for l in content(lines) {
        // a line a `\` continues is the value's, whatever it holds
        if std::mem::replace(&mut continued, l.ends_with('\\')) || l.starts_with(';') {
            continue;
        }
        if l.starts_with('[') {
            let Some(c) = GIT_HEADER.captures(l) else {
                return false;
            };
            let name = c[1].to_ascii_lowercase();
            if GIT.has(name.as_bytes()) {
                quoted |= c.get(2).is_some_and(|s| s.as_str().ends_with('"'));
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            continue;
        }
        let Some(c) = KEY.captures(l) else {
            return false;
        };
        let value = c.get(2).map_or("", |m| m.as_str());
        if value.starts_with(['[', '{']) || value.starts_with("\"\"\"") || value.starts_with("'''")
        {
            return false;
        }
    }
    quoted || names.len() >= 2
}

/// Java properties the TOML shape misses: `key=value` lines whose keys hold what a TOML key
/// can't (`/`, `@`, `\:`), at least two of them.
pub(super) fn is_properties(lines: &[&str]) -> bool {
    static PROPERTY: LazyLock<Shape> = LazyLock::new(|| re(r"^[^\s=#!]([^\s=]|\\ )*\s*=(\S|\s*$)"));
    content(lines).count() >= 2 && most(lines, |l| PROPERTY.is_match(l) || l.starts_with('!'))
}

/// `.gitignore`: globs and paths, one a line, no spaces, some with a glob's or a path's marks.
pub(super) fn is_gitignore(lines: &[&str]) -> bool {
    let glob = |l: &str| !l.contains(char::is_whitespace) || l.contains("\\ ");
    let marked = |l: &str| {
        l.contains(['*', '?', '['])
            || l.starts_with(['/', '!'])
            || l.ends_with('/')
            || l.starts_with('.')
    };
    most(lines, glob) && content(lines).filter(|l| marked(l)).count() * 3 >= content(lines).count()
}
